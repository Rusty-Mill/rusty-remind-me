//! The keyword index over dialog bodies (#1655, D212): [`SqliteDialogIndex`].
//!
//! A derived file beside the dialog store, never the store itself, so adding it
//! changes no schema of the record (D3). The FTS5 table is contentless: it
//! holds the index only, and `docs` maps its rowids to dialog ids. Losing or
//! deleting the file loses nothing; `dialogs reindex --full` rebuilds it.

use super::sqlite_error;
use crate::db::{Result, StoreError};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

/// The index file inside a dialog store directory.
pub const FILE: &str = "dialogs-fts.sqlite3";

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS docs (n INTEGER PRIMARY KEY, id TEXT NOT NULL UNIQUE);
CREATE VIRTUAL TABLE IF NOT EXISTS bodies USING fts5(text, content='', tokenize='unicode61');
";

/// One indexed dialog that matched a query.
#[derive(Clone, Debug, PartialEq)]
pub struct IndexHit {
    /// The dialog id (the store's and `memories`' id).
    pub id: String,
    /// FTS5's bm25 rank: lower is a better match.
    pub rank: f64,
}

/// A keyword index over dialog bodies, in one SQLite file.
pub struct SqliteDialogIndex {
    conn: Connection,
}

impl SqliteDialogIndex {
    /// Open (or create) the index file at `file`. Waits up to five seconds
    /// for a lock another writer holds.
    ///
    /// # Errors
    ///
    /// [`StoreError::Engine`] if the file cannot be opened or is not an index.
    pub fn open(file: &Path) -> Result<Self> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| StoreError::Engine(format!("dialog index: {}: {e}", dir.display())))?;
        }
        let conn = Connection::open(file).map_err(sqlite_error)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(sqlite_error)?;
        // Derived: a lost tail is caught up from the store, so NORMAL is enough.
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")
            .map_err(sqlite_error)?;
        conn.execute_batch(SCHEMA).map_err(sqlite_error)?;
        Ok(Self { conn })
    }

    /// Index `body` under `id`. `false` when `id` is already indexed: a
    /// dialog is never rewritten (D13), so its first indexing stands.
    ///
    /// # Errors
    ///
    /// [`StoreError::Engine`] if the write fails; nothing is half-written.
    pub fn add(&mut self, id: &str, body: &str) -> Result<bool> {
        // A savepoint, so an add inside [`Self::replace_all`] joins its transaction.
        let tx = self.conn.savepoint().map_err(sqlite_error)?;
        let added = tx
            .execute("INSERT OR IGNORE INTO docs (id) VALUES (?1)", [id])
            .map_err(sqlite_error)?;
        if added == 1 {
            let n = tx.last_insert_rowid();
            tx.execute(
                "INSERT INTO bodies (rowid, text) VALUES (?1, ?2)",
                params![n, body],
            )
            .map_err(sqlite_error)?;
        }
        tx.commit().map_err(sqlite_error)?;
        Ok(added == 1)
    }

    /// Empty the index and refill it with `fill`, in one transaction: readers
    /// see the old index until it commits, and a failure leaves it as it was.
    /// Other writers wait (or time out) meanwhile; the caller catches up after.
    ///
    /// # Errors
    ///
    /// [`StoreError::Engine`] if the transaction fails, or `fill`'s error.
    pub fn replace_all<T>(&mut self, fill: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.conn
            .execute_batch(
                "BEGIN IMMEDIATE; DELETE FROM docs; \
                 INSERT INTO bodies (bodies) VALUES ('delete-all');",
            )
            .map_err(sqlite_error)?;
        let filled = fill(self);
        let end = if filled.is_ok() { "COMMIT" } else { "ROLLBACK" };
        self.conn.execute_batch(end).map_err(sqlite_error)?;
        filled
    }

    /// Whether SQLite's quick integrity check passes on the file.
    ///
    /// # Errors
    ///
    /// [`StoreError::Engine`] if the check cannot run.
    pub fn is_intact(&self) -> Result<bool> {
        self.conn
            .query_row("PRAGMA quick_check", [], |row| row.get::<_, String>(0))
            .map(|first| first == "ok")
            .map_err(sqlite_error)
    }

    /// Whether `id` is indexed.
    ///
    /// # Errors
    ///
    /// [`StoreError::Engine`] if the read fails.
    pub fn contains(&self, id: &str) -> Result<bool> {
        self.conn
            .query_row("SELECT 1 FROM docs WHERE id = ?1", [id], |_| Ok(()))
            .optional()
            .map(|found| found.is_some())
            .map_err(sqlite_error)
    }

    /// Dialogs indexed.
    ///
    /// # Errors
    ///
    /// [`StoreError::Engine`] if the read fails.
    pub fn count(&self) -> Result<u64> {
        self.conn
            .query_row("SELECT count(*) FROM docs", [], |row| row.get::<_, i64>(0))
            .map(|n| n.max(0) as u64)
            .map_err(sqlite_error)
    }

    /// The best `limit` dialogs for `query`, best first, each word an
    /// any-of term ([`crate::fts::sanitize_fts_query`]). A query with no
    /// words matches nothing.
    ///
    /// # Errors
    ///
    /// [`StoreError::Engine`] if the read fails.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<IndexHit>> {
        let expression = crate::fts::sanitize_fts_query(query);
        if expression.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut statement = self
            .conn
            .prepare(
                "SELECT docs.id, bm25(bodies) AS rank FROM bodies \
                 JOIN docs ON docs.n = bodies.rowid \
                 WHERE bodies MATCH ?1 ORDER BY rank, docs.id LIMIT ?2",
            )
            .map_err(sqlite_error)?;
        let hits = statement
            .query_map(params![expression, limit], |row| {
                Ok(IndexHit {
                    id: row.get(0)?,
                    rank: row.get(1)?,
                })
            })
            .map_err(sqlite_error)?;
        hits.collect::<std::result::Result<_, _>>()
            .map_err(sqlite_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index() -> (std::path::PathBuf, SqliteDialogIndex) {
        let dir =
            std::env::temp_dir().join(format!("dialog_index_{}", uuid::Uuid::new_v4().simple()));
        let index = SqliteDialogIndex::open(&dir.join(FILE)).unwrap();
        (dir, index)
    }

    #[test]
    fn a_dialog_is_indexed_once_and_found_by_any_word() {
        let (dir, mut index) = index();
        assert!(index
            .add("mem_a", "we chose SQLite for the dialog store")
            .unwrap());
        assert!(!index.add("mem_a", "a second body is ignored").unwrap());
        index.add("mem_b", "lunch plans").unwrap();
        assert_eq!(index.count().unwrap(), 2);
        assert!(index.contains("mem_a").unwrap());
        let hits = index.search("sqlite? store", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "mem_a");
        assert!(
            index.search("second", 10).unwrap().is_empty(),
            "first body stands"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn replace_all_swaps_the_contents_or_keeps_them_on_failure() {
        let (dir, mut index) = index();
        index.add("mem_old", "old words").unwrap();
        let failed: Result<()> = index.replace_all(|i| {
            i.add("mem_new", "new words")?;
            Err(StoreError::Invalid("stop".into()))
        });
        assert!(failed.is_err());
        assert!(index.contains("mem_old").unwrap() && !index.contains("mem_new").unwrap());
        index
            .replace_all(|i| i.add("mem_new", "new words").map(|_| ()))
            .unwrap();
        assert_eq!(index.count().unwrap(), 1);
        assert!(index.search("old", 10).unwrap().is_empty());
        assert_eq!(index.search("new", 10).unwrap()[0].id, "mem_new");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn punctuation_only_and_zero_limit_match_nothing() {
        let (dir, mut index) = index();
        index.add("mem_a", "anything").unwrap();
        assert!(index.search("?!", 10).unwrap().is_empty());
        assert!(index.search("anything", 0).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn better_matches_rank_first() {
        let (dir, mut index) = index();
        index.add("mem_once", "store and other words here").unwrap();
        index.add("mem_twice", "store store").unwrap();
        let hits = index.search("store", 10).unwrap();
        assert_eq!(hits[0].id, "mem_twice");
        let _ = std::fs::remove_dir_all(dir);
    }
}
