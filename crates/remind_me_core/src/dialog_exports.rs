//! Original chat exports supplied by hand for the dialog backfill dry run
//! (#528, Nano's "Supply the original exports", D154). Read only.
//!
//! The July imports were written before raw transcripts were archived, so
//! `dialog_split` has no bytes to split them by. Nano can point the dry run
//! at a folder of the original export files instead. Each file is matched
//! to the import it produced by the content hash the import ledger
//! recorded (`chat_imports.hash`), never by its name, so a renamed or stray
//! file cannot take another import's place (D155).
//!
//! The folder is read in two steps so bulk file I/O never runs under the
//! daemon's database lock: [`ExportFiles::read`] reads and hashes every
//! file, within [`Limits`], with no store; [`Exports::matched`] then only
//! looks the hashes up. The bytes kept are the very bytes that were hashed,
//! so a file changed on disk afterwards cannot reach the split. Only one
//! scan runs per process at a time ([`ScanSlot`]), so concurrent requests
//! cannot each hold [`Limits::total_bytes`].
//!
//! Precondition: the folder is trusted and stable while it is read, as
//! the operator's own copy of their exports. Symlinks and subfolders are
//! skipped by their entry type, and an opened handle must still be a
//! regular file, but an entry swapped for a symlink to another regular
//! file between those two checks is not detected.

use crate::db::imports::ImportLedger;
use crate::db::{Result, Store, StoreError};
use crate::importer::hash_bytes;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// What a scan of the export folder found.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportDirCount {
    /// Regular files read, one level deep.
    pub files: u64,
    /// Of `files`, how many hash to a recorded chat import.
    pub matched: u64,
    /// Of `files`, how many match no import.
    pub unmatched: u64,
    /// Entries that are not regular files (folders, links), left unread.
    pub skipped: u64,
}

/// Bounds on one scan, so a wrong folder fails fast instead of filling
/// memory: every file read is held until its hash is looked up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Most regular files read.
    pub files: u64,
    /// Largest single file, in bytes.
    pub file_bytes: u64,
    /// Most bytes read in all.
    pub total_bytes: u64,
}

impl Limits {
    /// 256 files, 512 MiB each, 1 GiB in all: well above one person's chat
    /// exports, well below the host's memory.
    pub const DEFAULT: Self = Self {
        files: 256,
        file_bytes: 512 << 20,
        total_bytes: 1 << 30,
    };
}

/// Whether a scan is running in this process.
static SCANNING: AtomicBool = AtomicBool::new(false);

/// The one export-folder scan allowed at a time in this process; the slot
/// frees when this is dropped.
#[derive(Debug)]
pub struct ScanSlot(());

impl ScanSlot {
    /// Take the slot, or `None` while another scan holds it.
    pub fn try_take() -> Option<Self> {
        SCANNING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self(()))
    }
}

impl Drop for ScanSlot {
    fn drop(&mut self) {
        SCANNING.store(false, Ordering::Release);
    }
}

/// Every regular file directly in a folder, read and hashed, with no store.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExportFiles {
    /// Hash and bytes of each file read.
    files: Vec<(String, Vec<u8>)>,
    skipped: u64,
}

impl ExportFiles {
    /// Read and hash every regular file directly in `dir`. Symlinks and
    /// subfolders are skipped, never followed.
    ///
    /// # Errors
    ///
    /// [`StoreError`] if `dir` or a file in it cannot be read, or the
    /// folder is over `limits`.
    pub fn read(dir: &Path, limits: Limits) -> Result<Self> {
        let mut out = Self::default();
        let mut total: u64 = 0;
        let entries = std::fs::read_dir(dir).map_err(|e| io_error(dir, &e))?;
        for entry in entries {
            let path = entry.map_err(|e| io_error(dir, &e))?.path();
            let meta = std::fs::symlink_metadata(&path).map_err(|e| io_error(&path, &e))?;
            if !meta.is_file() {
                out.skipped += 1;
                continue;
            }
            if out.files.len() as u64 == limits.files {
                return Err(over(dir, format!("more than {} files", limits.files)));
            }
            let left = limits.total_bytes - total;
            let cap = limits.file_bytes.min(left);
            let Some(bytes) = read_bounded(&path, meta.len(), cap)? else {
                let why = if cap < limits.file_bytes {
                    format!("more than {} bytes", limits.total_bytes)
                } else {
                    format!("{} over {} bytes", path.display(), limits.file_bytes)
                };
                return Err(over(dir, why));
            };
            total += bytes.len() as u64;
            out.files.push((hash_bytes(&bytes), bytes));
        }
        Ok(out)
    }
}

/// Read `path` through a reader capped at `cap` + 1 bytes, so a file that
/// is, or grows, larger than `cap` is refused without being read whole.
/// `None` when it is over.
pub(crate) fn read_bounded(path: &Path, len: u64, cap: u64) -> Result<Option<Vec<u8>>> {
    if len > cap {
        return Ok(None);
    }
    let file = std::fs::File::open(path).map_err(|e| io_error(path, &e))?;
    let opened = file.metadata().map_err(|e| io_error(path, &e))?;
    if !opened.is_file() {
        return Err(over(path, "is no longer a regular file".into()));
    }
    let mut bytes = Vec::with_capacity(usize::try_from(len).unwrap_or(0));
    file.take(cap.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| io_error(path, &e))?;
    Ok((bytes.len() as u64 <= cap).then_some(bytes))
}

/// Export bytes by the import id they produced.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Exports {
    /// Import id to the matched file's ledger hash and its bytes.
    by_import: HashMap<String, (String, Vec<u8>)>,
    pub count: ExportDirCount,
}

impl Exports {
    /// Look each file's hash up in the import ledger, keeping only the
    /// bytes of files that produced an import. No file is read here.
    ///
    /// # Errors
    ///
    /// [`StoreError`] if the ledger cannot be queried.
    pub fn matched(store: &Store<'_>, files: ExportFiles) -> Result<Self> {
        let ledger = ImportLedger::new(store);
        let mut exports = Self {
            count: ExportDirCount {
                files: files.files.len() as u64,
                skipped: files.skipped,
                ..ExportDirCount::default()
            },
            ..Self::default()
        };
        for (hash, bytes) in files.files {
            match ledger.chat_import_with_hash(&hash)? {
                Some(import_id) => {
                    exports.count.matched += 1;
                    exports.by_import.insert(import_id, (hash, bytes));
                }
                None => exports.count.unmatched += 1,
            }
        }
        Ok(exports)
    }

    /// Take the ledger hash and bytes of the export that produced
    /// `import_id`, as hashed.
    pub fn take(&mut self, import_id: &str) -> Option<(String, Vec<u8>)> {
        self.by_import.remove(import_id)
    }
}

fn io_error(path: &Path, e: &std::io::Error) -> StoreError {
    StoreError::Engine(format!("export {}: {e}", path.display()))
}

fn over(path: &Path, why: String) -> StoreError {
    StoreError::Engine(format!("export {}: {why}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str, files: &[(&str, usize)]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rm-exports-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (file, len) in files {
            std::fs::write(dir.join(file), vec![b'x'; *len]).unwrap();
        }
        dir
    }

    fn limits(files: u64, file_bytes: u64, total_bytes: u64) -> Limits {
        Limits {
            files,
            file_bytes,
            total_bytes,
        }
    }

    #[test]
    fn a_folder_exactly_at_every_limit_is_read() {
        let dir = folder("at", &[("a", 4), ("b", 4)]);

        let read = ExportFiles::read(&dir, limits(2, 4, 8)).unwrap();

        assert_eq!(read.files.len(), 2);
        assert_eq!(
            read.files[0].0,
            hash_bytes(&read.files[0].1),
            "bytes as hashed"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_folder_over_any_limit_is_refused() {
        let dir = folder("over", &[("a", 4), ("b", 4)]);

        assert!(ExportFiles::read(&dir, limits(1, 4, 8)).is_err(), "files");
        assert!(
            ExportFiles::read(&dir, limits(2, 3, 8)).is_err(),
            "one file"
        );
        assert!(ExportFiles::read(&dir, limits(2, 4, 7)).is_err(), "total");
        assert!(ExportFiles::read(&dir.join("missing"), Limits::DEFAULT).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn folders_do_not_count_against_the_file_limit() {
        let dir = folder("skip", &[("a", 1)]);
        std::fs::create_dir_all(dir.join("nested")).unwrap();

        let read = ExportFiles::read(&dir, limits(1, 1, 1)).unwrap();

        assert_eq!((read.files.len(), read.skipped), (1, 1));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_larger_than_its_size_said_is_refused_without_reading_it_whole() {
        let dir = folder("grew", &[("a", 10)]);
        let path = dir.join("a");

        assert_eq!(
            read_bounded(&path, 4, 4).unwrap(),
            None,
            "grew past the cap"
        );
        assert_eq!(
            read_bounded(&path, 10, 10).unwrap().map(|b| b.len()),
            Some(10)
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
