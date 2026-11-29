//! A dated listing of dialogs read from the dialog store (#1650, D172).
//!
//! A search with no query, a bounded `since`/`until` window and
//! `category: dialog` lists the window newest first. When the database has a
//! file, the rows come from the dialog store beside it, not from the
//! `memories` dialog rows. A missing store is an error that names it, never
//! a silent fall back to `memories`. A search the store cannot answer (tags,
//! entity, topic, repo, branch or writer filters, or a window over
//! `updated_at`/`occurred_at`, which the store does not hold) keeps the
//! `memories` path. The search API is unchanged.
//!
//! Each hit carries the stored row: id, capture id, session, project and
//! created time, with the first [`crate::db::dialogs::HEAD_BYTES`] of the
//! body as `content`. The store keeps no `source` column, so `source` is
//! `dialog_store`.

use crate::db::dialogs::{DialogRecord, DialogStore};
use crate::db::sqlite::SqliteDialogs;
use crate::db::{Result, Store, StoreError};
use crate::models::{Memory, MemorySearchInput, MemorySearchResult, DIALOG_CATEGORY};
use crate::time_window::{parse_rfc3339, TimeField};

/// `source` of a hit that came from the dialog store.
pub const SOURCE: &str = "dialog_store";

/// Whether `input` is a dated dialog listing the store can answer. The
/// caller has already found the query blank.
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

/// The dialogs in `input`'s window, newest first (ties by id, descending),
/// at most `input.limit`. `None` when `store` has no database file, so no
/// dialog store can exist and `memories` is the only place to look.
///
/// # Errors
///
/// [`StoreError::Invalid`] when the database has a file but no dialog store
/// beside it; [`StoreError`] if the store cannot be read.
pub fn list(
    store: &Store<'_>,
    input: &MemorySearchInput,
) -> Result<Option<Vec<MemorySearchResult>>> {
    if store.path().is_none() {
        return Ok(None);
    }
    let Some(file) = crate::dialog_reconcile::store_file(store) else {
        return Err(StoreError::Invalid(
            "the dialog store is missing beside the database: a dated dialog listing reads it, \
             not `memories`; run a capture with REMIND_ME_DIALOG_SHADOW=1 or the backfill"
                .into(),
        ));
    };
    let dialogs = SqliteDialogs::open_read_only(&file)?;
    let mut hits: Vec<(chrono::DateTime<chrono::Utc>, DialogRecord)> = Vec::new();
    dialogs.scan(&mut |r| {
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
        if let (true, Some(at)) = (wanted, parse_rfc3339(&r.created_at)) {
            hits.push((at, r));
        }
        Ok(())
    })?;
    hits.sort_by(|a, b| (b.0, &b.1.id).cmp(&(a.0, &a.1.id)));
    hits.truncate(input.limit);
    hits.into_iter()
        .map(|(_, r)| result(r))
        .collect::<Result<Vec<_>>>()
        .map(Some)
}

fn result(r: DialogRecord) -> Result<MemorySearchResult> {
    Ok(MemorySearchResult {
        memory: memory(r)?,
        score: 1.0,
        fts_score: None,
        vec_score: None,
        recency_score: None,
        vitality_score: None,
        idf_score: None,
        feedback_adjustment: None,
        rerank_score: None,
        search_method: None,
    })
}

/// A stored dialog as a `Memory`; fields the store does not hold take the
/// schema's defaults.
fn memory(r: DialogRecord) -> Result<Memory> {
    let row = serde_json::json!({
        "id": r.id,
        "content": r.head,
        "category": DIALOG_CATEGORY,
        "tags": [],
        "source": SOURCE,
        "metadata": {},
        "created_at": r.created_at,
        "updated_at": r.created_at,
        "capture_id": r.capture_id,
        "subject": null, "predicate": null, "object": null, "superseded_by": null,
        "decay_rate": 0.0,
        "vitality": 1.0,
        "base_weight": 1.0,
        "access_count": 0,
        "accessed_at": r.created_at,
        "doc_id": null, "chunk_index": null, "remind_at": null,
        "sensitive": false,
        "memory_type": null, "status": null, "node_id": null, "client": null,
        "source_capture_id": null, "deleted_at": null,
        "project": r.project,
        "session_id": r.session_id,
    });
    serde_json::from_value(row)
        .map_err(|e| StoreError::Engine(format!("dialog {} is not a memory: {e}", r.id)))
}
