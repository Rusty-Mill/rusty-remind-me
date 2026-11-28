//! Original chat exports supplied by hand for the dialog backfill dry run
//! (#528, Nano's "Supply the original exports"). Read only.
//!
//! The July imports were written before raw transcripts were archived, so
//! `dialog_split` has no bytes to split them by. Nano can point the dry run
//! at a folder of the original export files instead. Each file is matched
//! to the import it produced by the content hash the import ledger
//! recorded (`chat_imports.hash`), never by its name, so a renamed or stray
//! file cannot take another import's place.

use crate::db::imports::ImportLedger;
use crate::db::{Result, Store, StoreError};
use crate::importer::hash_bytes;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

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

/// Export files, and the hash they were matched by, by the import id they
/// produced.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Exports {
    by_import: HashMap<String, (PathBuf, String)>,
    pub count: ExportDirCount,
}

impl Exports {
    /// Hash every regular file directly in `dir` and look each up in the
    /// import ledger. Symlinks and subfolders are skipped, never followed.
    ///
    /// # Errors
    ///
    /// [`StoreError`] if `dir` or a file in it cannot be read, or the
    /// ledger cannot be queried.
    pub fn scan(store: &Store<'_>, dir: &Path) -> Result<Self> {
        let ledger = ImportLedger::new(store);
        let mut exports = Self::default();
        let entries = std::fs::read_dir(dir).map_err(|e| io_error(dir, &e))?;
        for entry in entries {
            let path = entry.map_err(|e| io_error(dir, &e))?.path();
            let meta = std::fs::symlink_metadata(&path).map_err(|e| io_error(&path, &e))?;
            if !meta.is_file() {
                exports.count.skipped += 1;
                continue;
            }
            let bytes = std::fs::read(&path).map_err(|e| io_error(&path, &e))?;
            exports.count.files += 1;
            let hash = hash_bytes(&bytes);
            match ledger.chat_import_with_hash(&hash)? {
                Some(import_id) => {
                    exports.count.matched += 1;
                    exports.by_import.insert(import_id, (path, hash));
                }
                None => exports.count.unmatched += 1,
            }
        }
        Ok(exports)
    }

    /// The bytes of the export that produced `import_id`, if one was found.
    /// They are read again, so only the path is held between scan and split,
    /// and must still hash to what the scan matched.
    ///
    /// # Errors
    ///
    /// [`StoreError`] if the file cannot be read again or changed since the
    /// scan.
    pub fn bytes(&self, import_id: &str) -> Result<Option<Vec<u8>>> {
        let Some((path, hash)) = self.by_import.get(import_id) else {
            return Ok(None);
        };
        let bytes = std::fs::read(path).map_err(|e| io_error(path, &e))?;
        if hash_bytes(&bytes) != *hash {
            return Err(StoreError::Engine(format!(
                "export {} changed during the dry run",
                path.display()
            )));
        }
        Ok(Some(bytes))
    }
}

fn io_error(path: &Path, e: &std::io::Error) -> StoreError {
    StoreError::Engine(format!("export {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_export_changed_after_the_scan_is_refused() {
        let dir = std::env::temp_dir().join(format!("rm-exports-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("conversations.json");
        std::fs::write(&path, b"[1]").unwrap();
        let exports = Exports {
            by_import: HashMap::from([("imp".to_string(), (path.clone(), hash_bytes(b"[1]")))]),
            count: ExportDirCount::default(),
        };

        assert_eq!(exports.bytes("imp").unwrap().as_deref(), Some(&b"[1]"[..]));
        assert_eq!(exports.bytes("other").unwrap(), None);
        std::fs::write(&path, b"[2]").unwrap();
        assert!(exports.bytes("imp").is_err(), "replaced after the scan");
        let _ = std::fs::remove_dir_all(dir);
    }
}
