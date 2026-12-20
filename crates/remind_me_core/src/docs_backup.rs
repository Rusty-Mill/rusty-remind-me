//! The documents store's backup package, the twin of [`crate::artifact_backup`]
//! (card #1884, ADR-0044).
//!
//! A package is a directory `backups/<label>-<timestamp>.docs` holding
//! `docs.sqlite3` (a `VACUUM INTO` copy) and `manifest.jsonl` (one line per
//! revision of every path, deleted ones too: path, revision, hash, time). There
//! are no blobs: bodies live in the file. It is built in `<name>.partial` and
//! renamed when complete. Verify opens the copy read-only, runs SQLite's checks,
//! lists every revision and compares it with the manifest, and re-hashes each
//! body. Restore puts a verified package back as a new store directory and
//! never writes over an existing one.

use crate::db::docs::{DocError, DocPath, DocStore, Rev, FILE};
use crate::db::sqlite::{integrity_findings, snapshot_docs};
use crate::db::{Result, StoreError};
use crate::dialog_backup::{
    flush_parent, io_error, make_staging, partial_of, publish, rename_new, sync_dir, unsupported,
    NO_REPLACE_RENAME,
};
use rusty_vmd_sqlite::{Change, SqliteStore};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::{BufRead, BufWriter, Write};
use std::path::Path;

/// The extension of a documents backup package.
pub const EXTENSION: &str = "docs";
const MANIFEST: &str = "manifest.jsonl";

/// One revision of one path: what it holds, and what it did (`change`, and for
/// a move the path at the other end), so a package keeps move lineage too.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct ManifestRow {
    path: String,
    rev: u64,
    hash: String,
    at: u64,
    change: String,
    other: Option<String>,
}

/// A revision's change as stable text, and the move's other end.
fn change_of(change: &Change) -> (&'static str, Option<String>) {
    match change {
        Change::Saved => ("saved", None),
        Change::Deleted => ("deleted", None),
        Change::MovedTo(to) => ("moved_to", Some(to.to_string())),
        Change::MovedFrom(from) => ("moved_from", Some(from.to_string())),
    }
}

fn engine(e: &DocError) -> StoreError {
    StoreError::Engine(format!("docs backup: {e}"))
}

fn invalid(what: impl std::fmt::Display) -> StoreError {
    StoreError::Invalid(format!("docs backup: {what}"))
}

/// Every revision in the store at `file`, each body re-hashed, sorted.
fn revisions(file: &Path) -> Result<Vec<ManifestRow>> {
    let store = SqliteStore::open_read_only(file).map_err(|e| engine(&e))?;
    let mut paths: BTreeSet<DocPath> = store
        .list("")
        .map_err(|e| engine(&e))?
        .into_iter()
        .collect();
    paths.extend(
        store
            .removed("")
            .map_err(|e| engine(&e))?
            .into_iter()
            .map(|(p, _)| p),
    );
    let mut rows = Vec::new();
    for path in paths {
        for record in store.records(&path).map_err(|e| engine(&e))? {
            let Rev { id, hash, at, .. } = record.rev;
            // A deletion or a move away holds no content to re-hash.
            if !matches!(record.change, Change::Deleted | Change::MovedTo(_)) {
                let body = store.revision(&path, id).map_err(|e| engine(&e))?.body;
                if Rev::derived(&body, at).hash != hash {
                    return Err(invalid(format_args!(
                        "{path} revision {} does not match its hash",
                        id.0
                    )));
                }
            }
            let (change, other) = change_of(&record.change);
            rows.push(ManifestRow {
                path: path.to_string(),
                rev: id.0,
                hash,
                at,
                change: change.to_owned(),
                other,
            });
        }
    }
    rows.sort();
    Ok(rows)
}

/// Build a package of the store in `store_dir` at `dest`. The number of
/// revisions packaged (a deletion is one).
///
/// # Errors
///
/// [`StoreError`] if `dest` exists, its parent does not, the store cannot be
/// read, a body fails its hash, or a file cannot be written. Nothing is left
/// at `dest` on error.
pub fn create(store_dir: &Path, dest: &Path) -> Result<u64> {
    if dest.exists() {
        return Err(invalid(format_args!("{} already exists", dest.display())));
    }
    let partial = partial_of(dest);
    if partial.exists() {
        std::fs::remove_dir_all(&partial).map_err(io_error(&partial))?;
    }
    make_staging(&partial)?;
    let rows = fill(store_dir, &partial).inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&partial);
    })?;
    publish(&partial, dest)?;
    Ok(rows)
}

fn fill(store_dir: &Path, partial: &Path) -> Result<u64> {
    let file = partial.join(FILE);
    snapshot_docs(&store_dir.join(FILE), &file)?;
    let rows = revisions(&file)?;
    let path = partial.join(MANIFEST);
    let mut manifest = BufWriter::new(std::fs::File::create(&path).map_err(io_error(&path))?);
    for row in &rows {
        let line = serde_json::to_string(row)
            .map_err(|e| StoreError::Engine(format!("docs backup manifest: {e}")))?;
        writeln!(manifest, "{line}").map_err(io_error(&path))?;
    }
    manifest
        .into_inner()
        .map_err(|e| io_error(&path)(e.into_error()))?
        .sync_all()
        .map_err(io_error(&path))?;
    Ok(rows.len() as u64)
}

fn read_manifest(package: &Path) -> Result<Vec<ManifestRow>> {
    let path = package.join(MANIFEST);
    let file = std::fs::File::open(&path).map_err(io_error(&path))?;
    let mut rows = Vec::new();
    for line in std::io::BufReader::new(file).lines() {
        let line = line.map_err(io_error(&path))?;
        rows.push(
            serde_json::from_str::<ManifestRow>(&line)
                .map_err(|e| invalid(format_args!("{}: {e}", path.display())))?,
        );
    }
    let sorted = rows.windows(2).all(|w| w[0] < w[1]);
    if !sorted {
        return Err(invalid(format_args!(
            "{}: not sorted, or a revision is listed twice",
            path.display()
        )));
    }
    Ok(rows)
}

/// Check the store files in `dir` against `manifest`: the same revisions, each
/// with its hash and an intact body. The revision count.
fn check(dir: &Path, manifest: &[ManifestRow]) -> Result<u64> {
    let file = dir.join(FILE);
    let findings = integrity_findings(&file)?;
    if !findings.is_empty() {
        return Err(invalid(format_args!(
            "{} fails its integrity check: {}",
            dir.display(),
            findings.join("; ")
        )));
    }
    let stored = revisions(&file)?;
    if stored != manifest {
        return Err(invalid(format_args!(
            "{} revisions stored, {} in the manifest, or they differ",
            stored.len(),
            manifest.len()
        )));
    }
    Ok(stored.len() as u64)
}

/// Count the revisions in the store directory `dir`, re-hashing every body: the
/// content check `store check` runs on a live node (the file's own integrity
/// checks are the caller's).
///
/// # Errors
///
/// [`StoreError`] if the file cannot be read or a body fails its hash.
pub fn count_checked(dir: &Path) -> Result<u64> {
    revisions(&dir.join(FILE)).map(|rows| rows.len() as u64)
}

/// Check a package: every revision matches the manifest and every body its
/// hash. The number of revisions.
///
/// # Errors
///
/// [`StoreError::Invalid`] naming the first mismatch, otherwise
/// [`StoreError::Engine`] if the package cannot be read.
pub fn verify(package: &Path) -> Result<u64> {
    check(package, &read_manifest(package)?)
}

/// Restore `package` as a new store at `store_dir` and check it against the
/// manifest. The number of revisions restored.
///
/// # Errors
///
/// [`StoreError::Invalid`] if the platform cannot rename without replacing
/// (x86_64 and aarch64 Linux can), `store_dir` or `<store_dir>.partial`
/// exists, its parent does not, or the package fails [`verify`]. Nothing is
/// written at `store_dir` on error.
pub fn restore(package: &Path, store_dir: &Path) -> Result<u64> {
    if !NO_REPLACE_RENAME {
        return Err(unsupported(store_dir));
    }
    if store_dir.exists() {
        return Err(invalid(format_args!(
            "restore: {} already exists",
            store_dir.display()
        )));
    }
    let manifest = read_manifest(package)?;
    check(package, &manifest)?;
    let partial = partial_of(store_dir);
    if partial.symlink_metadata().is_ok() {
        return Err(invalid(format_args!(
            "restore: {} already exists; check and remove it first. Nothing was written",
            partial.display()
        )));
    }
    make_staging(&partial)?;
    let restored = put_back(package, &partial, &manifest)
        .and_then(|n| {
            sync_dir(&partial)?;
            rename_new(&partial, store_dir).map(|()| n)
        })
        .inspect_err(|_| {
            let _ = std::fs::remove_dir_all(&partial);
        })?;
    flush_parent(store_dir)?;
    Ok(restored)
}

fn put_back(package: &Path, partial: &Path, manifest: &[ManifestRow]) -> Result<u64> {
    let file = partial.join(FILE);
    std::fs::copy(package.join(FILE), &file).map_err(io_error(&file))?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(&file)
        .and_then(|f| f.sync_all())
        .map_err(io_error(&file))?;
    check(partial, manifest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::docs::{DocLog, DocPath};

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "docs_backup_{name}_{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Two documents, one edited, one deleted: four revisions in all.
    fn store_with_documents(root: &Path) -> std::path::PathBuf {
        let dir = root.join("store");
        let mut log = DocLog::open(&dir).unwrap();
        let a = DocPath::parse("notes/a.md").unwrap();
        let b = DocPath::parse("b.md").unwrap();
        let first = log.save(&a, "one", None, 10).unwrap().rev().id;
        log.save(&a, "two", Some(first), 20).unwrap();
        let head = log.save(&b, "bee", None, 30).unwrap().rev().id;
        log.delete(&b, head, 40).unwrap();
        dir
    }

    #[test]
    fn a_package_round_trips_through_restore_with_history() {
        let root = scratch("round");
        let store = store_with_documents(&root);
        let package = root.join("b.docs");
        assert_eq!(create(&store, &package).unwrap(), 4);
        assert!(!partial_of(&package).exists());
        assert_eq!(verify(&package).unwrap(), 4);
        assert!(create(&store, &package).is_err(), "an existing package");
        if !NO_REPLACE_RENAME {
            assert!(restore(&package, &root.join("r")).is_err());
            return;
        }
        let restored = root.join("restored");
        assert_eq!(restore(&package, &restored).unwrap(), 4);
        let log = DocLog::open(&restored).unwrap();
        let a = DocPath::parse("notes/a.md").unwrap();
        assert_eq!(log.read(&a, None).unwrap().body, "two");
        assert_eq!(log.read(&a, Some(10)).unwrap().body, "one");
        assert_eq!(log.history(&a).unwrap().len(), 2);
        let b = DocPath::parse("b.md").unwrap();
        assert!(log.read(&b, None).is_err(), "still deleted");
        assert_eq!(log.history(&b).unwrap().len(), 2, "its history came back");
        assert!(restore(&package, &restored).is_err(), "never over a store");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A move is a deletion at one path and a write at another in one step; the
    /// package must keep which is which, not only the revisions and hashes.
    #[test]
    fn move_lineage_is_kept_and_a_changed_lineage_fails_verify() {
        use rusty_vmd::{DocStore, Move};
        let root = scratch("moves");
        let store = root.join("store");
        drop(DocLog::open(&store).unwrap());
        let mut raw = rusty_vmd_sqlite::SqliteStore::open(store.join(FILE)).unwrap();
        let from = DocPath::parse("old.md").unwrap();
        let to = DocPath::parse("new.md").unwrap();
        let head = raw.write(&from, "text", None, 1).unwrap().id;
        raw.move_all(
            &[Move {
                from: from.clone(),
                from_base: head,
                to: to.clone(),
                to_base: None,
            }],
            2,
        )
        .unwrap();
        drop(raw);

        let package = root.join("b.docs");
        assert_eq!(create(&store, &package).unwrap(), 3);
        let manifest = std::fs::read_to_string(package.join(MANIFEST)).unwrap();
        assert!(
            manifest.contains(r#""change":"moved_to","other":"new.md""#),
            "{manifest}"
        );
        assert!(
            manifest.contains(r#""change":"moved_from","other":"old.md""#),
            "{manifest}"
        );
        assert_eq!(verify(&package).unwrap(), 3);

        // Same paths, revisions, hashes and times; only the lineage differs.
        let conn = rusqlite::Connection::open(package.join(FILE)).unwrap();
        conn.execute(
            "UPDATE doc_rev SET moved = 'elsewhere.md' WHERE path = 'new.md'",
            [],
        )
        .unwrap();
        drop(conn);
        assert!(verify(&package).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_edited_body_a_dropped_manifest_row_and_a_bad_manifest_fail_verify() {
        let root = scratch("tamper");
        let store = store_with_documents(&root);
        let package = root.join("b.docs");
        create(&store, &package).unwrap();
        let manifest = std::fs::read_to_string(package.join(MANIFEST)).unwrap();

        let conn = rusqlite::Connection::open(package.join(FILE)).unwrap();
        conn.execute("UPDATE doc_rev SET body = 'changed' WHERE body = 'one'", [])
            .unwrap();
        drop(conn);
        assert!(verify(&package).unwrap_err().to_string().contains("hash"));

        let fresh = root.join("c.docs");
        create(&store, &fresh).unwrap();
        let kept: Vec<_> = manifest.lines().skip(1).collect();
        std::fs::write(fresh.join(MANIFEST), kept.join("\n")).unwrap();
        assert!(
            verify(&fresh).is_err(),
            "a revision missing from the manifest"
        );

        std::fs::write(fresh.join(MANIFEST), "not json").unwrap();
        assert!(verify(&fresh).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_damaged_file_fails_verify() {
        let root = scratch("index");
        let store = store_with_documents(&root);
        let package = root.join("b.docs");
        create(&store, &package).unwrap();
        let file = package.join(FILE);
        let mut bytes = std::fs::read(&file).unwrap();
        let at = bytes.len() - 1024;
        bytes[at..].fill(0xA5);
        std::fs::write(&file, bytes).unwrap();
        assert!(verify(&package).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_empty_store_packages_as_zero_and_a_missing_parent_is_refused() {
        let root = scratch("empty");
        let store = root.join("store");
        DocLog::open(&store).unwrap();
        let package = root.join("b.docs");
        assert_eq!(create(&store, &package).unwrap(), 0);
        assert_eq!(verify(&package).unwrap(), 0);
        assert!(create(&store, &root.join("no/such/b.docs")).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
