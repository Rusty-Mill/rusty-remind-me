//! Dialog rows are the verbatim record: no generic path edits or deletes one.
//!
//! A dialog (category [`DIALOG_CATEGORY`]) is often the only copy of a
//! conversation, and a delete cannot be undone (ADR-0024). Until the
//! append-only transcript store lands (#528), the record is protected where
//! it sits: every generic write path that would edit, supersede, merge or
//! delete a live dialog asks [`refuse_dialog_edit`] first, the same way
//! project claims are protected by [`crate::project::refuse_claim_edit`].
//!
//! Writes that do not go through the generic paths stay: a capture writes
//! its dialog, and a session transcript's recapture grows it in place with a
//! `recapture` revision of what it replaced (`transcript.rs`). Reads, and the
//! access bookkeeping a read writes, are not edits.

use crate::db::{Result, StoreError};
use crate::models::{Memory, DIALOG_CATEGORY};

/// Whether `memory` is a protected dialog row.
pub fn is_dialog(memory: &Memory) -> bool {
    memory.category == DIALOG_CATEGORY
}

/// Whether `memory`'s text lives in the dialog store: a dialog row that is
/// not a capture's summary half. A summary may carry the caller's category,
/// `dialog` included, but only the dialog half and its continuations are
/// appended to the store (`capture::insert_half`), so a summary is searched
/// and read from `memories` in every mode.
pub fn is_store_dialog(memory: &Memory) -> bool {
    is_dialog(memory) && memory.metadata.get("type").and_then(|t| t.as_str()) != Some("summary")
}

/// Metadata key the S2 strip sets on a `memories` dialog row whose text was
/// emptied: the text lives only in the dialog store (D219, D229).
pub const STUB_KEY: &str = "dialog_store";

/// Whether `memory` is a body-less stub (D219): its text is in the dialog
/// store only, so its own `content` is never compared or appended.
pub fn is_stub(memory: &Memory) -> bool {
    memory.metadata.get(STUB_KEY).and_then(|v| v.as_bool()) == Some(true)
}

/// Refuse a dialog-body write ([`crate::db::memories::MemoryStore::set_dialog_body`])
/// to a row that is not a store dialog: checked by a backend inside the write
/// on the row's stored `category` and `metadata` text.
pub fn refuse_unless_store_dialog(id: &str, category: &str, metadata: &str) -> Result<()> {
    let summary = serde_json::from_str::<serde_json::Value>(metadata)
        .ok()
        .and_then(|m| {
            m.get("type")
                .and_then(|t| t.as_str())
                .map(|t| t == "summary")
        })
        .unwrap_or(false);
    if category == DIALOG_CATEGORY && !summary {
        return Ok(());
    }
    Err(StoreError::Invalid(format!(
        "memory {id} is not a dialog whose text the dialog store keeps; its body is not set here"
    )))
}

/// Refuse an edit, supersede, merge or delete of a dialog row.
pub fn refuse_dialog_edit(memory: &Memory) -> Result<()> {
    refuse_category(&memory.id, &memory.category)
}

/// [`refuse_dialog_edit`] for a row known by id and category: what a store
/// adapter checks inside the write that would change it, so nothing can
/// slip in between a read and the write.
pub fn refuse_category(id: &str, category: &str) -> Result<()> {
    if category != DIALOG_CATEGORY {
        return Ok(());
    }
    Err(StoreError::Invalid(format!(
        "memory {id} is a dialog (the verbatim record) and cannot be edited or deleted"
    )))
}

/// Refuse an edit or delete of a memory that is append-only: a project claim
/// or a dialog row.
pub fn refuse_protected_edit(memory: &Memory) -> Result<()> {
    crate::project::refuse_claim_edit(memory)?;
    refuse_dialog_edit(memory)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory(category: &str) -> Memory {
        let mut row = crate::db::memories::NewMemory::new("m1", "said", "2026-11-21T00:00:00Z");
        row.category = category.into();
        crate::db::engine::memories::MemoryRow::from_new(&row).to_memory()
    }

    #[test]
    fn a_dialog_is_refused_with_its_id() {
        let refused = refuse_dialog_edit(&memory(DIALOG_CATEGORY)).unwrap_err();
        assert!(refused.to_string().contains("m1 is a dialog"), "{refused}");
    }

    #[test]
    fn other_categories_pass() {
        for category in ["conversation", "skeleton", "fact", "general"] {
            assert!(refuse_dialog_edit(&memory(category)).is_ok(), "{category}");
        }
    }
}
