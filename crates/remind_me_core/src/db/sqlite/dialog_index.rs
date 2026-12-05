//! The keyword index over dialog bodies (#1655, D212): [`SqliteDialogIndex`].
//!
//! A derived file beside the dialog store, never the store itself, so adding it
//! changes no schema of the record (D3). The FTS5 table is contentless: it
//! holds the index only, and `docs` maps its rowids to dialog ids. Losing or
//! deleting the file loses nothing; `dialogs reindex --full` rebuilds it.

use super::sqlite_error;
use crate::db::{Result, StoreError};
use rusqlite::{params, Connection, ErrorCode, OpenFlags, OptionalExtension};
use std::fs::File;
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
    /// `None` once closed because a failed transaction could not be rolled
    /// back: every later call fails rather than act inside it.
    conn: Option<Connection>,
    /// The shared hold on [`lock_path`] for as long as the connection lives.
    _user: File,
}

/// What opening an index file found.
pub enum Opened {
    /// A usable index.
    Sound(SqliteDialogIndex),
    /// SQLite reports the file damaged (corrupt, or not a database): the
    /// error, for the caller to recover from or report.
    Damaged(StoreError),
}

/// The lock file beside the index `file`. Every connection holds it shared;
/// only recovery from damage, which deletes the file, takes it exclusive.
pub fn lock_path(file: &Path) -> std::path::PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".lock");
    name.into()
}

/// Open (or create) `file`'s lock file.
///
/// # Errors
///
/// [`StoreError::Engine`] if the directory or file cannot be made.
pub fn open_lock(file: &Path) -> Result<File> {
    let io = |path: &Path, e: std::io::Error| {
        StoreError::Engine(format!("dialog index: {}: {e}", path.display()))
    };
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| io(dir, e))?;
    }
    let path = lock_path(file);
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .map_err(|e| io(&path, e))
}

/// SQLite's quick integrity check on `conn`: `false` only on positive
/// evidence, an error when the check cannot run.
fn quick_check(conn: &Connection) -> Result<bool> {
    match conn.query_row("PRAGMA quick_check", [], |row| row.get::<_, String>(0)) {
        Ok(first) => Ok(first == "ok"),
        Err(e) if is_damage(&e) => Ok(false),
        Err(e) => Err(sqlite_error(e)),
    }
}

/// The error for a call on a connection closed after a failed rollback.
fn closed() -> StoreError {
    StoreError::Engine(
        "dialog index: connection closed after a rollback failed; open the index again".into(),
    )
}

/// Whether `e` is SQLite's positive evidence of a damaged file.
fn is_damage(e: &rusqlite::Error) -> bool {
    matches!(
        e.sqlite_error_code(),
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
    )
}

impl SqliteDialogIndex {
    /// Open (or create) the index file at `file`. Waits up to five seconds
    /// for a lock another writer holds.
    ///
    /// # Errors
    ///
    /// [`StoreError::Engine`] if the file cannot be opened or is not an index.
    pub fn open(file: &Path) -> Result<Self> {
        match Self::open_checked(file)? {
            Opened::Sound(index) => Ok(index),
            Opened::Damaged(e) => Err(e),
        }
    }

    /// [`Self::open`], telling a damaged file apart from a failure to open it.
    ///
    /// # Errors
    ///
    /// [`StoreError::Engine`] if the file cannot be opened for any other
    /// reason (busy, locked, I/O): nothing about its state is known.
    pub fn open_checked(file: &Path) -> Result<Opened> {
        let user = open_lock(file)?;
        user.lock_shared().map_err(|e| {
            StoreError::Engine(format!("dialog index: {}: {e}", lock_path(file).display()))
        })?;
        match Self::connect(file) {
            Ok(conn) => Ok(Opened::Sound(Self {
                conn: Some(conn),
                _user: user,
            })),
            Err(e) if is_damage(&e) => Ok(Opened::Damaged(sqlite_error(e))),
            Err(e) => Err(sqlite_error(e)),
        }
    }

    /// Open an index that is already built, read only: never creates the
    /// file or its schema, for a check that must not change what it reads.
    /// It still takes the shared lock file beside the index (creating it if
    /// absent), and SQLite may touch its own `-wal`/`-shm` sidecars.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] when the file lacks the index tables;
    /// [`StoreError::Engine`] if it cannot be opened.
    pub fn open_built(file: &Path) -> Result<Self> {
        let user = open_lock(file)?;
        user.lock_shared().map_err(|e| {
            StoreError::Engine(format!("dialog index: {}: {e}", lock_path(file).display()))
        })?;
        let conn = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(sqlite_error)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))
            .map_err(sqlite_error)?;
        let tables: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name IN ('docs', 'bodies')",
                [],
                |row| row.get(0),
            )
            .map_err(sqlite_error)?;
        if tables != 2 {
            return Err(StoreError::Invalid(format!(
                "{} is not a built dialog index: run `rusty-remind-me dialogs reindex --full`",
                file.display()
            )));
        }
        Ok(Self {
            conn: Some(conn),
            _user: user,
        })
    }

    fn connect(file: &Path) -> rusqlite::Result<Connection> {
        let conn = Connection::open(file)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        // Derived: a lost tail is caught up from the store, so NORMAL is enough.
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")?;
        conn.execute_batch(SCHEMA)?;
        Ok(conn)
    }

    /// Index `body` under `id`. `false` when `id` is already indexed: a
    /// dialog is never rewritten (D13), so its first indexing stands.
    ///
    /// # Errors
    ///
    /// [`StoreError::Engine`] if the write fails; nothing is half-written.
    pub fn add(&mut self, id: &str, body: &str) -> Result<bool> {
        // A savepoint, so an add inside [`Self::replace_all`] joins its transaction.
        let tx = self.conn_mut()?.savepoint().map_err(sqlite_error)?;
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
        self.conn()?
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(sqlite_error)?;
        let cleared = self
            .conn()?
            .execute_batch("DELETE FROM docs; INSERT INTO bodies (bodies) VALUES ('delete-all');")
            .map_err(sqlite_error);
        let filled = match cleared {
            Ok(()) => fill(self),
            Err(e) => Err(e),
        };
        self.end(filled)
    }

    /// Commit `filled`'s transaction, or roll it back on an error. If that
    /// fails, roll back once more and report both errors, `filled`'s own
    /// included.
    fn end<T>(&mut self, filled: Result<T>) -> Result<T> {
        let verb = if filled.is_ok() { "COMMIT" } else { "ROLLBACK" };
        let Err(e) = self.conn()?.execute_batch(verb) else {
            return filled;
        };
        let retry = self.rollback_if_open();
        Err(self.unsettled(verb, &e, filled.err(), retry))
    }

    /// Roll back the open transaction, if there is one.
    fn rollback_if_open(&self) -> Result<()> {
        let conn = self.conn()?;
        if conn.is_autocommit() {
            return Ok(());
        }
        conn.execute_batch("ROLLBACK").map_err(sqlite_error)
    }

    /// The error for a transaction whose `verb` failed with `e`. If the
    /// `retry` rollback failed too, the connection is closed (SQLite rolls an
    /// open transaction back on close) and every later call fails: nothing
    /// more is done inside a transaction that could not be settled.
    fn unsettled(
        &mut self,
        verb: &str,
        e: &rusqlite::Error,
        filled: Option<StoreError>,
        retry: Result<()>,
    ) -> StoreError {
        let after = filled.map(|f| format!(", after: {f}")).unwrap_or_default();
        let closed = match retry {
            Ok(()) => String::new(),
            Err(r) => {
                self.conn = None;
                format!("; the rollback retry failed too ({r}), so the connection is closed")
            }
        };
        StoreError::Engine(format!("dialog index: {verb} failed: {e}{after}{closed}"))
    }

    /// The connection, unless it was closed after a failed rollback.
    fn conn(&self) -> Result<&Connection> {
        self.conn.as_ref().ok_or_else(closed)
    }

    fn conn_mut(&mut self) -> Result<&mut Connection> {
        self.conn.as_mut().ok_or_else(closed)
    }

    /// Whether SQLite's quick integrity check passes on the file. `false`
    /// only on positive evidence: a failed check, or a corrupt-file error.
    ///
    /// # Errors
    ///
    /// [`StoreError::Engine`] if the check cannot run for any other reason
    /// (busy, locked, I/O): inconclusive.
    pub fn is_intact(&self) -> Result<bool> {
        quick_check(self.conn()?)
    }

    /// Whether `file` is damaged now, by SQLite's own evidence: it does not
    /// open as a database, or its integrity check fails. Takes no lock: the
    /// caller holds [`lock_path`] exclusive while it acts on the answer.
    ///
    /// # Errors
    ///
    /// [`StoreError::Engine`] if neither can be told (busy, locked, I/O).
    pub fn is_damaged(file: &Path) -> Result<bool> {
        match Self::connect(file) {
            Ok(conn) => quick_check(&conn).map(|intact| !intact),
            Err(e) if is_damage(&e) => Ok(true),
            Err(e) => Err(sqlite_error(e)),
        }
    }

    /// Whether `id` is indexed.
    ///
    /// # Errors
    ///
    /// [`StoreError::Engine`] if the read fails.
    pub fn contains(&self, id: &str) -> Result<bool> {
        self.conn()?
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
        self.conn()?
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
            .conn()?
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
    fn a_transaction_that_cannot_be_rolled_back_closes_the_connection() {
        let (dir, mut index) = index();
        index.add("mem_old", "old words").unwrap();
        index
            .conn()
            .unwrap()
            .execute_batch("BEGIN IMMEDIATE")
            .unwrap();
        index.add("mem_half", "half written").unwrap();
        // Both the rollback and its retry failed.
        let e = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_IOERR),
            Some("rollback failed".into()),
        );
        let retry = Err(StoreError::Engine("sqlite: retry failed".into()));
        let err = index.unsettled("ROLLBACK", &e, None, retry).to_string();
        assert!(
            err.contains("retry failed") && err.contains("closed"),
            "{err}"
        );
        // Every later call fails rather than act inside the transaction.
        assert!(index.add("mem_after", "after").is_err());
        assert!(index.search("old", 10).is_err());
        assert!(index.replace_all(|_| Ok(())).is_err());
        // Closing rolled the half-written transaction back.
        let reopened = SqliteDialogIndex::open(&dir.join(FILE)).unwrap();
        assert!(reopened.contains("mem_old").unwrap());
        assert!(!reopened.contains("mem_half").unwrap());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_failed_end_whose_retry_succeeds_keeps_the_connection() {
        let (dir, mut index) = index();
        let e = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_IOERR),
            None,
        );
        let filled = Some(StoreError::Invalid("refill failed".into()));
        let err = index.unsettled("ROLLBACK", &e, filled, Ok(())).to_string();
        assert!(
            err.contains("refill failed") && !err.contains("closed"),
            "{err}"
        );
        assert!(index.add("mem_after", "after").unwrap());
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
