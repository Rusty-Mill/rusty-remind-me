//! Per-memory edit history and rollback.
//!
//! # Where revisions are written, and where they deliberately are not
//!
//! Issue #109 warns that "a revision row has to be written by every existing
//! mutation path" and lists seven tools, then asks for that list to be audited
//! against the reference rather than assumed. The audit answer is that the
//! reference writes revisions from **exactly one** place: its update path
//! (`tools/crud.py`'s `_apply_memory_field_update`). Reclassify, normalize,
//! annotate, consolidate and decompose record nothing.
//!
//! That is followed here rather than "corrected", and the reasoning holds up:
//! a revision exists to recover a value a human replaced, and the other paths
//! either add derived data alongside the original (normalize, decompose,
//! annotate) or change classification metadata that is itself recomputable
//! (reclassify). Recording all of them would bury the edits worth reverting in
//! machine-generated noise.
//!
//! # What counts as an edit
//!
//! Only the columns an update can change — content, category, tags, metadata,
//! sensitive — and only when the incoming value genuinely differs from what is
//! stored. Two consequences fall out, both wanted:
//!
//! - a same-value update creates no revision, mirroring the outbox trigger's
//!   "only on genuine change" discipline (issue #100);
//! - access tracking, which writes `accessed_at`/`access_count` and no tracked
//!   column, never produces one. A vault would otherwise accumulate a revision
//!   per read.

use crate::db::history::{Revisions, Tracked};
use crate::db::Result;
use crate::db::{Store, StoreError};
use crate::models::{MemoryRevision, RevertOutcome};

/// Snapshot a memory's current tracked columns before an update overwrites
/// them.
///
/// Call **before** applying the update, inside the same transaction, so a
/// crash between the two cannot leave one without the other.
///
/// `reason` is free text stored on the captured revision — a plain update
/// leaves it `None`; a revert records what it was reverting to.
///
/// Returns whether a revision was actually written, which is false when
/// nothing tracked changed.
pub fn capture_revision(
    store: &Store<'_>,
    memory_id: &str,
    incoming: &TrackedChanges,
    reason: Option<&str>,
) -> Result<bool> {
    if incoming.is_empty() {
        return Ok(false);
    }

    let revisions = Revisions::new(store);
    let Some(current) = revisions.current(memory_id)? else {
        return Ok(false);
    };
    if !incoming.differs_from(&current) {
        return Ok(false);
    }
    revisions.insert(
        memory_id,
        &current,
        &chrono::Utc::now().to_rfc3339(),
        reason,
    )?;
    Ok(true)
}

/// The tracked columns an update is about to set, in their stored form.
///
/// Deliberately the *stored* representation — tags and metadata as their JSON
/// strings — so the comparison against the current row is like-for-like. A
/// comparison done on the parsed values would call a metadata re-serialisation
/// with reordered keys a change and record a spurious revision.
#[derive(Debug, Default, Clone)]
pub struct TrackedChanges {
    pub content: Option<String>,
    pub category: Option<String>,
    pub tags_json: Option<String>,
    pub metadata_json: Option<String>,
    pub sensitive: Option<bool>,
    /// `None` leaves the project alone; `Some(None)` clears it, which only a
    /// revert does.
    pub project: Option<Option<String>>,
}

impl TrackedChanges {
    fn is_empty(&self) -> bool {
        self.content.is_none()
            && self.category.is_none()
            && self.tags_json.is_none()
            && self.metadata_json.is_none()
            && self.sensitive.is_none()
            && self.project.is_none()
    }

    fn differs_from(&self, stored: &Tracked) -> bool {
        self.content.as_deref().is_some_and(|v| v != stored.content)
            || self
                .category
                .as_deref()
                .is_some_and(|v| v != stored.category)
            || self.tags_json.as_deref().is_some_and(|v| v != stored.tags)
            || self
                .metadata_json
                .as_deref()
                .is_some_and(|v| v != stored.metadata)
            || self
                .sensitive
                .is_some_and(|v| v != stored.sensitive.unwrap_or(false))
            || self
                .project
                .as_ref()
                .is_some_and(|v| stored.project.as_ref() != Some(v))
    }
}

/// A memory's revisions, newest first.
///
/// Ordered by `edited_at` then `id` so revisions captured within the same
/// clock tick still come back in the order they were written — otherwise a
/// burst of edits would list in an arbitrary order and the ids a caller passes
/// to revert would not mean what the list implied.
pub fn history(store: &Store<'_>, memory_id: &str, limit: usize) -> Result<Vec<MemoryRevision>> {
    Revisions::new(store).list(memory_id, limit)
}

/// Whether a memory exists and is not soft-deleted.
pub fn memory_is_live(store: &Store<'_>, memory_id: &str) -> Result<bool> {
    Revisions::new(store).is_live(memory_id)
}

/// Restore a memory's tracked columns to a prior revision.
///
/// Reverting is itself an edit: it bumps `updated_at`, enters the sync outbox
/// like any other change, and captures a revision of the state *just before*
/// the revert — so a revert can itself be reverted.
///
/// The revision id must belong to this memory. One that does not is an error
/// rather than a silent no-op, because the two are indistinguishable to a
/// caller who mistyped an id.
pub fn revert(
    store: &Store<'_>,
    memory_id: &str,
    revision_id: i64,
    reason: Option<&str>,
) -> Result<RevertOutcome> {
    if !memory_is_live(store, memory_id)? {
        return Ok(RevertOutcome::MemoryNotFound);
    }

    let revisions = Revisions::new(store);
    let Some(mut target) = revisions.revision(memory_id, revision_id)? else {
        return Ok(RevertOutcome::RevisionNotFound);
    };

    // A revision captured before the `sensitive` column existed has no value
    // for it. Falling back to "not sensitive" rather than refusing keeps old
    // revisions revertable, which is the whole point of keeping them.
    target.sensitive = Some(target.sensitive.unwrap_or(false));

    let stated = reason
        .map(str::to_string)
        .unwrap_or_else(|| format!("revert to revision {}", revision_id));
    // One page, restore first and revision last: revisions are written
    // outside the page's undo log (9e99968), so a restore that refuses (a
    // dialog row, checked inside that write, #1616) must leave none behind.
    let restored = store.transaction(|page| -> Result<bool> {
        let revisions = Revisions::new(page);
        let Some(before) = revisions.current(memory_id)? else {
            return Ok(false);
        };
        let now = chrono::Utc::now().to_rfc3339();
        // A revert is an edit: it keeps a hold a person has not released.
        let target = Tracked {
            metadata: revert_metadata(&target.metadata, &before.metadata, &now)?,
            ..target.clone()
        };
        let changes = TrackedChanges {
            content: Some(target.content.clone()),
            category: Some(target.category.clone()),
            tags_json: Some(target.tags.clone()),
            metadata_json: Some(target.metadata.clone()),
            sensitive: target.sensitive,
            // Unknown in a revision from before v33: the project is left alone.
            project: target.project.clone(),
        };
        if changes.is_empty() || !changes.differs_from(&before) {
            // Nothing tracked differs, so the memory already holds this
            // revision's values. Reporting that beats writing a no-op
            // revision and an outbox row that says nothing changed.
            return Ok(false);
        }
        revisions.restore(memory_id, &target, &now)?;
        revisions.insert(memory_id, &before, &now, Some(&stated))?;
        Ok(true)
    })?;
    if !restored {
        return Ok(RevertOutcome::NoChange);
    }

    // Content changed means the stored vectors describe text that is no longer
    // there. Best-effort, like every other embed in this crate: a missing
    // embedder leaves the memory keyword-searchable rather than failing an
    // edit that already committed.
    if let Some(embedder) = crate::embedder::available_embedder() {
        let _ = crate::vectors::embed_and_store(store, &*embedder, memory_id, &target.content);
    }

    Ok(RevertOutcome::Reverted { revision_id })
}

/// The metadata a revert to `target` stores over `before`, by the current
/// writer's quarantine rules ([`crate::quarantine::on_edit`]): a hold stays
/// until a person releases it, and a capture-only credential's revert is
/// held. A revision whose metadata is not JSON is restored as it is, unless
/// those rules would have to change it.
fn revert_metadata(target: &str, before: &str, now: &str) -> Result<String> {
    use crate::quarantine::{is_quarantined, on_edit, Editor};
    let stored: serde_json::Value = serde_json::from_str(before).unwrap_or_default();
    let editor = Editor::current();
    let Ok(supplied) = serde_json::from_str::<serde_json::Value>(target) else {
        if is_quarantined(&stored) || editor.capture {
            return Err(StoreError::Invalid(
                "the revision's metadata is not JSON, so the quarantine cannot be kept".into(),
            ));
        }
        return Ok(target.to_string());
    };
    let metadata = on_edit(supplied, &stored, &editor, now).map_err(StoreError::Invalid)?;
    Ok(metadata.to_string())
}

/// How much of a revision's content the markdown preview shows.
///
/// Matches the reference's `_REVISION_PREVIEW_CHARS` (`formatting.py:91`).
const REVISION_PREVIEW_CHARS: usize = 200;

/// Render one revision as the reference's `_fmt_revision_md` does.
fn render_revision_markdown(revision: &MemoryRevision) -> String {
    // Truncate by *characters*, not bytes: slicing a multi-byte codepoint
    // would panic, and a revision is arbitrary user content.
    let mut preview: String = revision
        .content
        .chars()
        .take(REVISION_PREVIEW_CHARS)
        .collect();
    if revision.content.chars().count() > REVISION_PREVIEW_CHARS {
        preview.push('…');
    }
    let mut line = format!(
        "- **Revision `{}`** ({}) — category: {} — {}",
        revision.id, revision.edited_at, revision.category, preview
    );
    if let Some(reason) = revision
        .revision_reason
        .as_ref()
        .filter(|r| !r.trim().is_empty())
    {
        line.push_str(&format!("  _{}_", reason));
    }
    line
}

/// Render a memory's revision history the way the reference's `_fmt_revisions`
/// does (`formatting.py:114`), including the empty-history sentence.
///
/// Kept byte-compatible with the reference for the same reason
/// `reminders::render_memories_markdown` is: this text is what a model reads
/// back, and a different shape is a different prompt.
pub fn render_revisions_markdown(memory_id: &str, revisions: &[MemoryRevision]) -> String {
    if revisions.is_empty() {
        return format!("_No revision history for memory `{}`._", memory_id);
    }
    let mut lines = vec![format!(
        "**{} revision(s) for memory `{}`, newest first:**\n",
        revisions.len(),
        memory_id
    )];
    lines.extend(revisions.iter().map(render_revision_markdown));
    lines.join("\n")
}
