//! Conversation capture: a verbatim dialog and its summary, stored as two
//! linked memories.
//!
//! The pair shares a `capture_id`, which is the handle everything downstream
//! keys on — `remind_me_get_capture` to retrieve both halves, and
//! `remind_me_decompose` to break the capture into atomic facts.

use crate::db::curation::Curation;
use crate::db::memories::{Memories, NewMemory};
use crate::db::Result;
use crate::db::Store;
use crate::entity::{maybe_link_entity_relation, supersede_contradicting_facts};
use crate::models::{
    AutoCaptureInput, Capture, CaptureResult, DecomposeBatchInput, DecomposeBatchResult,
    DecomposeInput, DecomposeResult, Memory, UndecomposedCapture, WriteContext, CAPTURE_SOURCE,
    CAPTURE_TITLE_CHARS, DECOMPOSE_BATCH_MAX, DECOMPOSE_BATCH_MIN, DECOMPOSITION_SOURCE,
    DIALOG_CATEGORY, FACT_CATEGORY, UNCLASSIFIED,
};
use crate::vitality::{calculate_vitality, get_decay_rate, get_source_prior, get_type_prior};
use chrono::Utc;

/// Derive a display title from a summary when the caller supplied none.
///
/// First line, capped — a summary's opening line is the closest thing to a
/// headline it has. Either source is redacted whole first: the title is
/// metadata, which the halves' own redaction does not reach.
fn derive_title(title: &str, summary: &str) -> String {
    let supplied = title.trim();
    if !supplied.is_empty() {
        return crate::boundary::scrub_field(supplied);
    }
    crate::boundary::scrub_field(summary)
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(CAPTURE_TITLE_CHARS)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Merge the caller's metadata with the fields that make a capture a capture.
fn capture_metadata(
    base: &serde_json::Value,
    capture_id: &str,
    title: &str,
    kind: &str,
    link_key: &str,
    link_value: &str,
) -> serde_json::Value {
    let mut metadata = match base {
        serde_json::Value::Object(map) => serde_json::Value::Object(map.clone()),
        _ => serde_json::json!({}),
    };
    let object = metadata.as_object_mut().expect("just built an object");
    object.insert("capture_id".into(), serde_json::json!(capture_id));
    object.insert("title".into(), serde_json::json!(title));
    object.insert("type".into(), serde_json::json!(kind));
    object.insert(link_key.into(), serde_json::json!(link_value));
    metadata
}

/// Where and by whom a capture was written, for the callers that know
/// (the transcript hook); a plain [`auto_capture`] stamps none of it.
#[derive(Debug, Clone, Default)]
pub struct CaptureStamp {
    pub context: WriteContext,
    /// Overrides the schema default `unknown` when set.
    pub written_by: Option<String>,
    /// Overrides the schema default `manual` when set.
    pub capture_method: Option<String>,
    /// The context is the whole truth about where the capture was made (a
    /// caller's own, or a backfilled transcript's): its project, cwd and git
    /// columns replace this process's, so an unknown stays unknown instead
    /// of taking the value of wherever the store runs.
    pub authoritative: bool,
}

impl CaptureStamp {
    fn apply(&self, row: &mut NewMemory) {
        if self.authoritative {
            (row.project, row.cwd) = (None, None);
            (row.git_remote, row.git_branch, row.git_sha) = (None, None, None);
        }
        self.context.apply(row);
        if let Some(by) = &self.written_by {
            row.written_by.clone_from(by);
        }
        if let Some(method) = &self.capture_method {
            row.capture_method.clone_from(method);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn insert_half(
    store: &Store<'_>,
    id: &str,
    content: &str,
    category: &str,
    tags: &[String],
    metadata: serde_json::Value,
    capture_id: &str,
    now_iso: &str,
    extract: bool,
    stamp: &CaptureStamp,
) -> Result<()> {
    let (mut tags, mut metadata) = (tags.to_vec(), metadata);
    let content = crate::boundary::scrub(content, &mut tags, &mut metadata);
    let content = content.as_str();
    let now = Utc::now();
    let decay_rate = get_decay_rate(category);
    let base_weight = get_type_prior(category) * get_source_prior(CAPTURE_SOURCE);
    let vitality = calculate_vitality(base_weight, 0, decay_rate, now_iso, now);

    let provenance = crate::context::default_provenance().auto();
    let mut row = NewMemory {
        category: category.to_string(),
        tags,
        source: CAPTURE_SOURCE.to_string(),
        metadata: provenance.metadata(metadata),
        capture_id: Some(capture_id.to_string()),
        decay_rate,
        vitality,
        base_weight,
        accessed_at: Some(now_iso.to_string()),
        ..provenance.stamp(NewMemory::new(id, content, now_iso))
    };
    // The hook's explicit session/project/branch win over what the
    // environment supplied.
    stamp.apply(&mut row);
    // A session this store has not heard of (written outside the hook)
    // still appears in `sessions`.
    // The dialog half, in primary mode: the store first, and its failure
    // fails the capture before any row is written (D76, D211).
    if !extract {
        crate::dialog_shadow::append_first(store, &new_dialog(id, capture_id, &row))?;
        // After a strip, the store holds the text and `memories` a stub
        // (D231), so no text grows back there.
        if crate::dialog_strip::stubs_new_rows(store) {
            row.content = String::new();
            crate::dialog_strip::mark_stub(&mut row.metadata, now_iso);
        }
    }
    let session = WriteContext {
        project: row.project.clone(),
        session_id: row.session_id.clone(),
        git_remote: row.git_remote.clone(),
        git_branch: row.git_branch.clone(),
        git_sha: row.git_sha.clone(),
        cwd: row.cwd.clone(),
    };
    crate::episodes::ensure_session(store, &session)?;
    Memories::new(store).insert(&row)?;
    // The dialog half only, by role: the summary half carries the caller's category, which
    // may itself be `dialog`.
    if !extract {
        crate::dialog_shadow::record(store, &new_dialog(id, capture_id, &row));
    }
    // The summary half only: a raw dialog is too long and too noisy for
    // the rules to mean anything.
    if extract {
        crate::boundary::index(store, id, content, &[], true, &[], now_iso)?;
    }
    Ok(())
}

/// The dialog store row for the dialog half `row`, as it is written to
/// `memories`.
fn new_dialog<'a>(
    id: &'a str,
    capture_id: &'a str,
    row: &'a NewMemory,
) -> crate::db::dialogs::NewDialog<'a> {
    crate::db::dialogs::NewDialog {
        id,
        capture_id,
        session_id: row.session_id.as_deref(),
        project: row.project.as_deref(),
        created_at: &row.created_at,
        body: &row.content,
    }
}

/// Store a conversation as a linked dialog/summary pair.
///
/// The **dialog's category is always [`DIALOG_CATEGORY`]**; the caller's
/// `category` names the summary. That asymmetry is load-bearing rather than
/// incidental: `extract_batch` excludes `dialog`, because a raw transcript is
/// not a candidate for triple extraction — its facts come out through
/// `decompose` instead. Storing the transcript under the caller's category
/// would flood the annotation backlog with raw conversations.
///
/// Both halves are linked three ways: the `capture_id` column, a `capture_id`
/// in each one's metadata, and a direct pointer at the other half
/// (`linked_dialog` / `linked_summary`). The dialog's pointer is written in a
/// second pass, because the summary's id does not exist when the dialog is
/// inserted.
pub fn auto_capture(store: &Store<'_>, input: &AutoCaptureInput) -> Result<CaptureResult> {
    auto_capture_stamped(store, input, &CaptureStamp::default())
}

/// [`auto_capture`] with the provenance columns a hook knows: session,
/// project, cwd, branch, who wrote it and how.
pub fn auto_capture_stamped(
    store: &Store<'_>,
    input: &AutoCaptureInput,
    stamp: &CaptureStamp,
) -> Result<CaptureResult> {
    // Both halves carry the caller's metadata, so a bad `occurred_at` is
    // refused before either is written.
    crate::kinds::validate_occurred_at(&input.metadata)?;
    // The caller's explicit project wins over the hook's and the detected.
    let mut stamp = stamp.clone();
    if let Some(project) = crate::context::explicit_project(input.project.as_deref())? {
        stamp.context.project = Some(project);
    }
    let stamp = &stamp;
    let now_iso = Utc::now().to_rfc3339();
    let capture_id = format!("cap_{}", uuid::Uuid::new_v4().simple());
    let dialog_id = format!("mem_{}", uuid::Uuid::new_v4().simple());
    let summary_id = format!("mem_{}", uuid::Uuid::new_v4().simple());
    let title = derive_title(&input.title, &input.summary);
    let dialog_meta = capture_metadata(
        &input.metadata,
        &capture_id,
        &title,
        "dialog",
        "linked_summary",
        &summary_id,
    );
    let summary_meta = capture_metadata(
        &input.metadata,
        &capture_id,
        &title,
        "summary",
        "linked_dialog",
        &dialog_id,
    );

    insert_half(
        store,
        &dialog_id,
        &input.conversation,
        DIALOG_CATEGORY,
        &input.tags,
        dialog_meta,
        &capture_id,
        &now_iso,
        false,
        stamp,
    )?;
    insert_half(
        store,
        &summary_id,
        &input.summary,
        &input.category,
        &input.tags,
        summary_meta,
        &capture_id,
        &now_iso,
        true,
        stamp,
    )?;

    Ok(CaptureResult {
        capture_id,
        dialog_id,
        summary_id,
        title,
        tags: input.tags.clone(),
        category: input.category.clone(),
    })
}

/// Retrieve both halves of a capture.
///
/// Looks up the indexed `capture_id` column rather than scanning metadata.
/// Returns `None` when nothing carries the id.
///
/// The halves are told apart by their metadata `type`. Anything sharing the id
/// but matching neither is returned in `other` rather than dropped — a capture
/// that has lost a half, or gained a third row through sync, should be visible
/// rather than silently half-reported.
pub fn get_capture(store: &Store<'_>, capture_id: &str) -> Result<Option<Capture>> {
    let mut rows = Curation::new(store).capture_rows(capture_id)?;
    if rows.is_empty() {
        return Ok(None);
    }
    // Primary mode: the dialog rows' text is the dialog store's (D211).
    for row in &mut rows {
        crate::dialog_read::body_from_store(store, row)?;
    }

    let kind_of = |memory: &Memory| -> Option<String> {
        memory
            .metadata
            .get("type")
            .and_then(|v| v.as_str())
            .map(str::to_string)
    };

    let mut dialog = None;
    let mut summary = None;
    let mut other = Vec::new();
    for memory in rows {
        match kind_of(&memory).as_deref() {
            Some("dialog") if dialog.is_none() => dialog = Some(memory),
            Some("summary") if summary.is_none() => summary = Some(memory),
            _ => other.push(memory),
        }
    }

    let title = summary
        .as_ref()
        .or(dialog.as_ref())
        .and_then(|m| m.metadata.get("title"))
        .and_then(|v| v.as_str())
        .unwrap_or("Untitled")
        .to_string();

    Ok(Some(Capture {
        capture_id: capture_id.to_string(),
        title,
        dialog,
        summary,
        other,
    }))
}

/// Break a capture into individually searchable atomic facts.
///
/// Each fact becomes its own memory, linked to the capture through
/// `source_capture_id`. Facts are *not* captures themselves, so their own
/// `capture_id` stays NULL — that is what keeps a decomposed fact out of
/// [`undecomposed_batch`] and stops decomposition generating its own backlog.
///
/// Three things happen per fact beyond the insert, in this order, and the order
/// matters:
///
/// 1. **Entity mentions are applied**, which upserts any entities the fact
///    names.
/// 2. **A relation edge is recorded** when the triple's subject and object both
///    resolve to *known* entities — usually the ones step 1 just created. Doing
///    this before step 1 would find nothing.
/// 3. **Contradicted facts are superseded.**
///
/// Returns `None` when no memory carries `capture_id`.
pub fn decompose(store: &Store<'_>, input: &DecomposeInput) -> Result<Option<DecomposeResult>> {
    let rows = Curation::new(store).capture_rows(&input.capture_id)?;
    let Some(parent) = rows.iter().min_by(|a, b| a.id.cmp(&b.id)) else {
        return Ok(None);
    };
    let parent_tags = parent.tags.clone();
    // Before any fact is written, so a refused batch leaves nothing behind.
    for fact in &input.facts {
        crate::project::refuse_reserved_predicate(fact.predicate.as_deref())?;
    }
    crate::resolve::validate_facts(&input.facts)?;
    let revision = input
        .capture_revision
        .as_deref()
        .map(observed_revision)
        .transpose()?;
    // ADR-0029: a fact is stamped with the session it was drawn from, not
    // with wherever the decomposing routine runs. Who wrote it stays the
    // decomposer.
    let provenance = crate::context::Provenance {
        context: session_context(parent),
        ..crate::context::default_provenance()
    };
    // Facts drawn from a capture-token session are held like the session's
    // own non-dialog rows (D202): whoever decomposes them, they rest on an
    // untrusted transcript.
    let untrusted_source = rows.iter().any(|row| {
        row.client
            .as_deref()
            .is_some_and(crate::trust::is_capture_client)
    });

    let now = Utc::now();
    let now_iso = now.to_rfc3339();
    let mut fact_ids = Vec::new();
    let mut entities_linked = 0;
    let mut relations_linked = 0;
    let mut superseded_ids = Vec::new();

    for fact in &input.facts {
        let fact_id = format!("mem_{}", uuid::Uuid::new_v4().simple());
        let memory_type = fact
            .memory_type
            .as_deref()
            .filter(|t| !t.is_empty())
            .unwrap_or(UNCLASSIFIED);

        // Tags: the parent's, then the fact's own, de-duplicated and
        // order-preserving — the same merge idiom `upsert_entity` uses for
        // aliases.
        let mut merged_tags = parent_tags.clone();
        for tag in &fact.extra_tags {
            if !merged_tags.contains(tag) {
                merged_tags.push(tag.clone());
            }
        }

        // `memory_type` owns `decay_rate` — the single-writer arrangement
        // established when reclassify landed — and seeds `base_weight`, so a
        // decision outranks an unclassified aside before any feedback or access
        // signal exists. At zero elapsed days vitality equals base_weight
        // exactly, so both columns carry the same seeded value.
        let decay_rate = get_decay_rate(memory_type);
        let base_weight = get_type_prior(memory_type);

        // #260: a no-op unless REMIND_ME_CODE_ROOTS is configured. Merged
        // into the metadata object already built for `source_capture_id`
        // rather than a separate write, so one INSERT still carries both.
        let mut metadata = fact
            .metadata
            .clone()
            .filter(serde_json::Value::is_object)
            .unwrap_or_else(|| serde_json::json!({}));
        metadata["source_capture_id"] = serde_json::json!(input.capture_id);
        // Reserved: only a validated top-level `capture_revision` may set it,
        // or a caller's nested value would hide later recaptures.
        match &revision {
            Some(revision) => metadata["capture_revision"] = serde_json::json!(revision),
            None => {
                if let Some(m) = metadata.as_object_mut() {
                    m.remove("capture_revision");
                }
            }
        }
        let code_refs = crate::code_refs::detect_code_refs(&fact.content);
        crate::code_refs::merge_code_refs(&mut metadata, &code_refs);

        let fact_content = crate::boundary::scrub(&fact.content, &mut merged_tags, &mut metadata);
        if let Some(scheduled) = crate::review::schedule_if_decision(Some(memory_type), &metadata) {
            metadata = scheduled;
        }
        if untrusted_source {
            metadata = crate::quarantine::hold_derived(metadata, &now_iso, &provenance.written_by);
        }
        // A held fact never retires a live one.
        let held = crate::quarantine::is_quarantined(&metadata);

        Memories::new(store).insert(&NewMemory {
            category: FACT_CATEGORY.to_string(),
            tags: merged_tags,
            source: DECOMPOSITION_SOURCE.to_string(),
            metadata: provenance.metadata(metadata),
            source_capture_id: Some(input.capture_id.clone()),
            memory_type: memory_type.to_string(),
            decay_rate,
            vitality: base_weight,
            base_weight,
            accessed_at: Some(now_iso.clone()),
            subject: fact.subject.clone(),
            predicate: fact.predicate.clone(),
            object: fact.object.clone(),
            ..provenance.stamp(NewMemory::new(
                fact_id.clone(),
                fact_content.clone(),
                &now_iso,
            ))
        })?;

        entities_linked += crate::boundary::index(
            store,
            &fact_id,
            &fact_content,
            &fact.entities,
            true,
            &[],
            &now_iso,
        )?;
        if maybe_link_entity_relation(
            store,
            fact.subject.as_deref(),
            fact.predicate.as_deref(),
            fact.object.as_deref(),
        )? {
            relations_linked += 1;
        }
        if !held {
            superseded_ids.extend(supersede_contradicting_facts(
                store,
                &fact_id,
                fact.subject.as_deref(),
                fact.predicate.as_deref(),
                fact.object.as_deref(),
            )?);
        }

        fact_ids.push(fact_id);
    }

    // After every fact is written, so the check sees the whole batch. Never
    // fails the decomposition: the facts have already committed.
    let mut duplicate_candidates = std::collections::BTreeMap::new();
    let mut duplicate_check_error = None;
    for fact_id in &fact_ids {
        let check = crate::duplicates::check_on_save(store, fact_id);
        if !check.duplicate_candidates.is_empty() {
            duplicate_candidates.insert(fact_id.clone(), check.duplicate_candidates);
        }
        duplicate_check_error = duplicate_check_error.or(check.duplicate_check_error);
    }

    Ok(Some(DecomposeResult {
        created: fact_ids.len(),
        fact_ids,
        capture_id: input.capture_id.clone(),
        parent_tags_inherited: parent_tags,
        entities_linked,
        relations_linked,
        superseded_ids,
        duplicate_candidates,
        duplicate_check_error,
    }))
}

/// `raw` as a UTC RFC 3339 instant, comparable with stored timestamps, and
/// no later than now: a revision from the future would hide every later
/// recapture.
fn observed_revision(raw: &str) -> Result<String> {
    let at = chrono::DateTime::parse_from_rfc3339(raw.trim())
        .map_err(|_| {
            crate::db::StoreError::Invalid(format!(
                "capture_revision '{raw}' is not an RFC 3339 time"
            ))
        })?
        .with_timezone(&Utc);
    Ok(at.min(Utc::now()).to_rfc3339())
}

/// The session columns of a capture, which its facts inherit.
fn session_context(capture: &Memory) -> WriteContext {
    WriteContext {
        project: capture.project.clone(),
        session_id: capture.session_id.clone(),
        git_remote: capture.git_remote.clone(),
        git_branch: capture.git_branch.clone(),
        git_sha: capture.git_sha.clone(),
        cwd: capture.cwd.clone(),
    }
}

/// Captures that have not been decomposed yet, newest first.
///
/// A row qualifies when it **is** a capture (`capture_id` set), is **not itself
/// a fact** (`source_capture_id` unset), and nothing already names its
/// `capture_id` as a source. That last clause is the "already done" test —
/// there is no decomposed flag, so a capture leaves the backlog once any fact
/// points back at it.
pub fn undecomposed_batch(
    store: &Store<'_>,
    input: &DecomposeBatchInput,
) -> Result<DecomposeBatchResult> {
    let batch_size = input
        .batch_size
        .clamp(DECOMPOSE_BATCH_MIN, DECOMPOSE_BATCH_MAX);
    let curation = Curation::new(store);
    let settled_before = (input.idle_minutes > 0).then(|| {
        (Utc::now() - chrono::Duration::minutes(i64::from(input.idle_minutes))).to_rfc3339()
    });
    let settled_before = settled_before.as_deref();
    let total = curation.count_undecomposed(settled_before)?;
    let mut memories = Vec::new();
    for row in curation.undecomposed(batch_size, settled_before)? {
        let content = match row.category == DIALOG_CATEGORY {
            true => crate::dialog_read::text_by_id(store, &row.id)?.unwrap_or(row.content),
            false => row.content,
        };
        memories.push(UndecomposedCapture {
            id: row.id,
            capture_id: row.capture_id,
            content_snippet: content.chars().take(500).collect(),
            category: row.category,
            tags: row.tags,
            capture_revision: row.revision,
        });
    }

    Ok(DecomposeBatchResult {
        memories,
        total_undecomposed: total.max(0) as usize,
    })
}
