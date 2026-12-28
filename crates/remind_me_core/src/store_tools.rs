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

use crate::backup::{BackupOutcome, DialogPackage};
use crate::blobs::BlobStore;
use crate::db::artifacts::{self, ArtifactStore};
use crate::db::dialogs::{self, DialogStore};
use crate::db::docs;
use crate::db::sqlite::{
    integrity_findings, memory_count, SqliteArtifacts, SqliteDialogs, ARTIFACTS_FILE, DIALOGS_FILE,
    FILE,
};
use crate::db::{store_kind::sqlite_dir, Database, Result, StoreError};
use crate::dialog_backup::{
    flush_parent, io_error, make_staging, partial_of, rename_new, sync_dir, unsupported,
    NO_REPLACE_RENAME,
};
use crate::link_write;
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
    pub docs: Option<FileCheck>,
    /// Whether the companion packages were compared with the receipt of
    /// the backup run that wrote them. `false` means only the packages
    /// present were checked: a package lost since the backup cannot be
    /// told from a node that never had one, so green results are not proof
    /// of full-node coverage.
    pub receipt_checked: bool,
}

impl StoreReport {
    /// Findings in all three stores. Zero means clean.
    pub fn findings(&self) -> usize {
        self.store.finding_count
            + self.dialogs.as_ref().map_or(0, |c| c.finding_count)
            + self.artifacts.as_ref().map_or(0, |c| c.finding_count)
            + self.docs.as_ref().map_or(0, |c| c.finding_count)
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
    let docs = docs::dir_beside(db).filter(|d| d.join(docs::FILE).is_file());
    Ok(StoreReport {
        store: check_main(&sqlite_dir(db))?,
        dialogs: dialogs.map(|d| check_dialogs(&d)),
        artifacts: artifacts.map(|d| check_artifacts(&d)),
        docs: docs.map(|d| check_docs(&d)),
        receipt_checked: false,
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
    link_findings(dir, &mut out);
    Ok(out)
}

/// Parity of the record links (card #1910): a link whose end is gone, or
/// whose mirror (`superseded_by`, `metadata.answers`) disagrees. A store
/// that cannot be read is a finding, never a silent pass; one with no links
/// table (older than links) holds none.
fn link_findings(dir: &Path, out: &mut FileCheck) {
    let checked = Database::open_for_link_check(dir)
        .and_then(|db| db.map_or(Ok(Vec::new()), |db| link_write::parity(&db.store())));
    match checked {
        Ok(drift) => drift.into_iter().for_each(|d| {
            out.add(format!("link {} {} {}: {}", d.from, d.rel, d.to, d.why));
        }),
        Err(e) => out.add(format!("links not checked: {e}")),
    }
}

/// The dry-run plan of the link backfill for the node at `db` (card #1910):
/// what [`crate::link_backfill::plan`] finds, read through the read-only open
/// the check uses, so it writes nothing and a running daemon is not stopped.
/// `None` for a store older than links.
///
/// # Errors
///
/// [`StoreError::Invalid`] if no store is there, or the store's error.
pub fn link_backfill_dry_run(db: &Path) -> Result<Option<crate::link_backfill::Plan>> {
    let dir = sqlite_dir(db);
    if !dir.join(FILE).is_file() {
        return Err(StoreError::Invalid(format!(
            "no SQLite store at {}",
            dir.display()
        )));
    }
    Database::open_for_link_check(&dir)?
        .map(|db| crate::link_backfill::plan(&db.store()))
        .transpose()
}

/// One companion package as `backup` has it, against what the backup run
/// said it wrote.
struct Companion {
    /// The package to verify; `None` when there is none, rightly or not.
    package: Option<PathBuf>,
    /// What is wrong before any package is read.
    findings: Vec<String>,
    /// Rows the receipt says it holds.
    expected_rows: Option<u64>,
}

/// The package beside `backup` with `extension`, judged against the
/// receipt's outcome for it. Without a receipt only a wrong-typed sibling
/// is a finding; with one, a package the run wrote must be there, one it
/// did not write must not be, and a failed creation is a finding.
fn companion(
    backup: &Path,
    extension: &str,
    expected: Option<&DialogPackage>,
) -> std::io::Result<Companion> {
    let path = backup.with_extension(extension);
    let mut out = Companion {
        package: None,
        findings: Vec::new(),
        expected_rows: None,
    };
    let present = match path.symlink_metadata() {
        Ok(meta) if meta.is_dir() => true,
        Ok(_) => {
            out.findings
                .push(format!("{} is not a directory", path.display()));
            return Ok(out);
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(e),
    };
    match expected {
        Some(DialogPackage::Written { dialogs, .. }) => {
            out.expected_rows = Some(*dialogs);
            if !present {
                out.findings.push(format!(
                    "{} was written at backup time and is missing",
                    path.display()
                ));
            }
        }
        Some(DialogPackage::Failed { error }) => out.findings.push(format!(
            "the {extension} package failed at backup time: {error}"
        )),
        Some(DialogPackage::NoStore) if present => out.findings.push(format!(
            "{} is there but the backup run wrote none",
            path.display()
        )),
        Some(DialogPackage::NoStore) | None => {}
    }
    out.package = present.then_some(path);
    Ok(out)
}

/// A companion's verification: its findings first, then its package by the
/// manifest, then its row count against the receipt.
fn verified(c: Companion, verify: fn(&Path) -> Result<u64>) -> Option<FileCheck> {
    if c.package.is_none() && c.findings.is_empty() {
        return None;
    }
    let mut out = FileCheck::default();
    c.findings.into_iter().for_each(|f| out.add(f));
    if let Some(path) = c.package {
        match verify(&path) {
            Ok(rows) if c.expected_rows.is_some_and(|n| n != rows) => out.add(format!(
                "{} holds {rows} rows, the backup run wrote {}",
                path.display(),
                c.expected_rows.unwrap_or_default()
            )),
            Ok(rows) => out.rows = rows,
            Err(e) => out.add(format!("{}: {e}", path.display())),
        }
    }
    Some(out)
}

/// The three companions of `backup` (dialogs, artifacts, documents), judged
/// against `receipt`.
type Companions = (Option<FileCheck>, Option<FileCheck>, Option<FileCheck>);

fn companions(backup: &Path, receipt: Option<&BackupOutcome>) -> Result<Companions> {
    let io = |e| StoreError::Engine(format!("{}: {e}", backup.display()));
    let dialogs = companion(
        backup,
        crate::dialog_backup::EXTENSION,
        receipt.map(|r| &r.dialogs),
    )
    .map_err(io)?;
    let artifacts = companion(
        backup,
        crate::artifact_backup::EXTENSION,
        receipt.map(|r| &r.artifacts),
    )
    .map_err(io)?;
    let docs = companion(
        backup,
        crate::docs_backup::EXTENSION,
        receipt.map(|r| &r.docs),
    )
    .map_err(io)?;
    Ok((
        verified(dialogs, crate::dialog_backup::verify),
        verified(artifacts, crate::artifact_backup::verify),
        verified(docs, crate::docs_backup::verify),
    ))
}

/// Check the backup directory `backup` and the `.dialogs` and `.artifacts`
/// packages beside it: the main file by SQLite's checks, each package by its
/// manifest (rows and bodies re-hashed).
///
/// `receipt` is the outcome `admin backup` printed for this backup. With it,
/// a package the run wrote that is missing, a package it did not write that
/// appears, a failed creation and a changed row count are findings. Without
/// it only the packages present are checked, and a main-only backup is
/// valid (`receipt_checked` is `false`). A sibling that is not a directory
/// is a finding either way.
///
/// # Errors
///
/// [`StoreError::Invalid`] if `backup` holds no store.
pub fn check_backup(backup: &Path, receipt: Option<&BackupOutcome>) -> Result<StoreReport> {
    let (dialogs, artifacts, docs) = companions(backup, receipt)?;
    let mut store = check_main(backup)?;
    if let Some(r) = receipt {
        if Path::new(&r.path).file_name() != backup.file_name() {
            store.add(format!("the receipt is for {}, not this backup", r.path));
        }
    }
    Ok(StoreReport {
        store,
        dialogs,
        artifacts,
        docs,
        receipt_checked: receipt.is_some(),
    })
}

fn check_docs(dir: &Path) -> FileCheck {
    let file = dir.join(docs::FILE);
    let mut out = FileCheck::default();
    match integrity_findings(&file) {
        Ok(findings) => findings.into_iter().for_each(|f| out.add(f)),
        Err(e) => return failed(out, &file, &e),
    }
    match crate::docs_backup::count_checked(dir) {
        Ok(rows) => out.rows = rows,
        Err(e) => out.add(format!("{}: {e}", file.display())),
    }
    out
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
    /// Revisions restored from the `.docs` package.
    pub docs: Option<u64>,
    /// [`check`] of the restored node.
    pub check: StoreReport,
    /// Whether the packages were compared with the backup run's receipt;
    /// see [`StoreReport::receipt_checked`].
    pub receipt_checked: bool,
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
pub fn restore(backup: &Path, into: &Path, receipt: Option<&BackupOutcome>) -> Result<Restored> {
    if !NO_REPLACE_RENAME {
        return Err(unsupported(into));
    }
    // The whole backup, packages and receipt included, before anything is
    // created: a lost or malformed companion refuses the restore.
    let source = check_backup(backup, receipt)?;
    if source.findings() > 0 {
        return Err(StoreError::Invalid(format!(
            "{} fails its check: {source:?}",
            backup.display()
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
    restore_into(backup, into, receipt).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(into);
    })
}

fn restore_into(backup: &Path, into: &Path, receipt: Option<&BackupOutcome>) -> Result<Restored> {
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

    // Already judged by `check_backup`: a present sibling is a directory.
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
    let docs = sibling(crate::docs_backup::EXTENSION)
        .map(|p| crate::docs_backup::restore(&p, &docs::dir_beside(&db).unwrap_or_default()))
        .transpose()?;
    // A package lost between the first check and this copy is only seen
    // here: the restored inventory must be the one the receipt promised.
    if let Some(receipt) = receipt {
        let mismatches = inventory_mismatches([
            ("dialogs", expected_rows(&receipt.dialogs), dialogs),
            ("artifacts", expected_rows(&receipt.artifacts), artifacts),
            ("docs", expected_rows(&receipt.docs), docs),
        ]);
        if !mismatches.is_empty() {
            return Err(StoreError::Invalid(format!(
                "the restored node does not match the backup receipt: {}",
                mismatches.join("; ")
            )));
        }
    }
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
        docs,
        check,
        receipt_checked: receipt.is_some(),
    })
}

/// The rows a receipt outcome promises: `Some(n)` for a package it wrote,
/// `None` for none. A failed creation promises nothing restorable, so it
/// is `None` too and any restored package then mismatches (the restore
/// is refused earlier, by the check, so this is a backstop).
fn expected_rows(outcome: &DialogPackage) -> Option<u64> {
    match outcome {
        DialogPackage::Written { dialogs, .. } => Some(*dialogs),
        DialogPackage::NoStore | DialogPackage::Failed { .. } => None,
    }
}

/// Where the restored companions differ from the receipt's inventory:
/// each is `(name, expected rows, restored rows)`, `None` meaning absent.
fn inventory_mismatches<const N: usize>(
    companions: [(&str, Option<u64>, Option<u64>); N],
) -> Vec<String> {
    let show = |rows: Option<u64>| rows.map_or("absent".to_owned(), |n| format!("{n} rows"));
    companions
        .into_iter()
        .filter(|(_, expected, got)| expected != got)
        .map(|(name, expected, got)| {
            format!(
                "{name}: receipt says {}, restored {}",
                show(expected),
                show(got)
            )
        })
        .collect()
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

    /// A SQLite node at `<root>/memory.db` with two memories, two dialogs,
    /// one artifact and one document with two revisions.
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
        let mut docs = docs::DocLog::open(&docs::dir_beside(&db).unwrap()).unwrap();
        let note = docs::DocPath::parse("notes/a.md").unwrap();
        let first = docs.save(&note, "one", None, 10).unwrap().rev().id;
        docs.save(&note, "two", Some(first), 20).unwrap();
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
        assert_eq!(report.docs.unwrap().rows, 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_dangling_or_unmirrored_link_is_a_finding() {
        use crate::db::links::{Links, NewLink};
        let root = scratch("links");
        let db = node(&root);
        {
            let live = Database::open(&db).unwrap();
            let s = live.store();
            let link = |from, rel, to| {
                let new = NewLink {
                    from_id: from,
                    rel,
                    to_id: to,
                    created_at: "2026-12-02T00:00:00Z",
                    written_by: "test",
                    note: None,
                };
                Links::new(&s).insert(&new).unwrap();
            };
            link("m1", "relates_to", "m2"); // fine: no mirror
            link("m1", "supersedes", "m2"); // mirror missing
            link("m1", "relates_to", "gone"); // dangling
        }
        let report = check_main(&sqlite_dir(&db)).unwrap();
        assert_eq!(report.finding_count, 2, "{report:?}");
        assert!(report.findings.iter().any(|f| f.contains("superseded_by")));
        assert!(report
            .findings
            .iter()
            .any(|f| f.contains("not a live record")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_snapshot_from_before_links_has_none_to_check() {
        let root = scratch("prelinks");
        let db = node(&root);
        let file = sqlite_dir(&db).join(crate::db::sqlite::FILE);
        rusqlite::Connection::open(&file)
            .unwrap()
            .execute_batch("DROP TABLE links;")
            .unwrap();
        assert_eq!(check(&db).unwrap().findings(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_node_without_dialogs_or_a_store_is_reported_as_it_is() {
        let root = scratch("absent");
        assert!(check(&root.join("memory.db")).is_err(), "no store at all");
        let db = root.join("memory.db");
        drop(Database::create_sqlite(&db).unwrap());
        let report = check(&db).unwrap();
        assert!(report.dialogs.is_none() && report.artifacts.is_none() && report.docs.is_none());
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
        assert!(backup.with_extension("docs").is_dir());

        let into = root.join("restored");
        let restored = restore(&backup, &into, None).unwrap();
        assert_eq!(restored.memories, 2);
        assert_eq!(restored.dialogs, Some(2));
        assert_eq!(restored.artifacts, Some(1));
        assert_eq!(restored.docs, Some(2));
        assert_eq!(restored.check.findings(), 0, "{:?}", restored.check);
        let report = check_backup(&backup, None).unwrap();
        assert_eq!(report.findings(), 0, "{report:?}");
        assert_eq!(report.dialogs.unwrap().rows, 2);
        assert_eq!(report.artifacts.unwrap().rows, 1);
        assert_eq!(report.docs.unwrap().rows, 2);
        // A package that goes bad is a finding of the backup check, and a
        // restore of it fails and leaves nothing.
        let blob = BlobStore::new(backup.with_extension("dialogs").join("blobs"))
            .path(&content_key(b"hello"));
        std::fs::remove_file(blob).unwrap();
        assert_eq!(check_backup(&backup, None).unwrap().findings(), 1);
        let again = root.join("again");
        assert!(restore(&backup, &again, None).is_err() && !again.exists());
        assert!(restore(&backup, &into, None).is_err(), "never over a node");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The receipt (`admin backup`'s own outcome) tells a lost companion
    /// from one that never existed; without it only what is present is
    /// checked.
    #[test]
    fn the_receipt_tells_a_lost_companion_from_a_main_only_backup() {
        if !NO_REPLACE_RENAME {
            return;
        }
        let root = scratch("receipt");
        let db = node(&root);
        let live = Database::open_backend(
            Box::new(crate::db::sqlite::SqliteTables::open_existing(&sqlite_dir(&db)).unwrap()),
            Some(db.clone()),
        )
        .unwrap();
        let receipt = crate::backup::create_backup(&live.store(), "receipt").unwrap();
        drop(live);
        let backup = PathBuf::from(&receipt.path);

        // Whole backup, whole receipt: clean, and said to be receipt-checked.
        let whole = check_backup(&backup, Some(&receipt)).unwrap();
        assert_eq!((whole.findings(), whole.receipt_checked), (0, true));
        assert_eq!(
            restore(&backup, &root.join("a"), Some(&receipt))
                .unwrap()
                .dialogs,
            Some(2)
        );

        // A receipt for another backup, a changed row count and a failed
        // creation are findings.
        let other = BackupOutcome {
            path: "/b/other.sqlite".into(),
            ..receipt.clone()
        };
        assert_eq!(check_backup(&backup, Some(&other)).unwrap().findings(), 1);
        let count = |dialogs| DialogPackage::Written {
            path: String::new(),
            dialogs,
        };
        let wrong = BackupOutcome {
            dialogs: count(3),
            ..receipt.clone()
        };
        assert_eq!(check_backup(&backup, Some(&wrong)).unwrap().findings(), 1);
        let failed = BackupOutcome {
            artifacts: DialogPackage::Failed {
                error: "disk full".into(),
            },
            ..receipt.clone()
        };
        assert_eq!(check_backup(&backup, Some(&failed)).unwrap().findings(), 1);
        let refused = root.join("b");
        assert!(restore(&backup, &refused, Some(&failed)).is_err() && !refused.exists());

        // An expected companion lost in staging: only the receipt notices.
        std::fs::remove_dir_all(backup.with_extension("artifacts")).unwrap();
        assert_eq!(check_backup(&backup, None).unwrap().findings(), 0);
        assert!(!check_backup(&backup, None).unwrap().receipt_checked);
        assert_eq!(check_backup(&backup, Some(&receipt)).unwrap().findings(), 1);
        let lost = root.join("c");
        assert!(restore(&backup, &lost, Some(&receipt)).is_err() && !lost.exists());

        // A wrong-typed sibling is a finding with or without a receipt.
        std::fs::write(backup.with_extension("artifacts"), b"file").unwrap();
        assert_eq!(check_backup(&backup, None).unwrap().findings(), 1);
        assert_eq!(check_backup(&backup, Some(&receipt)).unwrap().findings(), 1);
        let typed = root.join("d");
        assert!(restore(&backup, &typed, None).is_err() && !typed.exists());
        std::fs::remove_file(backup.with_extension("artifacts")).unwrap();

        // Main-only backups stay valid: the receipt says no companions.
        std::fs::remove_dir_all(backup.with_extension("dialogs")).unwrap();
        std::fs::remove_dir_all(backup.with_extension("docs")).unwrap();
        let main_only = BackupOutcome {
            dialogs: DialogPackage::NoStore,
            artifacts: DialogPackage::NoStore,
            docs: DialogPackage::NoStore,
            ..receipt.clone()
        };
        assert_eq!(
            check_backup(&backup, Some(&main_only)).unwrap().findings(),
            0
        );
        assert_eq!(
            restore(&backup, &root.join("e"), Some(&main_only))
                .unwrap()
                .dialogs,
            None
        );
        // A package the run did not write is unexpected.
        std::fs::create_dir(backup.with_extension("dialogs")).unwrap();
        assert!(check_backup(&backup, Some(&main_only)).unwrap().findings() > 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The documents package is judged like the others: lost, only the receipt
    /// notices; a tampered body is a finding either way and refuses a restore.
    #[test]
    fn a_lost_or_tampered_docs_package_is_found() {
        if !NO_REPLACE_RENAME {
            return;
        }
        let root = scratch("docs_pkg");
        let db = node(&root);
        let live = Database::open_backend(
            Box::new(crate::db::sqlite::SqliteTables::open_existing(&sqlite_dir(&db)).unwrap()),
            Some(db.clone()),
        )
        .unwrap();
        let receipt = crate::backup::create_backup(&live.store(), "docs").unwrap();
        drop(live);
        let backup = PathBuf::from(&receipt.path);
        let package = backup.with_extension("docs");

        let kept = root.join("docs-kept");
        std::fs::rename(&package, &kept).unwrap();
        assert_eq!(check_backup(&backup, None).unwrap().docs, None);
        assert_eq!(check_backup(&backup, Some(&receipt)).unwrap().findings(), 1);
        std::fs::rename(&kept, &package).unwrap();

        let conn = rusqlite::Connection::open(package.join(docs::FILE)).unwrap();
        conn.execute("UPDATE doc_rev SET body = 'x' WHERE body = 'one'", [])
            .unwrap();
        drop(conn);
        let report = check_backup(&backup, None).unwrap();
        assert_eq!(report.docs.unwrap().finding_count, 1);
        let bad = root.join("restored");
        assert!(restore(&backup, &bad, Some(&receipt)).is_err() && !bad.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The final comparison alone, deterministic: a companion that is gone
    /// by the time of the copy, one that appears, or a changed row count.
    #[test]
    fn the_restored_inventory_must_equal_the_receipts() {
        let same = [
            ("dialogs", Some(2), Some(2)),
            ("artifacts", None, None),
            ("docs", Some(4), Some(4)),
        ];
        assert!(inventory_mismatches(same).is_empty());
        let lost = inventory_mismatches([("dialogs", Some(2), None), ("artifacts", None, None)]);
        assert_eq!(lost, ["dialogs: receipt says 2 rows, restored absent"]);
        let extra =
            inventory_mismatches([("dialogs", None, Some(1)), ("artifacts", Some(3), Some(4))]);
        assert_eq!(extra.len(), 2, "{extra:?}");
        assert_eq!(expected_rows(&DialogPackage::NoStore), None);
        let written = DialogPackage::Written {
            path: String::new(),
            dialogs: 5,
        };
        assert_eq!(expected_rows(&written), Some(5));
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
        assert!(restore(&backup, &into, None).is_err());
        assert!(!into.exists());
        assert!(restore(&backup, &root.join("no/parent"), None).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
