//! Dialog text from the dialog store in primary mode (#1655, D211, D231).
//!
//! In [`Mode::Primary`] the store is the record of what was said, so every
//! read of a dialog row's text goes through [`body_from_store`] or
//! [`bodies_from_store`]: the body is read by id and checked against its
//! hash. The `memories` row still supplies everything else (title, tags,
//! sensitivity, links), and still decides visibility (D175). Other modes,
//! and an in-memory database, keep the `memories` text.
//!
//! After the S2 strip a `memories` dialog row is a body-less stub, so a
//! reader that shows or exports dialog text calls this, never the row's own
//! `content`; a missing or bad blob is an error, never empty text.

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
/// See [`bodies_from_store`].
pub fn body_from_store(store: &Store<'_>, memory: &mut Memory) -> Result<()> {
    bodies_from_store(store, std::iter::once(memory))
}

/// [`body_from_store`] for each of `rows`, opening the store once.
///
/// # Errors
///
/// [`StoreError::Invalid`] when the store or a row is missing (a dialog the
/// store does not hold is never read from `memories` instead);
/// [`StoreError::Engine`] when a blob is missing or does not match.
pub fn bodies_from_store<'a>(
    store: &Store<'_>,
    rows: impl IntoIterator<Item = &'a mut Memory>,
) -> Result<()> {
    if crate::dialog_shadow::mode() != Mode::Primary {
        return Ok(());
    }
    let mut wanted = rows
        .into_iter()
        .filter(|m| crate::dialog::is_store_dialog(m))
        .peekable();
    let Some(first) = wanted.peek() else {
        return Ok(());
    };
    let Some(dir) = store.path().and_then(dir_beside) else {
        return Ok(());
    };
    let file = dir.join(DIALOGS_FILE);
    if !file.is_file() {
        return Err(StoreError::Invalid(format!(
            "dialog {} is read from the dialog store in primary mode, and {} does not exist",
            first.id,
            file.display()
        )));
    }
    let log = DialogLog::new(
        SqliteDialogs::open_read_only(&file)?,
        BlobStore::new(dir.join("blobs")),
    );
    for memory in wanted {
        let record = log.store().get(&memory.id)?.ok_or_else(|| {
            StoreError::Invalid(format!("dialog {} is not in the dialog store", memory.id))
        })?;
        memory.content = log.body(&record)?;
    }
    Ok(())
}

/// The dialog store's text for row `id` in primary mode, for a reader that
/// holds no [`Memory`]: `None` in another mode, with no store, or when the
/// store does not hold `id` (a summary half filed as a dialog keeps its text
/// in `memories`).
///
/// # Errors
///
/// The store's error, or [`StoreError::Engine`] when the blob is missing or
/// does not match.
pub fn text_by_id(store: &Store<'_>, id: &str) -> Result<Option<String>> {
    if crate::dialog_shadow::mode() != Mode::Primary {
        return Ok(None);
    }
    let Some(dir) = store.path().and_then(dir_beside) else {
        return Ok(None);
    };
    let file = dir.join(DIALOGS_FILE);
    if !file.is_file() {
        return Ok(None);
    }
    let log = DialogLog::new(
        SqliteDialogs::open_read_only(&file)?,
        BlobStore::new(dir.join("blobs")),
    );
    match log.store().get(id)? {
        Some(record) => log.body(&record).map(Some),
        None => Ok(None),
    }
}
