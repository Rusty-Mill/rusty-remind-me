//! The dialog store's own backup package (#528, D78).
//!
//! A package is a directory `backups/<label>-<timestamp>.dialogs` holding
//!
//! - `dialogs.sqlite3`: a consistent copy of the store (`VACUUM INTO`),
//! - `blobs/`: the body of every row in that copy, in the blob layout,
//! - `manifest.jsonl`: one line per row with its canonical hash (D77) and
//!   body hash.
//!
//! It is built in `<name>.dialogs.partial` and renamed when complete, so a
//! crash never leaves something that lists as a package but is not one. On
//! Unix the staging directory is flushed before the rename and the parent
//! after it, so a finished package also survives a power loss.
//! Only blobs the copy's rows name are copied: a body is published before
//! its row (ADR-0037), so every row in the copy has its blob, and an orphan
//! blob from a crashed write is not part of the record.
//!
//! Restore puts a verified package back as a new store directory and checks
//! the result against the manifest again (G8's way). It never writes over
//! an existing store.

use crate::blobs::{content_key, BlobStore};
use crate::db::dialogs::{DialogRecord, DialogStore};
use crate::db::sqlite::{SqliteDialogs, DIALOGS_FILE};
use crate::db::{Result, StoreError};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufWriter, Write};
use std::path::{Path, PathBuf};

/// The extension of a dialog backup package.
pub const EXTENSION: &str = "dialogs";
const MANIFEST: &str = "manifest.jsonl";
const BLOBS: &str = "blobs";

/// One manifest line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ManifestRow {
    id: String,
    row_hash: String,
    body_hash: String,
}

impl ManifestRow {
    fn of(r: &DialogRecord) -> Self {
        Self {
            id: r.id.clone(),
            row_hash: r.canonical_hash(),
            body_hash: r.body_hash.clone(),
        }
    }
}

pub(crate) fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> StoreError + '_ {
    move |e| StoreError::Engine(format!("dialog backup: {}: {e}", path.display()))
}

/// `path` with `.partial` appended to its whole name.
pub(crate) fn partial_of(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".partial");
    PathBuf::from(name)
}

/// Flush the directory `dir`, so the entries it holds survive a power loss.
/// A no-op where directories cannot be synced.
#[cfg(unix)]
pub(crate) fn sync_dir(dir: &Path) -> Result<()> {
    std::fs::File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(io_error(dir))
}

#[cfg(not(unix))]
pub(crate) fn sync_dir(_dir: &Path) -> Result<()> {
    Ok(())
}

/// Create the staging directory `partial`. Its parent (the destination's)
/// must already exist: it is the durable anchor, and creating it here would
/// leave a new directory entry that no flush covers.
pub(crate) fn make_staging(partial: &Path) -> Result<()> {
    let parent = partial.parent().filter(|p| !p.as_os_str().is_empty());
    if !parent.unwrap_or(Path::new(".")).is_dir() {
        return Err(StoreError::Invalid(format!(
            "{}: the destination's directory must already exist",
            partial.display()
        )));
    }
    std::fs::create_dir(partial).map_err(io_error(partial))
}

/// Rename the finished `partial` to `dest` durably: flush `partial`'s own
/// entries first, then the parent that holds the new name.
///
/// If the parent flush fails, the rename has already happened: `dest` is
/// complete but its name may not survive a power loss. The error says the
/// destination exists rather than implying it does not.
pub(crate) fn publish(partial: &Path, dest: &Path) -> Result<()> {
    sync_dir(partial)?;
    std::fs::rename(partial, dest).map_err(io_error(dest))?;
    flush_parent(dest)
}

/// Flush the directory holding the just-published `dest`.
pub(crate) fn flush_parent(dest: &Path) -> Result<()> {
    let parent = dest.parent().filter(|p| !p.as_os_str().is_empty());
    sync_dir(parent.unwrap_or(Path::new("."))).map_err(|e| {
        StoreError::Engine(format!(
            "{} is complete and in place, but its directory entry could not be flushed: {e}",
            dest.display()
        ))
    })
}

/// Whether this target can rename without replacing: `renameat2` with
/// `RENAME_NOREPLACE`, through rusty_libc, which only x86_64 and aarch64
/// Linux have. [`restore`] refuses to run anywhere else.
pub(crate) const NO_REPLACE_RENAME: bool = cfg!(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
));

/// Rename `from` to `to` only if nothing is at `to`. A `std::fs::rename`
/// replaces an empty directory on Unix, so a destination created after
/// [`restore`]'s first check could be lost; this refuses instead, and fails
/// closed where the filesystem cannot promise it.
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub(crate) fn rename_new(from: &Path, to: &Path) -> Result<()> {
    use rusty_libc::arch::Errno;
    use rusty_libc::fd::AT_FDCWD;
    use rusty_libc::fs::{renameat2, RENAME_NOREPLACE};
    let (old, new) = (c_path(from)?, c_path(to)?);
    renameat2(AT_FDCWD, &old, AT_FDCWD, &new, RENAME_NOREPLACE).map_err(|e| match e {
        Errno::EEXIST => StoreError::Invalid(format!(
            "dialog restore: {} appeared during the restore and was kept",
            to.display()
        )),
        Errno::EINVAL | Errno::ENOSYS => StoreError::Invalid(format!(
            "dialog restore: {} cannot be renamed without replacing on this filesystem",
            to.display()
        )),
        other => io_error(to)(other.into()),
    })
}

#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
)))]
pub(crate) fn rename_new(_from: &Path, to: &Path) -> Result<()> {
    Err(unsupported(to))
}

pub(crate) fn unsupported(to: &Path) -> StoreError {
    StoreError::Invalid(format!(
        "dialog restore: {}: this platform has no rename that refuses to replace, \
         so restore is refused. Nothing was written",
        to.display()
    ))
}

/// `path` as a C string for a syscall.
#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn c_path(path: &Path) -> Result<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(path.as_os_str().as_bytes())
        .map_err(|_| StoreError::Invalid(format!("{}: contains a NUL byte", path.display())))
}

fn verified_blob(blobs: &BlobStore, id: &str, hash: &str) -> Result<Vec<u8>> {
    let bytes = blobs
        .get(hash)
        .map_err(io_error(blobs.root()))?
        .ok_or_else(|| StoreError::Invalid(format!("dialog {id}: blob {hash} is missing")))?;
    if content_key(&bytes) != hash {
        return Err(StoreError::Invalid(format!(
            "dialog {id}: blob {hash} does not match its hash"
        )));
    }
    Ok(bytes)
}

/// Build a package of the store in `store_dir` at `dest`. The number of
/// dialogs packaged.
///
/// # Errors
///
/// [`StoreError`] if `dest` exists, the store cannot be read, a row's blob
/// is missing or corrupt, or a file cannot be written;
/// [`StoreError::Invalid`] if `dest`'s parent directory does not exist (it
/// is not created here, see [`publish`]). Nothing is left at
/// `dest` on error, with one exception: if the final flush of `dest`'s
/// parent fails, the complete package is already at `dest` and the error
/// says so.
pub fn create(store_dir: &Path, dest: &Path) -> Result<u64> {
    if dest.exists() {
        return Err(StoreError::Invalid(format!(
            "dialog backup: {} already exists",
            dest.display()
        )));
    }
    let partial = partial_of(dest);
    if partial.exists() {
        std::fs::remove_dir_all(&partial).map_err(io_error(&partial))?;
    }
    make_staging(&partial)?;
    let rows = fill(store_dir, &partial).inspect_err(|_| {
        // Best effort: a leftover `.partial` never lists as a package and
        // is cleared by the next run, so the original error is the one kept.
        let _ = std::fs::remove_dir_all(&partial);
    })?;
    publish(&partial, dest)?;
    Ok(rows)
}

/// Snapshot, copy blobs and write the manifest into `partial`.
fn fill(store_dir: &Path, partial: &Path) -> Result<u64> {
    let snapshot = partial.join(DIALOGS_FILE);
    SqliteDialogs::open(store_dir)?.snapshot_into(&snapshot)?;
    let copy = SqliteDialogs::open_read_only(&snapshot)?;
    let from = BlobStore::new(store_dir.join(BLOBS));
    let to = BlobStore::new(partial.join(BLOBS));
    let manifest_path = partial.join(MANIFEST);
    let file = std::fs::File::create(&manifest_path).map_err(io_error(&manifest_path))?;
    let mut manifest = BufWriter::new(file);
    let mut rows = 0;
    copy.scan(&mut |r| {
        let bytes = verified_blob(&from, &r.id, &r.body_hash)?;
        to.put_durable(&bytes).map_err(io_error(to.root()))?;
        let line = serde_json::to_string(&ManifestRow::of(&r))
            .map_err(|e| StoreError::Engine(format!("dialog backup manifest: {e}")))?;
        writeln!(manifest, "{line}").map_err(io_error(&manifest_path))?;
        rows += 1;
        Ok(())
    })?;
    manifest
        .into_inner()
        .map_err(|e| io_error(&manifest_path)(e.into_error()))?
        .sync_all()
        .map_err(io_error(&manifest_path))?;
    Ok(rows)
}

fn read_manifest(package: &Path) -> Result<HashMap<String, ManifestRow>> {
    let path = package.join(MANIFEST);
    let file = std::fs::File::open(&path).map_err(io_error(&path))?;
    let mut rows = HashMap::new();
    for line in std::io::BufReader::new(file).lines() {
        let line = line.map_err(io_error(&path))?;
        let row: ManifestRow = serde_json::from_str(&line)
            .map_err(|e| StoreError::Invalid(format!("{}: {e}", path.display())))?;
        if let Some(dup) = rows.insert(row.id.clone(), row) {
            return Err(StoreError::Invalid(format!(
                "{}: dialog {} is listed twice",
                path.display(),
                dup.id
            )));
        }
    }
    Ok(rows)
}

/// Check the store files in `dir` against `manifest`: the same rows, each
/// with its canonical hash and an intact blob. The row count.
fn check(dir: &Path, manifest: &HashMap<String, ManifestRow>) -> Result<u64> {
    // A damaged index leaves the scan below unchanged: ask SQLite too.
    let findings = crate::db::sqlite::integrity_findings(&dir.join(DIALOGS_FILE))?;
    if !findings.is_empty() {
        return Err(StoreError::Invalid(format!(
            "{} fails its integrity check: {}",
            dir.display(),
            findings.join("; ")
        )));
    }
    let store = SqliteDialogs::open_read_only(&dir.join(DIALOGS_FILE))?;
    let blobs = BlobStore::new(dir.join(BLOBS));
    let mut rows = 0_u64;
    store.scan(&mut |r| {
        if manifest.get(&r.id) != Some(&ManifestRow::of(&r)) {
            return Err(StoreError::Invalid(format!(
                "dialog {} does not match the manifest",
                r.id
            )));
        }
        verified_blob(&blobs, &r.id, &r.body_hash)?;
        rows += 1;
        Ok(())
    })?;
    if usize::try_from(rows).ok() != Some(manifest.len()) {
        return Err(StoreError::Invalid(format!(
            "{} rows stored, {} in the manifest",
            rows,
            manifest.len()
        )));
    }
    Ok(rows)
}

/// Check a package: every row matches the manifest and every blob its
/// hash. The number of dialogs.
///
/// # Errors
///
/// [`StoreError::Invalid`] naming the first mismatch, otherwise
/// [`StoreError::Engine`] if the package cannot be read.
pub fn verify(package: &Path) -> Result<u64> {
    check(package, &read_manifest(package)?)
}

/// Restore `package` as a new store at `store_dir`, then check the restored
/// store against the manifest. The number of dialogs restored.
///
/// # Errors
///
/// [`StoreError::Invalid`] if the platform has no rename that refuses to
/// replace (only x86_64 and aarch64 Linux have one), if `store_dir` or its
/// staging directory `<store_dir>.partial` exists, its parent directory does
/// not, the package fails [`verify`], or something appears at `store_dir`
/// while the restore runs (it is kept as it is); otherwise the filesystem's
/// error. This call writes nothing at `store_dir` on error, with the same
/// exception as [`create`]: if the final flush of its parent fails, the
/// checked store is already in place and the error says so.
pub fn restore(package: &Path, store_dir: &Path) -> Result<u64> {
    restore_with(package, store_dir, &mut || {})
}

/// [`restore`], running `before_publish` just before the final rename: the
/// seam a test uses to create the destination mid-restore.
fn restore_with(package: &Path, store_dir: &Path, before_publish: &mut dyn FnMut()) -> Result<u64> {
    if !NO_REPLACE_RENAME {
        return Err(unsupported(store_dir));
    }
    if store_dir.exists() {
        return Err(StoreError::Invalid(format!(
            "dialog restore: {} already exists",
            store_dir.display()
        )));
    }
    let manifest = read_manifest(package)?;
    check(package, &manifest)?;
    let partial = partial_of(store_dir);
    // Never clear a staging path this call did not create: it may hold an
    // earlier or unrelated operation's state. `make_staging` creates it
    // exclusively, and only that directory is removed on error.
    if partial.symlink_metadata().is_ok() {
        return Err(StoreError::Invalid(format!(
            "dialog restore: {} already exists; check and remove it first. Nothing was written",
            partial.display()
        )));
    }
    make_staging(&partial)?;
    // Everything up to the rename is this attempt's alone, so a failure
    // removes the staging directory and nothing else (best effort, as in
    // `create`: the original error is the one kept). Something that
    // appeared at `store_dir` meanwhile is never replaced.
    let restored = put_back(package, &partial, &manifest)
        .and_then(|n| {
            sync_dir(&partial)?;
            before_publish();
            rename_new(&partial, store_dir).map(|()| n)
        })
        .inspect_err(|_| {
            let _ = std::fs::remove_dir_all(&partial);
        })?;
    flush_parent(store_dir)?;
    Ok(restored)
}

/// Copy the package's file and blobs into `partial` and check the copy.
fn put_back(
    package: &Path,
    partial: &Path,
    manifest: &HashMap<String, ManifestRow>,
) -> Result<u64> {
    let file = partial.join(DIALOGS_FILE);
    std::fs::copy(package.join(DIALOGS_FILE), &file).map_err(io_error(&file))?;
    // `FlushFileBuffers` needs write access on Windows; no truncate.
    std::fs::OpenOptions::new()
        .write(true)
        .open(&file)
        .and_then(|f| f.sync_all())
        .map_err(io_error(&file))?;
    let from = BlobStore::new(package.join(BLOBS));
    let to = BlobStore::new(partial.join(BLOBS));
    for row in manifest.values() {
        let bytes = verified_blob(&from, &row.id, &row.body_hash)?;
        to.put_durable(&bytes).map_err(io_error(to.root()))?;
    }
    check(partial, manifest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::dialogs::{DialogLog, NewDialog};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "dialog_backup_{name}_{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A store at `<root>/store` with two dialogs (one body shared) and an
    /// orphan blob.
    fn store_with_dialogs(root: &Path) -> PathBuf {
        let dir = root.join("store");
        let mut log = DialogLog::new(
            SqliteDialogs::open(&dir).unwrap(),
            BlobStore::new(dir.join(BLOBS)),
        );
        for (id, body) in [("d1", "hello"), ("d2", "world"), ("d3", "hello")] {
            log.record(&NewDialog {
                id,
                capture_id: "c1",
                session_id: Some("s1"),
                project: None,
                created_at: "2026-11-27T00:00:00Z",
                body,
            })
            .unwrap();
        }
        BlobStore::new(dir.join(BLOBS)).put(b"orphan").unwrap();
        dir
    }

    #[test]
    fn a_package_round_trips_through_restore() {
        let root = scratch("round");
        let store = store_with_dialogs(&root);
        let package = root.join("b.dialogs");
        assert_eq!(create(&store, &package).unwrap(), 3);
        assert!(!partial_of(&package).exists());
        assert_eq!(verify(&package).unwrap(), 3);
        // The orphan blob is not part of the record.
        let orphan = content_key(b"orphan");
        assert!(!BlobStore::new(package.join(BLOBS)).path(&orphan).exists());

        let restored = root.join("restored");
        if !NO_REPLACE_RENAME {
            // No rename that refuses to replace: restore fails closed.
            assert!(matches!(
                restore(&package, &restored),
                Err(StoreError::Invalid(_))
            ));
            assert!(!restored.exists() && !partial_of(&restored).exists());
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
        assert_eq!(restore(&package, &restored).unwrap(), 3);
        let log = DialogLog::new(
            SqliteDialogs::open(&restored).unwrap(),
            BlobStore::new(restored.join(BLOBS)),
        );
        let d2 = log.store().get("d2").unwrap().unwrap();
        assert_eq!(log.body(&d2).unwrap(), "world");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_damaged_index_fails_verify_though_the_scan_is_unchanged() {
        let root = scratch("index");
        let store = store_with_dialogs(&root);
        let package = root.join("b.dialogs");
        create(&store, &package).unwrap();
        let file = package.join(DIALOGS_FILE);
        let mut bytes = std::fs::read(&file).unwrap();
        let at = bytes.len() - 1024;
        bytes[at..].fill(0xA5);
        std::fs::write(&file, bytes).unwrap();
        assert!(verify(&package).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_empty_store_packages_as_zero_rows() {
        let root = scratch("empty");
        let store = root.join("store");
        SqliteDialogs::open(&store).unwrap();
        let package = root.join("b.dialogs");
        assert_eq!(create(&store, &package).unwrap(), 0);
        assert_eq!(verify(&package).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_missing_blob_fails_the_backup_and_leaves_nothing() {
        let root = scratch("missing");
        let store = store_with_dialogs(&root);
        let blobs = BlobStore::new(store.join(BLOBS));
        std::fs::remove_file(blobs.path(&content_key(b"world"))).unwrap();
        let package = root.join("b.dialogs");
        assert!(matches!(
            create(&store, &package),
            Err(StoreError::Invalid(_))
        ));
        assert!(!package.exists());
        assert!(!partial_of(&package).exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_missing_destination_parent_is_refused_not_created() {
        let root = scratch("noparent");
        let store = store_with_dialogs(&root);
        let package = root.join("absent").join("b.dialogs");
        assert!(matches!(
            create(&store, &package),
            Err(StoreError::Invalid(_))
        ));
        assert!(!root.join("absent").exists());
        let good = root.join("b.dialogs");
        create(&store, &good).unwrap();
        let restored = root.join("absent").join("restored");
        assert!(matches!(
            restore(&good, &restored),
            Err(StoreError::Invalid(_))
        ));
        assert!(!root.join("absent").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_existing_destination_is_refused() {
        let root = scratch("exists");
        let store = store_with_dialogs(&root);
        let package = root.join("b.dialogs");
        create(&store, &package).unwrap();
        assert!(matches!(
            create(&store, &package),
            Err(StoreError::Invalid(_))
        ));
        assert!(matches!(
            restore(&package, &store),
            Err(StoreError::Invalid(_))
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_corrupt_blob_in_the_package_fails_verify_and_restore() {
        let root = scratch("corrupt");
        let store = store_with_dialogs(&root);
        let package = root.join("b.dialogs");
        create(&store, &package).unwrap();
        let blob = BlobStore::new(package.join(BLOBS)).path(&content_key(b"hello"));
        std::fs::write(&blob, b"tampered").unwrap();
        assert!(matches!(verify(&package), Err(StoreError::Invalid(_))));
        let restored = root.join("restored");
        assert!(matches!(
            restore(&package, &restored),
            Err(StoreError::Invalid(_))
        ));
        assert!(!restored.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_manifest_that_disagrees_with_the_rows_fails_verify() {
        let root = scratch("manifest");
        let store = store_with_dialogs(&root);
        let package = root.join("b.dialogs");
        create(&store, &package).unwrap();
        let path = package.join(MANIFEST);
        let text = std::fs::read_to_string(&path).unwrap();
        // A dropped line: one row more in the file than in the manifest.
        let short: String = text.lines().skip(1).map(|l| format!("{l}\n")).collect();
        std::fs::write(&path, &short).unwrap();
        assert!(matches!(verify(&package), Err(StoreError::Invalid(_))));
        // A changed row hash.
        let altered = text.replacen("\"row_hash\":\"", "\"row_hash\":\"0", 1);
        std::fs::write(&path, altered).unwrap();
        assert!(matches!(verify(&package), Err(StoreError::Invalid(_))));
        // An extra line for a row the file does not hold.
        let extra = format!("{text}{{\"id\":\"ghost\",\"row_hash\":\"x\",\"body_hash\":\"y\"}}\n");
        std::fs::write(&path, extra).unwrap();
        assert!(matches!(verify(&package), Err(StoreError::Invalid(_))));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// What appears at the destination while a restore runs is kept as it
    /// is, and only this attempt's staging directory is removed.
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    #[test]
    fn a_destination_created_during_the_restore_is_never_replaced() {
        let root = scratch("race");
        let store = store_with_dialogs(&root);
        let package = root.join("b.dialogs");
        create(&store, &package).unwrap();

        // An empty directory: the case a plain rename silently replaces.
        let dir = root.join("dir");
        let err = restore_with(&package, &dir, &mut || std::fs::create_dir(&dir).unwrap());
        assert!(matches!(err, Err(StoreError::Invalid(_))), "{err:?}");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "kept empty");
        assert!(!partial_of(&dir).exists(), "staging removed");

        let file = root.join("file");
        let err = restore_with(&package, &file, &mut || {
            std::fs::write(&file, b"unrelated").unwrap()
        });
        assert!(matches!(err, Err(StoreError::Invalid(_))), "{err:?}");
        assert_eq!(std::fs::read(&file).unwrap(), b"unrelated");
        assert!(!partial_of(&file).exists(), "staging removed");

        // With nothing in the way, the same path publishes.
        let clear = root.join("clear");
        assert_eq!(restore_with(&package, &clear, &mut || {}).unwrap(), 3);
        let _ = std::fs::remove_dir_all(&root);
    }
}
