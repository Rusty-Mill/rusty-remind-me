//! The artifact store on its own SQLite file (#1190): [`SqliteArtifacts`].
//!
//! Append-only is enforced in the file itself, as for dialogs: triggers
//! abort any UPDATE or DELETE and ignore a REPLACE of an existing id.

use super::sqlite_error;
use crate::db::artifacts::{check, Appended, ArtifactRecord, ArtifactStore};
use crate::db::{Result, StoreError};
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::path::Path;

/// The artifact file inside a store directory.
pub const FILE: &str = "artifacts.sqlite3";

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS artifacts (
    id TEXT NOT NULL PRIMARY KEY, source TEXT NOT NULL, source_id TEXT NOT NULL,
    url TEXT, title TEXT, saved_at TEXT, published_at TEXT, ingested_at TEXT NOT NULL,
    tags TEXT NOT NULL, highlights TEXT NOT NULL, fetch_path TEXT,
    head TEXT NOT NULL, body_hash TEXT NOT NULL, body_bytes INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS artifacts_item
    ON artifacts (source, source_id, ingested_at, id);
CREATE INDEX IF NOT EXISTS artifacts_order ON artifacts (ingested_at, id);
CREATE TRIGGER IF NOT EXISTS artifacts_no_update BEFORE UPDATE ON artifacts
    BEGIN SELECT RAISE(ABORT, 'artifacts are append-only'); END;
CREATE TRIGGER IF NOT EXISTS artifacts_no_replace BEFORE INSERT ON artifacts
    WHEN EXISTS (SELECT 1 FROM artifacts WHERE id = NEW.id)
    BEGIN SELECT RAISE(IGNORE); END;
CREATE TRIGGER IF NOT EXISTS artifacts_no_delete BEFORE DELETE ON artifacts
    BEGIN SELECT RAISE(ABORT, 'artifacts are append-only'); END;
";

const COLUMNS: &str = "id, source, source_id, url, title, saved_at, published_at, \
                       ingested_at, tags, highlights, fetch_path, head, body_hash, body_bytes";

/// Artifacts in `<dir>/artifacts.sqlite3`, WAL with `synchronous = FULL`.
pub struct SqliteArtifacts {
    conn: Connection,
}

/// Refuse an `artifacts` table made before `published_at` (#1190's first
/// schema): `CREATE TABLE IF NOT EXISTS` would keep it, and every append
/// would then fail after its blob was written. No migration: no such file
/// exists on any host (D198). Checked before any pragma or DDL, so the
/// file is left as it was.
fn refuse_an_older_table(conn: &Connection) -> Result<()> {
    let columns = table_columns(conn)?;
    if columns.is_empty() || columns.iter().any(|c| c == "published_at") {
        return Ok(());
    }
    Err(StoreError::Invalid(format!(
        "{FILE} predates the published_at column (#1311) and is not migrated; \
         move it aside and ingest again"
    )))
}

/// The `artifacts` table's columns; empty when there is no such table.
fn table_columns(conn: &Connection) -> Result<Vec<String>> {
    conn.prepare("SELECT name FROM pragma_table_info('artifacts')")
        .and_then(|mut stmt| {
            stmt.query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()
        })
        .map_err(sqlite_error)
}

impl SqliteArtifacts {
    /// Open (or create) the artifact file in `dir`.
    ///
    /// # Errors
    ///
    /// [`StoreError::Engine`] if the directory or file cannot be opened;
    /// [`StoreError::Invalid`] if the file holds a table made before
    /// `published_at`, which is left untouched.
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)
            .map_err(|e| StoreError::Engine(format!("artifacts: {}: {e}", dir.display())))?;
        let conn = Connection::open(dir.join(FILE)).map_err(sqlite_error)?;
        refuse_an_older_table(&conn)?;
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;")
            .map_err(sqlite_error)?;
        Self::with_schema(conn)
    }

    /// Open the artifact file in `dir` read-only, for a reader that never
    /// appends (the distiller). It creates nothing and runs no pragma or
    /// DDL: a missing file, a file without the `artifacts` table, or one
    /// from before `published_at` is refused as it is.
    ///
    /// # Errors
    ///
    /// [`StoreError::Engine`] if the file cannot be opened;
    /// [`StoreError::Invalid`] if it holds no current `artifacts` table.
    pub fn open_read_only(dir: &Path) -> Result<Self> {
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
            | rusqlite::OpenFlags::SQLITE_OPEN_URI
            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(dir.join(FILE), flags).map_err(sqlite_error)?;
        if table_columns(&conn)?.is_empty() {
            return Err(StoreError::Invalid(format!(
                "{FILE} holds no artifacts table"
            )));
        }
        refuse_an_older_table(&conn)?;
        Ok(Self { conn })
    }

    /// A private in-memory store, gone when dropped.
    ///
    /// # Errors
    ///
    /// [`StoreError::Engine`] if the schema cannot be created.
    pub fn open_in_memory() -> Result<Self> {
        Self::with_schema(Connection::open_in_memory().map_err(sqlite_error)?)
    }

    /// A consistent copy of the store at `file` by `VACUUM INTO`, flushed to
    /// disk. The triggers come along. An existing `file` is refused.
    ///
    /// # Errors
    ///
    /// [`StoreError`] if `file` exists or cannot be written.
    pub fn snapshot_into(&self, file: &Path) -> Result<()> {
        let target = file
            .to_str()
            .ok_or_else(|| StoreError::Invalid(format!("{}: not UTF-8", file.display())))?;
        self.conn
            .execute("VACUUM INTO ?1", [target])
            .map_err(sqlite_error)?;
        std::fs::OpenOptions::new()
            .write(true)
            .open(file)
            .and_then(|f| f.sync_all())
            .map_err(|e| StoreError::Engine(format!("artifacts: {}: {e}", file.display())))
    }

    fn with_schema(conn: Connection) -> Result<Self> {
        // With recursive triggers on, REPLACE's implicit delete also fires
        // the delete trigger: a second line behind `artifacts_no_replace`.
        conn.execute_batch("PRAGMA recursive_triggers = ON;")
            .map_err(sqlite_error)?;
        conn.execute_batch(SCHEMA).map_err(sqlite_error)?;
        Ok(Self { conn })
    }

    fn select(&self, filter: &str, args: &[&str]) -> Result<Vec<ArtifactRecord>> {
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT {COLUMNS} FROM artifacts {filter} ORDER BY ingested_at, id"
            ))
            .map_err(sqlite_error)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(args), record)
            .map_err(sqlite_error)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(sqlite_error)?;
        Ok(rows)
    }
}

fn list(row: &Row<'_>, idx: usize) -> rusqlite::Result<Vec<String>> {
    let text: String = row.get(idx)?;
    serde_json::from_str(&text).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(idx, rusqlite::types::Type::Text, Box::new(e))
    })
}

fn record(row: &Row<'_>) -> rusqlite::Result<ArtifactRecord> {
    Ok(ArtifactRecord {
        id: row.get(0)?,
        source: row.get(1)?,
        source_id: row.get(2)?,
        url: row.get(3)?,
        title: row.get(4)?,
        saved_at: row.get(5)?,
        published_at: row.get(6)?,
        ingested_at: row.get(7)?,
        tags: list(row, 8)?,
        highlights: list(row, 9)?,
        fetch_path: row.get(10)?,
        head: row.get(11)?,
        body_hash: row.get(12)?,
        body_bytes: row.get::<_, i64>(13)?.try_into().unwrap_or(0),
    })
}

fn json(list: &[String]) -> Result<String> {
    serde_json::to_string(list).map_err(|e| StoreError::Invalid(format!("artifact list: {e}")))
}

impl ArtifactStore for SqliteArtifacts {
    fn append(&mut self, r: &ArtifactRecord) -> Result<Appended> {
        check(r)?;
        let bytes = i64::try_from(r.body_bytes)
            .map_err(|_| StoreError::Invalid("artifact body is too large".into()))?;
        // One statement decides insert-or-not, so two connections racing on
        // an id cannot both miss it; the loser reads the winner's row.
        let inserted = self
            .conn
            .execute(
                &format!(
                    "INSERT INTO artifacts ({COLUMNS}) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14) \
                     ON CONFLICT(id) DO NOTHING"
                ),
                params![
                    r.id,
                    r.source,
                    r.source_id,
                    r.url,
                    r.title,
                    r.saved_at,
                    r.published_at,
                    r.ingested_at,
                    json(&r.tags)?,
                    json(&r.highlights)?,
                    r.fetch_path,
                    r.head,
                    r.body_hash,
                    bytes
                ],
            )
            .map_err(sqlite_error)?;
        if inserted == 1 {
            return Ok(Appended::Inserted);
        }
        match self.get(&r.id)? {
            Some(existing) if existing == *r => Ok(Appended::Duplicate),
            Some(_) => Err(StoreError::Invalid(format!(
                "artifact {} already exists with different content",
                r.id
            ))),
            None => Err(StoreError::Engine(format!(
                "artifact {} conflicted but is not readable",
                r.id
            ))),
        }
    }

    fn get(&self, id: &str) -> Result<Option<ArtifactRecord>> {
        self.conn
            .query_row(
                &format!("SELECT {COLUMNS} FROM artifacts WHERE id = ?1"),
                [id],
                record,
            )
            .optional()
            .map_err(sqlite_error)
    }

    fn versions(&self, source: &str, source_id: &str) -> Result<Vec<ArtifactRecord>> {
        self.select("WHERE source = ?1 AND source_id = ?2", &[source, source_id])
    }

    fn count(&self) -> Result<u64> {
        self.conn
            .query_row("SELECT COUNT(*) FROM artifacts", [], |r| r.get::<_, i64>(0))
            .map(|n| n.try_into().unwrap_or(0))
            .map_err(sqlite_error)
    }

    fn scan(&self, visit: &mut dyn FnMut(ArtifactRecord) -> Result<()>) -> Result<()> {
        let mut stmt = self
            .conn
            .prepare(&format!(
                "SELECT {COLUMNS} FROM artifacts ORDER BY ingested_at, id"
            ))
            .map_err(sqlite_error)?;
        for row in stmt.query_map([], record).map_err(sqlite_error)? {
            visit(row.map_err(sqlite_error)?)?;
        }
        Ok(())
    }
}

/// The #1190 table, before `published_at`, for tests of the refusal.
#[cfg(test)]
pub(crate) const OLDER_TABLE: &str = "CREATE TABLE artifacts (
    id TEXT NOT NULL PRIMARY KEY, source TEXT NOT NULL, source_id TEXT NOT NULL,
    url TEXT, title TEXT, saved_at TEXT, ingested_at TEXT NOT NULL,
    tags TEXT NOT NULL, highlights TEXT NOT NULL, fetch_path TEXT,
    head TEXT NOT NULL, body_hash TEXT NOT NULL, body_bytes INTEGER NOT NULL);";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blobs::BlobStore;
    use crate::db::artifacts::{conformance, ArtifactLog, NewArtifact};
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("sqlite_artifacts_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    crate::artifact_conformance!(SqliteArtifacts::open_in_memory().unwrap());

    mod on_disk {
        use super::*;

        struct OnDisk(SqliteArtifacts, PathBuf);
        impl Drop for OnDisk {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.1);
            }
        }
        impl std::ops::Deref for OnDisk {
            type Target = SqliteArtifacts;
            fn deref(&self) -> &SqliteArtifacts {
                &self.0
            }
        }
        impl std::ops::DerefMut for OnDisk {
            fn deref_mut(&mut self) -> &mut SqliteArtifacts {
                &mut self.0
            }
        }

        fn fresh() -> OnDisk {
            use std::sync::atomic::{AtomicU32, Ordering};
            static N: AtomicU32 = AtomicU32::new(0);
            let dir = scratch(&format!("conf{}", N.fetch_add(1, Ordering::Relaxed)));
            OnDisk(SqliteArtifacts::open(&dir).unwrap(), dir)
        }

        crate::artifact_conformance!(*fresh());
    }

    #[test]
    fn read_only_opens_reads_and_never_initialises_or_writes() {
        let dir = scratch("read_only");
        assert!(SqliteArtifacts::open_read_only(&dir).is_err(), "no file");
        assert!(!dir.join(FILE).exists(), "a missing file is not created");

        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(FILE), b"").unwrap();
        assert!(matches!(
            SqliteArtifacts::open_read_only(&dir),
            Err(StoreError::Invalid(_))
        ));
        assert_eq!(std::fs::read(dir.join(FILE)).unwrap(), b"", "left empty");
        std::fs::remove_file(dir.join(FILE)).unwrap();

        let r = conformance::record("p1", "2026-11-30T00:00:00Z", "hi");
        SqliteArtifacts::open(&dir).unwrap().append(&r).unwrap();
        let mut reader = SqliteArtifacts::open_read_only(&dir).unwrap();
        assert_eq!(reader.get(&r.id).unwrap(), Some(r.clone()));
        let other = conformance::record("p2", "2026-11-30T00:00:01Z", "yo");
        assert!(reader.append(&other).is_err(), "read-only refuses appends");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_from_before_published_at_is_refused_and_left_as_it_was() {
        let dir = scratch("older");
        std::fs::create_dir_all(&dir).unwrap();
        Connection::open(dir.join(FILE))
            .unwrap()
            .execute_batch(OLDER_TABLE)
            .unwrap();
        let before = std::fs::read(dir.join(FILE)).unwrap();
        let Err(StoreError::Invalid(reason)) = SqliteArtifacts::open(&dir) else {
            panic!("an older table was opened");
        };
        assert!(reason.contains("published_at"), "{reason}");
        assert_eq!(std::fs::read(dir.join(FILE)).unwrap(), before);
        let names: Vec<String> = Connection::open(dir.join(FILE))
            .unwrap()
            .prepare("SELECT name FROM sqlite_master WHERE type = 'trigger'")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(names.is_empty(), "DDL ran on the older file: {names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_delete_and_replace_leave_a_row_unchanged() {
        let mut s = SqliteArtifacts::open_in_memory().unwrap();
        let r = conformance::record("p1", "2026-11-30T00:00:00Z", "hi");
        s.append(&r).unwrap();
        for sql in [
            "UPDATE artifacts SET head = 'x'",
            "DELETE FROM artifacts",
            "INSERT OR REPLACE INTO artifacts (id, source, source_id, ingested_at, tags, \
             highlights, head, body_hash, body_bytes) \
             SELECT id, 's', 'x', 't', '[]', '[]', 'changed', 'y', 9 FROM artifacts",
        ] {
            if let Ok(changed) = s.conn.execute(sql, []) {
                assert_eq!(changed, 0, "{sql} wrote a row");
            }
            assert_eq!(
                s.get(&r.id).unwrap(),
                Some(r.clone()),
                "{sql} changed the row"
            );
        }
        assert_eq!(s.count().unwrap(), 1);
    }

    #[test]
    fn rows_survive_a_reopen() {
        let dir = scratch("reopen");
        let r = conformance::record("p1", "2026-11-30T00:00:00Z", "hi");
        SqliteArtifacts::open(&dir).unwrap().append(&r).unwrap();
        let again = SqliteArtifacts::open(&dir).unwrap();
        assert_eq!(again.get(&r.id).unwrap(), Some(r));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_log_ingests_into_its_own_directory_once_per_body() {
        let dir = scratch("log");
        std::fs::create_dir_all(&dir).unwrap();
        let store = SqliteArtifacts::open(&dir).unwrap();
        let mut log = ArtifactLog::new(store, BlobStore::new(dir.join("blobs")));
        let body = "x".repeat(2000);
        let tags = vec!["t".to_owned()];
        let page = NewArtifact {
            source: "raindrop",
            source_id: "42",
            ingested_at: "2026-11-30T00:00:00Z",
            tags: &tags,
            body: &body,
            ..NewArtifact::default()
        };
        let first = log.ingest(&page).unwrap();
        assert_eq!(first.appended, Appended::Inserted);
        let later = NewArtifact {
            ingested_at: "2026-12-01T00:00:00Z",
            ..page.clone()
        };
        let again = log.ingest(&later).unwrap();
        assert_eq!(again.appended, Appended::Duplicate);
        assert_eq!(again.record, first.record);
        assert_eq!(log.store().count().unwrap(), 1);
        assert_eq!(first.record.head.len(), 512);
        assert_eq!(log.body(&first.record).unwrap(), body);
        assert!(dir.join(FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_connections_racing_on_one_id_classify_correctly() {
        let dir = scratch("race");
        let mut a = SqliteArtifacts::open(&dir).unwrap();
        let mut b = SqliteArtifacts::open(&dir).unwrap();
        let first = conformance::record("p1", "2026-11-30T00:00:00Z", "one");
        let retagged = ArtifactRecord {
            tags: vec!["x".into()],
            ..first.clone()
        };
        assert_eq!(a.append(&first).unwrap(), Appended::Inserted);
        assert_eq!(b.append(&first).unwrap(), Appended::Duplicate);
        assert!(matches!(b.append(&retagged), Err(StoreError::Invalid(_))));
        assert_eq!(a.get(&first.id).unwrap(), Some(first));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
