//! Dialog text from the dialog store in primary mode (#1655, D211).
//!
//! In [`Mode::Primary`] the store is the record of what was said, so every
//! read of a dialog row's text goes through [`body_from_store`]: the body is
//! read by id and checked against its hash. The `memories` row still supplies
//! everything else (title, tags, sensitivity, links), and still decides
//! visibility (D175). Other modes, and an in-memory database, keep the
//! `memories` text.

use crate::blobs::BlobStore;
use crate::db::dialogs::{dir_beside, DialogLog, DialogStore};
use crate::db::sqlite::{SqliteDialogs, DIALOGS_FILE};
use crate::db::{Result, Store, StoreError};
use crate::dialog_shadow::Mode;
use crate::models::Memory;

/// Put the dialog store's body into `memory` when its text lives in the store
/// ([`crate::dialog::is_store_dialog`]) and the mode is primary. Other rows,
/// a summary half filed as a dialog included, are left as they are.
///
/// # Errors
///
/// [`StoreError::Invalid`] when the store or the row is missing (a dialog the
/// store does not hold is never read from `memories` instead);
/// [`StoreError::Engine`] when its blob is missing or does not match.
pub fn body_from_store(store: &Store<'_>, memory: &mut Memory) -> Result<()> {
    if crate::dialog_shadow::mode() != Mode::Primary || !crate::dialog::is_store_dialog(memory) {
        return Ok(());
    }
    let Some(dir) = store.path().and_then(dir_beside) else {
        return Ok(());
    };
    let file = dir.join(DIALOGS_FILE);
    if !file.is_file() {
        return Err(StoreError::Invalid(format!(
            "dialog {} is read from the dialog store in primary mode, and {} does not exist",
            memory.id,
            file.display()
        )));
    }
    let dialogs = SqliteDialogs::open_read_only(&file)?;
    let record = dialogs.get(&memory.id)?.ok_or_else(|| {
        StoreError::Invalid(format!("dialog {} is not in the dialog store", memory.id))
    })?;
    memory.content = DialogLog::new(dialogs, BlobStore::new(dir.join("blobs"))).body(&record)?;
    Ok(())
}
