//! `store check` and `store restore` for the SQLite store (R4 plan, phase A).
//!
//! A node's SQLite layout beside `memory.db` is `memory.sqlite/` (the main
//! store), `memory.db.dialogs/` and `memory.db.artifacts/` (their own files
//! and blob roots). [`check`] reads all three and never writes: SQLite's own
//! `integrity_check` and `foreign_key_check` on every file, and every dialog
//! and artifact body re-hashed against its row. [`restore`] puts a backup
//! and its sibling packages back as a new node directory and checks the
//! result, so the restore drill, and the rollback after the cutover, have
//! one command to run.
//!
//! Neither opens the store the node way: a normal open runs housekeeping
//! that writes. A running daemon holds the main file exclusively, so check a
//! backup (or stop the daemon) rather than expect a live answer.

use crate::blobs::BlobStore;
use crate::db::artifacts::{self, ArtifactStore};
use crate::db::dialogs::{self, DialogStore};
use crate::db::sqlite::{
    integrity_findings, memory_count, SqliteArtifacts, SqliteDialogs, ARTIFACTS_FILE, DIALOGS_FILE,
    FILE,
};
use crate::db::{store_kind::sqlite_dir, Result, StoreError};
use crate::dialog_backup::{
    flush_parent, io_error, make_staging, partial_of, rename_new, sync_dir, unsupported,
    NO_REPLACE_RENAME,
};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Findings listed per file before the rest are only counted.
const LISTED: usize = 20;

/// What [`check`] found in one SQLite file and its blobs.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct FileCheck {
    /// Rows in the file.
    pub rows: u64,
    /// Everything wrong, the first [`LISTED`] only.
    pub findings: Vec<String>,
    /// How many findings there were in all.
    pub finding_count: usize,
}

impl FileCheck {
    fn add(&mut self, finding: String) {
        self.finding_count += 1;
        if self.findings.len() < LISTED {
            self.findings.push(finding);
        }
    }
}

/// The result of [`check`]. `None` for a store the node does not have.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct StoreReport {
    pub store: FileCheck,
    pub dialogs: Option<FileCheck>,
    pub artifacts: Option<FileCheck>,
}

impl StoreReport {
    /// Findings in all three stores. Zero means clean.
    pub fn findings(&self) -> usize {
        self.store.finding_count
            + self.dialogs.as_ref().map_or(0, |c| c.finding_count)
            + self.artifacts.as_ref().map_or(0, |c| c.finding_count)
    }
}

/// Check the node whose database file is `db`: its SQLite store, and its
/// dialog and artifact stores when they exist.
///
/// # Errors
///
/// [`StoreError::Invalid`] if the main store is not there; otherwise a
/// finding, not an error, says what is wrong with a file that can be read.
pub fn check(db: &Path) -> Result<StoreReport> {
    let dialogs = dialogs::dir_beside(db).filter(|d| d.join(DIALOGS_FILE).is_file());
    let artifacts = artifacts::dir_beside(db).filter(|d| d.join(ARTIFACTS_FILE).is_file());
    Ok(StoreReport {
        store: check_main(&sqlite_dir(db))?,
        dialogs: dialogs.map(|d| check_dialogs(&d)),
        artifacts: artifacts.map(|d| check_artifacts(&d)),
    })
}

/// Check the main SQLite store in directory `dir`: a node's `memory.sqlite`
/// or a backup directory.
///
/// # Errors
///
/// [`StoreError::Invalid`] if `dir` holds no store.
pub fn check_main(dir: &Path) -> Result<FileCheck> {
    let file = dir.join(FILE);
    if !file.is_file() {
        return Err(StoreError::Invalid(format!(
            "no SQLite store at {}",
            dir.display()
        )));
    }
    let mut out = FileCheck::default();
    match integrity_findings(&file).and_then(|f| memory_count(&file).map(|n| (f, n))) {
        Ok((findings, rows)) => {
            out.rows = rows;
            findings.into_iter().for_each(|f| out.add(f));
        }
        Err(e) => out.add(format!("{}: {e}", file.display())),
    }
    Ok(out)
}

/// Check the backup directory `backup` and the `.dialogs` and `.artifacts`
/// packages beside it: the main file by SQLite's checks, each package by its
/// manifest (rows and bodies re-hashed). A package that is absent is `None`.
///
/// # Errors
///
/// [`StoreError::Invalid`] if `backup` holds no store.
pub fn check_backup(backup: &Path) -> Result<StoreReport> {
    let package = |extension: &str, verify: fn(&Path) -> Result<u64>| {
        let path = backup.with_extension(extension);
        path.is_dir().then(|| {
            let mut out = FileCheck::default();
            match verify(&path) {
                Ok(rows) => out.rows = rows,
                Err(e) => out.add(format!("{}: {e}", path.display())),
            }
            out
        })
    };
    Ok(StoreReport {
        store: check_main(backup)?,
        dialogs: package(
            crate::dialog_backup::EXTENSION,
            crate::dialog_backup::verify,
        ),
        artifacts: package(
            crate::artifact_backup::EXTENSION,
            crate::artifact_backup::verify,
        ),
    })
}

fn check_dialogs(dir: &Path) -> FileCheck {
    let file = dir.join(DIALOGS_FILE);
    let mut out = FileCheck::default();
    match integrity_findings(&file) {
        Ok(findings) => findings.into_iter().for_each(|f| out.add(f)),
        Err(e) => return failed(out, &file, &e),
    }
    let blobs = BlobStore::new(dir.join("blobs"));
    let scanned = SqliteDialogs::open_read_only(&file).and_then(|store| {
        store.scan(&mut |r| {
            out.rows += 1;
            if !blobs.verify(&r.body_hash).unwrap_or(false) {
                out.add(format!("dialog {}: body blob missing or altered", r.id));
            }
            Ok(())
        })
    });
    match scanned {
        Ok(()) => out,
        Err(e) => failed(out, &file, &e),
    }
}

fn check_artifacts(dir: &Path) -> FileCheck {
    let file = dir.join(ARTIFACTS_FILE);
    let mut out = FileCheck::default();
    match integrity_findings(&file) {
        Ok(findings) => findings.into_iter().for_each(|f| out.add(f)),
        Err(e) => return failed(out, &file, &e),
    }
    let blobs = BlobStore::new(dir.join("blobs"));
    let scanned = SqliteArtifacts::open_read_only(dir).and_then(|store| {
        store.scan(&mut |r| {
            out.rows += 1;
            if !blobs.verify(&r.body_hash).unwrap_or(false) {
                out.add(format!("artifact {}: body blob missing or altered", r.id));
            }
            Ok(())
        })
    });
    match scanned {
        Ok(()) => out,
        Err(e) => failed(out, &file, &e),
    }
}

fn failed(mut out: FileCheck, file: &Path, e: &StoreError) -> FileCheck {
    out.add(format!("{}: {e}", file.display()));
    out
}

/// What [`restore`] put back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Restored {
    /// The database file path of the restored node: `<into>/memory.db`.
    /// Point `REMIND_ME_DB_PATH` at it.
    pub db: PathBuf,
    pub memories: u64,
    /// Rows restored from the sibling packages; `None` if the backup had
    /// no such package beside it.
    pub dialogs: Option<u64>,
    pub artifacts: Option<u64>,
    /// [`check`] of the restored node.
    pub check: StoreReport,
}

/// Restore the SQLite backup directory `backup`, and the dialog and
/// artifact packages beside it with the same name, as a new node directory
/// `into`. `into` must not exist and its parent must. Nothing is written
/// outside `into`, and on any error `into` is removed again.
///
/// # Errors
///
/// [`StoreError::Invalid`] if `into` exists, the backup fails its own check
/// or the platform has no rename that refuses to replace; otherwise the
/// filesystem's or a package's error.
pub fn restore(backup: &Path, into: &Path) -> Result<Restored> {
    if !NO_REPLACE_RENAME {
        return Err(unsupported(into));
    }
    let source = check_main(backup)?;
    if source.finding_count > 0 {
        return Err(StoreError::Invalid(format!(
            "{} fails its check: {}",
            backup.display(),
            source.findings.join("; ")
        )));
    }
    make_staging(&partial_of(into)).and_then(|()| {
        // The staging name only proved the parent exists and is free.
        std::fs::remove_dir(partial_of(into)).map_err(io_error(into))
    })?;
    std::fs::create_dir(into).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            StoreError::Invalid(format!("{} already exists", into.display()))
        } else {
            io_error(into)(e)
        }
    })?;
    restore_into(backup, into).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(into);
    })
}

fn restore_into(backup: &Path, into: &Path) -> Result<Restored> {
    let db = into.join("memory.db");
    let store = sqlite_dir(&db);
    let partial = partial_of(&store);
    make_staging(&partial)?;
    let file = partial.join(FILE);
    std::fs::copy(backup.join(FILE), &file).map_err(io_error(&file))?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(&file)
        .and_then(|f| f.sync_all())
        .map_err(io_error(&file))?;
    let copied = check_main(&partial)?;
    if copied.finding_count > 0 {
        return Err(StoreError::Invalid(format!(
            "the restored copy fails its check: {}",
            copied.findings.join("; ")
        )));
    }
    sync_dir(&partial)?;
    rename_new(&partial, &store)?;
    flush_parent(&store)?;

    let sibling = |extension: &str| {
        let package = backup.with_extension(extension);
        package.is_dir().then_some(package)
    };
    let dialogs = sibling(crate::dialog_backup::EXTENSION)
        .map(|p| crate::dialog_backup::restore(&p, &dialogs::dir_beside(&db).unwrap_or_default()))
        .transpose()?;
    let artifacts = sibling(crate::artifact_backup::EXTENSION)
        .map(|p| {
            crate::artifact_backup::restore(&p, &artifacts::dir_beside(&db).unwrap_or_default())
        })
        .transpose()?;
    let check = check(&db)?;
    if check.findings() > 0 {
        return Err(StoreError::Invalid(format!(
            "the restored node fails its check: {check:?}"
        )));
    }
    Ok(Restored {
        db,
        memories: copied.rows,
        dialogs,
        artifacts,
        check,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blobs::content_key;
    use crate::db::artifacts::{ArtifactLog, NewArtifact};
    use crate::db::dialogs::{DialogLog, NewDialog};
    use crate::db::memories::{Memories, NewMemory};
    use crate::db::Database;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "store_tools_{name}_{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A SQLite node at `<root>/memory.db` with two memories, two dialogs
    /// and one artifact.
    fn node(root: &Path) -> PathBuf {
        let db = root.join("memory.db");
        let live = Database::create_sqlite(&db).unwrap();
        for id in ["m1", "m2"] {
            let row = NewMemory::new(id.to_string(), "text".to_string(), "2026-12-01T00:00:00Z");
            Memories::new(&live.store()).insert_verbatim(&row).unwrap();
        }
        drop(live);
        let dir = dialogs::dir_beside(&db).unwrap();
        let mut log = DialogLog::new(
            SqliteDialogs::open(&dir).unwrap(),
            BlobStore::new(dir.join("blobs")),
        );
        for (id, body) in [("d1", "hello"), ("d2", "world")] {
            log.record(&NewDialog {
                id,
                capture_id: "c1",
                session_id: None,
                project: None,
                created_at: "2026-12-01T00:00:00Z",
                body,
            })
            .unwrap();
        }
        let dir = artifacts::dir_beside(&db).unwrap();
        let mut log = ArtifactLog::new(
            SqliteArtifacts::open(&dir).unwrap(),
            BlobStore::new(dir.join("blobs")),
        );
        log.ingest(&NewArtifact {
            source: "raindrop",
            source_id: "a1",
            body: "article",
            ingested_at: "2026-12-01T00:00:00Z",
            ..NewArtifact::default()
        })
        .unwrap();
        db
    }

    #[test]
    fn a_clean_node_has_no_findings_and_counts_its_rows() {
        let root = scratch("clean");
        let report = check(&node(&root)).unwrap();
        assert_eq!(report.findings(), 0, "{report:?}");
        assert_eq!(report.store.rows, 2);
        assert_eq!(report.dialogs.unwrap().rows, 2);
        assert_eq!(report.artifacts.unwrap().rows, 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_node_without_dialogs_or_a_store_is_reported_as_it_is() {
        let root = scratch("absent");
        assert!(check(&root.join("memory.db")).is_err(), "no store at all");
        let db = root.join("memory.db");
        drop(Database::create_sqlite(&db).unwrap());
        let report = check(&db).unwrap();
        assert!(report.dialogs.is_none() && report.artifacts.is_none());
        assert_eq!(report.findings(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_missing_blob_and_a_damaged_file_are_findings() {
        let root = scratch("damaged");
        let db = node(&root);
        let blobs = BlobStore::new(dialogs::dir_beside(&db).unwrap().join("blobs"));
        std::fs::remove_file(blobs.path(&content_key(b"hello"))).unwrap();
        let report = check(&db).unwrap();
        assert_eq!(report.findings(), 1, "{report:?}");
        assert!(report.dialogs.unwrap().findings[0].contains("d1"));

        let file = sqlite_dir(&db).join(FILE);
        let mut bytes = std::fs::read(&file).unwrap();
        let mid = bytes.len() / 2;
        bytes[mid..mid + 4096].fill(0xA5);
        std::fs::write(&file, bytes).unwrap();
        assert!(check(&db).unwrap().store.finding_count > 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The whole drill: back up a live node, restore it as a new one, and
    /// get the same rows, with a clean check.
    #[test]
    fn a_full_backup_restores_main_dialogs_and_artifacts() {
        if !NO_REPLACE_RENAME {
            return;
        }
        let root = scratch("drill");
        let db = node(&root);
        let live = Database::open_backend(
            Box::new(crate::db::sqlite::SqliteTables::open_existing(&sqlite_dir(&db)).unwrap()),
            Some(db.clone()),
        )
        .unwrap();
        let outcome = crate::backup::create_backup(&live.store(), "drill").unwrap();
        drop(live);
        assert!(outcome.path.ends_with(".sqlite"), "{}", outcome.path);
        let backup = PathBuf::from(&outcome.path);
        assert!(backup.with_extension("dialogs").is_dir());
        assert!(backup.with_extension("artifacts").is_dir());

        let into = root.join("restored");
        let restored = restore(&backup, &into).unwrap();
        assert_eq!(restored.memories, 2);
        assert_eq!(restored.dialogs, Some(2));
        assert_eq!(restored.artifacts, Some(1));
        assert_eq!(restored.check.findings(), 0, "{:?}", restored.check);
        let report = check_backup(&backup).unwrap();
        assert_eq!(report.findings(), 0, "{report:?}");
        assert_eq!(report.dialogs.unwrap().rows, 2);
        assert_eq!(report.artifacts.unwrap().rows, 1);
        // A package that goes bad is a finding of the backup check, and a
        // restore of it fails and leaves nothing.
        let blob = BlobStore::new(backup.with_extension("dialogs").join("blobs"))
            .path(&content_key(b"hello"));
        std::fs::remove_file(blob).unwrap();
        assert_eq!(check_backup(&backup).unwrap().findings(), 1);
        let again = root.join("again");
        assert!(restore(&backup, &again).is_err() && !again.exists());
        assert!(restore(&backup, &into).is_err(), "never over a node");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_restore_that_fails_leaves_nothing_behind() {
        if !NO_REPLACE_RENAME {
            return;
        }
        let root = scratch("fails");
        let backup = root.join("b.sqlite");
        std::fs::create_dir(&backup).unwrap();
        std::fs::write(backup.join(FILE), b"not a database").unwrap();
        let into = root.join("restored");
        assert!(restore(&backup, &into).is_err());
        assert!(!into.exists());
        assert!(restore(&backup, &root.join("no/parent")).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
