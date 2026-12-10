//! The artifact store's backup package, the twin of [`crate::dialog_backup`].
//!
//! A package is a directory `backups/<label>-<timestamp>.artifacts` holding
//! `artifacts.sqlite3` (a `VACUUM INTO` copy), `blobs/` (the body of every
//! row in that copy) and `manifest.jsonl` (one line per row: its canonical
//! hash and body hash). It is built in `<name>.partial` and renamed when
//! complete. Restore puts a verified package back as a new store directory,
//! checks it against the manifest again and never writes over an existing
//! directory. Rollback after the SQLite cutover needs these files as well
//! as the main store, because the artifacts live outside it (R4 plan).

use crate::blobs::{content_key, BlobStore};
use crate::db::artifacts::{ArtifactRecord, ArtifactStore};
use crate::db::sqlite::{SqliteArtifacts, ARTIFACTS_FILE};
use crate::db::{Result, StoreError};
use crate::dialog_backup::{
    flush_parent, io_error, make_staging, partial_of, publish, rename_new, sync_dir, unsupported,
    NO_REPLACE_RENAME,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufWriter, Write};
use std::path::Path;

/// The extension of an artifact backup package.
pub const EXTENSION: &str = "artifacts";
const MANIFEST: &str = "manifest.jsonl";
const BLOBS: &str = "blobs";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ManifestRow {
    id: String,
    row_hash: String,
    body_hash: String,
}

/// The hash of every field of `r`, each length-prefixed so no two records
/// encode alike.
fn row_hash(r: &ArtifactRecord) -> String {
    let opt = |v: &Option<String>| v.as_ref().map_or_else(|| "-".to_owned(), |s| field(s));
    let list = |v: &[String]| field(&v.iter().map(|s| field(s)).collect::<String>());
    let parts = [
        field(&r.id),
        field(&r.source),
        field(&r.source_id),
        opt(&r.url),
        opt(&r.title),
        opt(&r.saved_at),
        opt(&r.published_at),
        field(&r.ingested_at),
        list(&r.tags),
        list(&r.highlights),
        opt(&r.fetch_path),
        field(&r.head),
        field(&r.body_hash),
        field(&r.body_bytes.to_string()),
    ];
    content_key(parts.join("|").as_bytes())
}

fn field(s: &str) -> String {
    format!("{}:{s}", s.len())
}

fn manifest_row(r: &ArtifactRecord) -> ManifestRow {
    ManifestRow {
        id: r.id.clone(),
        row_hash: row_hash(r),
        body_hash: r.body_hash.clone(),
    }
}

fn verified_blob(blobs: &BlobStore, id: &str, hash: &str) -> Result<Vec<u8>> {
    let bytes = blobs
        .get(hash)
        .map_err(io_error(blobs.root()))?
        .ok_or_else(|| StoreError::Invalid(format!("artifact {id}: blob {hash} is missing")))?;
    if content_key(&bytes) != hash {
        return Err(StoreError::Invalid(format!(
            "artifact {id}: blob {hash} does not match its hash"
        )));
    }
    Ok(bytes)
}

/// Build a package of the store in `store_dir` at `dest`. The number of
/// artifact versions packaged.
///
/// # Errors
///
/// [`StoreError`] if `dest` exists, its parent does not, the store cannot be
/// read, a row's blob is missing or corrupt, or a file cannot be written.
/// Nothing is left at `dest` on error.
pub fn create(store_dir: &Path, dest: &Path) -> Result<u64> {
    if dest.exists() {
        return Err(StoreError::Invalid(format!(
            "artifact backup: {} already exists",
            dest.display()
        )));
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
    let snapshot = partial.join(ARTIFACTS_FILE);
    SqliteArtifacts::open(store_dir)?.snapshot_into(&snapshot)?;
    let copy = SqliteArtifacts::open_read_only(partial)?;
    let from = BlobStore::new(store_dir.join(BLOBS));
    let to = BlobStore::new(partial.join(BLOBS));
    let path = partial.join(MANIFEST);
    let mut manifest = BufWriter::new(std::fs::File::create(&path).map_err(io_error(&path))?);
    let mut rows = 0;
    copy.scan(&mut |r| {
        to.put_durable(&verified_blob(&from, &r.id, &r.body_hash)?)
            .map_err(io_error(to.root()))?;
        let line = serde_json::to_string(&manifest_row(&r))
            .map_err(|e| StoreError::Engine(format!("artifact backup manifest: {e}")))?;
        writeln!(manifest, "{line}").map_err(io_error(&path))?;
        rows += 1;
        Ok(())
    })?;
    manifest
        .into_inner()
        .map_err(|e| io_error(&path)(e.into_error()))?
        .sync_all()
        .map_err(io_error(&path))?;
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
                "{}: artifact {} is listed twice",
                path.display(),
                dup.id
            )));
        }
    }
    Ok(rows)
}

/// Check the store files in `dir` against `manifest`: the same rows, each
/// with its hash and an intact blob. The row count.
fn check(dir: &Path, manifest: &HashMap<String, ManifestRow>) -> Result<u64> {
    // A damaged index leaves the scan below unchanged: ask SQLite too.
    let findings = crate::db::sqlite::integrity_findings(&dir.join(ARTIFACTS_FILE))?;
    if !findings.is_empty() {
        return Err(StoreError::Invalid(format!(
            "{} fails its integrity check: {}",
            dir.display(),
            findings.join("; ")
        )));
    }
    let store = SqliteArtifacts::open_read_only(dir)?;
    let blobs = BlobStore::new(dir.join(BLOBS));
    let mut rows = 0_u64;
    store.scan(&mut |r| {
        if manifest.get(&r.id) != Some(&manifest_row(&r)) {
            return Err(StoreError::Invalid(format!(
                "artifact {} does not match the manifest",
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

/// Check a package: every row matches the manifest and every blob its hash.
/// The number of artifact versions.
///
/// # Errors
///
/// [`StoreError::Invalid`] naming the first mismatch, otherwise
/// [`StoreError::Engine`] if the package cannot be read.
pub fn verify(package: &Path) -> Result<u64> {
    check(package, &read_manifest(package)?)
}

/// Restore `package` as a new store at `store_dir` and check it against the
/// manifest. The number of versions restored.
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
        return Err(StoreError::Invalid(format!(
            "artifact restore: {} already exists",
            store_dir.display()
        )));
    }
    let manifest = read_manifest(package)?;
    check(package, &manifest)?;
    let partial = partial_of(store_dir);
    if partial.symlink_metadata().is_ok() {
        return Err(StoreError::Invalid(format!(
            "artifact restore: {} already exists; check and remove it first. Nothing was written",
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

fn put_back(
    package: &Path,
    partial: &Path,
    manifest: &HashMap<String, ManifestRow>,
) -> Result<u64> {
    let file = partial.join(ARTIFACTS_FILE);
    std::fs::copy(package.join(ARTIFACTS_FILE), &file).map_err(io_error(&file))?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(&file)
        .and_then(|f| f.sync_all())
        .map_err(io_error(&file))?;
    let from = BlobStore::new(package.join(BLOBS));
    let to = BlobStore::new(partial.join(BLOBS));
    for row in manifest.values() {
        to.put_durable(&verified_blob(&from, &row.id, &row.body_hash)?)
            .map_err(io_error(to.root()))?;
    }
    check(partial, manifest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::artifacts::{ArtifactLog, NewArtifact};

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "artifact_backup_{name}_{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn store_with_artifacts(root: &Path) -> std::path::PathBuf {
        let dir = root.join("store");
        let mut log = ArtifactLog::new(
            SqliteArtifacts::open(&dir).unwrap(),
            BlobStore::new(dir.join(BLOBS)),
        );
        for (id, body) in [("a1", "one"), ("a2", "two")] {
            log.ingest(&NewArtifact {
                source: "raindrop",
                source_id: id,
                body,
                tags: &["t".to_owned()],
                ingested_at: "2026-12-01T00:00:00Z",
                ..NewArtifact::default()
            })
            .unwrap();
        }
        BlobStore::new(dir.join(BLOBS)).put(b"orphan").unwrap();
        dir
    }

    #[test]
    fn a_package_round_trips_through_restore() {
        let root = scratch("round");
        let store = store_with_artifacts(&root);
        let package = root.join("b.artifacts");
        assert_eq!(create(&store, &package).unwrap(), 2);
        assert!(!partial_of(&package).exists());
        assert_eq!(verify(&package).unwrap(), 2);
        assert!(!BlobStore::new(package.join(BLOBS))
            .path(&content_key(b"orphan"))
            .exists());
        assert!(create(&store, &package).is_err(), "an existing package");
        if !NO_REPLACE_RENAME {
            assert!(restore(&package, &root.join("r")).is_err());
            return;
        }
        let restored = root.join("restored");
        assert_eq!(restore(&package, &restored).unwrap(), 2);
        assert_eq!(
            SqliteArtifacts::open(&restored).unwrap().count().unwrap(),
            2
        );
        assert_eq!(
            check(&restored, &read_manifest(&package).unwrap()).unwrap(),
            2
        );
        assert!(restore(&package, &restored).is_err(), "never over a store");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_missing_or_altered_blob_and_a_tampered_row_fail_verify() {
        let root = scratch("tamper");
        let store = store_with_artifacts(&root);
        let package = root.join("b.artifacts");
        create(&store, &package).unwrap();
        let blobs = BlobStore::new(package.join(BLOBS));
        let path = blobs.path(&content_key(b"one"));
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, b"changed").unwrap();
        assert!(verify(&package).unwrap_err().to_string().contains("hash"));
        std::fs::remove_file(&path).unwrap();
        assert!(verify(&package)
            .unwrap_err()
            .to_string()
            .contains("missing"));
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(verify(&package).unwrap(), 2);
        let conn = rusqlite::Connection::open(package.join(ARTIFACTS_FILE)).unwrap();
        conn.execute_batch("DROP TRIGGER artifacts_no_update; UPDATE artifacts SET title = 'x'")
            .unwrap();
        drop(conn);
        assert!(verify(&package)
            .unwrap_err()
            .to_string()
            .contains("manifest"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_damaged_index_fails_verify_though_the_scan_is_unchanged() {
        let root = scratch("index");
        let store = store_with_artifacts(&root);
        let package = root.join("b.artifacts");
        create(&store, &package).unwrap();
        let file = package.join(ARTIFACTS_FILE);
        let mut bytes = std::fs::read(&file).unwrap();
        let at = bytes.len() - 1024;
        bytes[at..].fill(0xA5);
        std::fs::write(&file, bytes).unwrap();
        assert!(verify(&package).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_empty_store_packages_as_zero_rows_and_a_missing_parent_is_refused() {
        let root = scratch("empty");
        let store = root.join("store");
        SqliteArtifacts::open(&store).unwrap();
        let package = root.join("b.artifacts");
        assert_eq!(create(&store, &package).unwrap(), 0);
        assert_eq!(verify(&package).unwrap(), 0);
        assert!(create(&store, &root.join("no/such/b.artifacts")).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
