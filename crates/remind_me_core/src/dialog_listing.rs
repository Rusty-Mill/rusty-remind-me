//! A dated dialog listing bounded by the dialog store (#1650, D172, D175).
//!
//! A search with no query, a bounded `since`/`until` window and
//! `category: dialog` lists the window newest first. When the database has a
//! file, a dialog is listed only if the dialog store beside it holds it in
//! the window. A missing store is an error that names it, never a silent
//! fall back to `memories`.
//!
//! The store keeps no visibility flag (`sensitive`), so it only decides
//! *which* dialogs are in the window. `memories` stays the authority on what
//! a caller may see: the search reads the row from there and applies every
//! existing filter (sensitive, scope, dormancy, expiry), so a dialog the
//! store holds but `memories` does not, or hides, is never returned. The
//! result is the `memories` row, not a copy built from the store.
//!
//! A search the store cannot answer (tags, entity, topic, repo, branch or
//! writer filters, or a window over `updated_at`/`occurred_at`, which the
//! store does not hold) keeps the `memories` path. The search API is
//! unchanged.

use crate::db::dialogs::DialogStore;
use crate::db::sqlite::SqliteDialogs;
use crate::db::{Result, Store, StoreError};
use crate::models::{MemorySearchInput, DIALOG_CATEGORY};
use crate::retrieval::Deadline;
use crate::time_window::TimeField;
use std::collections::HashSet;

/// Whether `input` is a dated dialog listing the store can bound. The caller
/// has already found the query blank.
pub fn wants(input: &MemorySearchInput) -> bool {
    input.category.as_deref() == Some(DIALOG_CATEGORY)
        && !input.window.is_unbounded()
        && input.window.field() == TimeField::Created
        && input.tags.as_ref().is_none_or(Vec::is_empty)
        && input.filters.entity.is_none()
        && input.filters.topic.is_none()
        && input.filters.repo.is_none()
        && input.scope.branch.is_none()
        && input.scope.written_by.is_none()
        && input.scope.project_status.is_none()
}

/// The ids of the dialogs the store holds in `input`'s window (and project
/// and session, when set). Only ids are kept, so memory grows with the ids
/// in the window, not with the store, and the scan stops with an error once
/// `deadline` has passed. `None` when the database has no file, so no dialog
/// store can exist and `memories` is the only place to look.
///
/// # Errors
///
/// [`StoreError::Invalid`] when the database has a file but no dialog store
/// beside it, or the deadline passed mid-scan; [`StoreError`] if the store
/// cannot be read.
pub fn ids(
    store: &Store<'_>,
    input: &MemorySearchInput,
    deadline: &Deadline,
) -> Result<Option<HashSet<String>>> {
    if store.path().is_none() {
        return Ok(None);
    }
    let Some(file) = crate::dialog_reconcile::store_file(store) else {
        return Err(StoreError::Invalid(
            "the dialog store is missing beside the database: a dated dialog listing reads it; \
             run a capture with REMIND_ME_DIALOG_SHADOW=1 or the backfill"
                .into(),
        ));
    };
    let dialogs = SqliteDialogs::open_read_only(&file)?;
    let mut found = HashSet::new();
    dialogs.scan(&mut |r| {
        if deadline.expired() {
            return Err(StoreError::Invalid(
                "the dialog store scan ran past the search deadline; narrow the window".into(),
            ));
        }
        let wanted = input
            .scope
            .project
            .as_ref()
            .is_none_or(|p| r.project.as_ref() == Some(p))
            && input
                .scope
                .session_id
                .as_ref()
                .is_none_or(|s| r.session_id.as_ref() == Some(s))
            && input.window.contains(&r.created_at, &r.created_at, || None);
        if wanted {
            found.insert(r.id);
        }
        Ok(())
    })?;
    Ok(Some(found))
}
