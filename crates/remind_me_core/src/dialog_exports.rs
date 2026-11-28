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

/// Export files by the import id they produced.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Exports {
    by_import: HashMap<String, PathBuf>,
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
            match ledger.chat_import_with_hash(&hash_bytes(&bytes))? {
                Some(import_id) => {
                    exports.count.matched += 1;
                    exports.by_import.insert(import_id, path);
                }
                None => exports.count.unmatched += 1,
            }
        }
        Ok(exports)
    }

    /// The bytes of the export that produced `import_id`, if one was found.
    ///
    /// # Errors
    ///
    /// [`StoreError`] if the file cannot be read again.
    pub fn bytes(&self, import_id: &str) -> Result<Option<Vec<u8>>> {
        self.by_import
            .get(import_id)
            .map(|path| std::fs::read(path).map_err(|e| io_error(path, &e)))
            .transpose()
    }
}

fn io_error(path: &Path, e: &std::io::Error) -> StoreError {
    StoreError::Engine(format!("export {}: {e}", path.display()))
}
