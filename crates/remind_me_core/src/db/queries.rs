use super::{Result, Store, StoreError};
use crate::db::memories::{
    is_raw_category, EntityMembers, EntityScope, KeywordFilter, ListFilter, Memories, MemoryEdit,
    Narrowing, NewMemory, PageFilter,
};
use crate::expansion::{self, MemorySearchResponse};
use crate::kinds::StructuredFields;
use crate::link_args::Plan;
use crate::models::{
    AnnotateInput, AnnotateResult, AnnotationApplied, AnnotationError, BulkDeleteResult,
    BulkTagInput, BulkTagResult, ExtractBatchInput, ExtractBatchResult, Memory, MemoryAddInput,
    MemoryListInput, MemoryListResult, MemorySearchInput, MemorySearchResult, MemoryUpdateInput,
    ReclassifyBatchInput, ReclassifyBatchResult, ReclassifyInput, ReclassifyResult,
    SearchPageInput, SearchPageResult, TagMode, UpdateOutcome, EXTRACT_BATCH_MAX,
    EXTRACT_BATCH_MIN, LIST_LIMIT_MAX, LIST_LIMIT_MIN, RECLASSIFY_BATCH_MAX, RECLASSIFY_BATCH_MIN,
    UNCLASSIFIED,
};
use crate::retrieval::{
    choose_rrf_weights, rank_rrf, rrf_k_from_env, trim_by_token_budget, RrfConfig, RrfFusion,
    RrfSignals,
};
use crate::vitality::{
    apply_feedback_adjustment, calculate_vitality, get_decay_rate, get_source_prior, get_type_prior,
};
use chrono::Utc;

pub fn add_memory(store: &Store<'_>, input: MemoryAddInput) -> Result<Memory> {
    add_memory_with(store, input, &StructuredFields::default())
}

/// [`add_memory`] with the structured fields (`memory_type`, `confidence`,
/// the validity window, `outcome`) a writer may set. Validated first: a
/// malformed kind is refused with an error naming the field, nothing stored.
pub fn add_memory_with(
    store: &Store<'_>,
    input: MemoryAddInput,
    fields: &StructuredFields,
) -> Result<Memory> {
    add_memory_reviewing(store, input, fields, Review::Schedule)
}

/// Whether a new decision gets a review date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Review {
    /// The configured interval from now (ADR-0031 §1).
    Schedule,
    /// None: a decision made before it was written down, such as one
    /// imported from a repo log (pack D74).
    Unscheduled,
}

/// [`add_memory_with`], scheduling a decision's review only as `review`
/// says.
pub(crate) fn add_memory_reviewing(
    store: &Store<'_>,
    input: MemoryAddInput,
    fields: &StructuredFields,
    review: Review,
) -> Result<Memory> {
    add_memory_planned(store, input, fields, review, &Plan::default())
}

/// [`add_memory_with`] and the links of `plan`, in one transaction: the
/// memory, its index, every retirement and every link with its mirror land
/// together or none does (card #1910). A link `plan` cannot write refuses the
/// whole add.
pub fn add_memory_linked(
    store: &Store<'_>,
    input: MemoryAddInput,
    fields: &StructuredFields,
    plan: &Plan,
) -> Result<Memory> {
    add_memory_planned(store, input, fields, Review::Schedule, plan)
}

fn add_memory_planned(
    store: &Store<'_>,
    input: MemoryAddInput,
    fields: &StructuredFields,
    review: Review,
    plan: &Plan,
) -> Result<Memory> {
    let supersedes = input.supersedes.clone();
    check_dead_end_source(store, fields.memory_type.as_deref(), &input.metadata)?;
    crate::mute::check_write(
        store,
        &input.category,
        fields.memory_type.as_deref(),
        &input.metadata,
    )?;
    let mut input = input;
    let kind = fields.memory_type.as_deref().unwrap_or_default();
    crate::decision_ref::normalise(kind, &mut input.metadata);
    let mut add = PreparedAdd::new(input, fields, review)?;
    let numbering =
        crate::decision_ref::request(kind, add.row.project.as_deref(), &add.row.metadata)?;
    crate::decision_ref::check_answers(store, kind, &add.row.metadata)?;
    // With `supersedes` or a decision number, one transaction: the number
    // is read and taken, the insert, its index and every retirement land
    // together or not at all, and each target is checked inside it, so no
    // other writer can change it between check and write (D193). Without,
    // the add stays the plain write it always was.
    if supersedes.is_empty() && !numbering.needs_store() && plan.is_empty() {
        add.write(store, &[])?;
    } else {
        store.transaction(|tx| {
            crate::decision_ref::settle_in(tx, &numbering, &mut add.row)?;
            add.write(tx, &supersedes)?;
            let written = get_memory_by_id(tx, add.id())?.ok_or(StoreError::NotFound)?;
            plan.add(tx, &written)
        })?;
    }
    add.finish(store)
}

/// A dead end's `metadata.from` names a live memory (card #1484, D123):
/// the decision or action item it came from. Other kinds are not checked.
fn check_dead_end_source(
    store: &Store<'_>,
    kind: Option<&str>,
    metadata: &serde_json::Value,
) -> Result<()> {
    if kind != Some(crate::kinds::MemoryKind::DeadEnd.as_str()) {
        return Ok(());
    }
    let Some(from) = metadata.get("from").and_then(serde_json::Value::as_str) else {
        return Ok(());
    };
    if Memories::new(store).get_live(from.trim())?.is_some() {
        return Ok(());
    }
    Err(StoreError::Invalid(format!(
        "dead_end metadata.from {from:?} is not a live memory id"
    )))
}

/// An add, validated and scrubbed, split into its write and what follows
/// it, so a caller can make the write one step of a larger transaction and
/// run the rest once that commits.
pub(crate) struct PreparedAdd {
    id: String,
    content: String,
    row: NewMemory,
    input: MemoryAddInput,
    attachments: Vec<crate::attachments::ResolvedAttachment>,
    now_iso: String,
}

impl PreparedAdd {
    /// Validate and scrub `input`; nothing is written. Its `supersedes` is
    /// ignored: [`PreparedAdd::write`] takes the targets.
    pub(crate) fn new(
        mut input: MemoryAddInput,
        fields: &StructuredFields,
        review: Review,
    ) -> Result<Self> {
        // The evidence count is the system's (#354): a client cannot seed one.
        input.metadata =
            crate::consolidation::keep_evidence(std::mem::take(&mut input.metadata), None);
        fields.validate(&input.metadata, None)?;
        crate::decision_ref::guard(None, &input.metadata)?;
        crate::kinds::validate_occurred_at(&input.metadata)?;
        crate::project::refuse_reserved_predicate(input.predicate.as_deref())?;
        crate::topic::refuse_topic_entities(&input.entities)?;
        let project = crate::context::explicit_project(input.project.as_deref())?;
        let scheduled = match review {
            Review::Schedule => {
                crate::review::schedule_if_decision(fields.memory_type.as_deref(), &input.metadata)
            }
            Review::Unscheduled => None,
        };
        if let Some(scheduled) = scheduled {
            input.metadata = scheduled;
        }
        let now = Utc::now();
        let now_iso = now.to_rfc3339();
        let id = format!("mem_{}", uuid::Uuid::new_v4().simple());

        // #260: a no-op unless REMIND_ME_CODE_ROOTS is configured.
        let code_refs = crate::code_refs::detect_code_refs(&input.content);
        crate::code_refs::merge_code_refs(&mut input.metadata, &code_refs);

        // Write boundary: scrub secrets first (so nothing downstream sees them),
        // and resolve attachments before the insert so a bad path fails the add.
        let content = crate::boundary::scrub(&input.content, &mut input.tags, &mut input.metadata);
        let attachments = crate::attachments::resolve(&input.attachments)?;
        crate::attachments::merge_metadata(&mut input.metadata, &attachments);

        // A stated kind drives decay and weight; otherwise the category does, as
        // it always has.
        let kind = fields.memory_type.as_deref().unwrap_or(&input.category);
        let decay_rate = get_decay_rate(kind);
        let type_prior = get_type_prior(kind);
        let source_prior = get_source_prior(&input.source);
        let base_weight = type_prior * source_prior;
        let initial_vitality = calculate_vitality(base_weight, 0, decay_rate, &now_iso, now);

        let mut provenance = crate::context::default_provenance();
        if project.is_some() {
            provenance.context.project = project;
        }
        let row = NewMemory {
            category: input.category.clone(),
            tags: input.tags.clone(),
            source: input.source.clone(),
            metadata: provenance.metadata(input.metadata.clone()),
            subject: input.subject.clone(),
            predicate: input.predicate.clone(),
            object: input.object.clone(),
            decay_rate,
            vitality: initial_vitality,
            base_weight,
            accessed_at: Some(now_iso.clone()),
            sensitive: input.sensitive,
            memory_type: fields
                .memory_type
                .clone()
                .unwrap_or_else(|| UNCLASSIFIED.to_string()),
            confidence: fields
                .confidence
                .unwrap_or_else(crate::models::default_confidence),
            valid_from: fields.valid_from.clone(),
            valid_until: fields.valid_until.clone(),
            verified_at: fields.verified_at.clone(),
            outcome: fields.outcome.clone(),
            ..provenance.stamp(NewMemory::new(id.clone(), content.clone(), &now_iso))
        };
        if row.category == crate::refine::RUN_CATEGORY {
            crate::refine::validate_run(&row.metadata)?;
        }
        if row.memory_type == crate::kinds::MemoryKind::Question.as_str() && row.project.is_none() {
            return Err(StoreError::Invalid(
                "a question needs a project".to_string(),
            ));
        }
        if row.category == crate::models::PERSONA_CATEGORY {
            crate::kinds::validate_new_persona(&row.metadata, &row.written_by)?;
        }
        Ok(Self {
            id,
            content,
            row,
            input,
            attachments,
            now_iso,
        })
    }

    /// The new memory's id.
    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    /// The same add under `id` instead of a fresh one: for a writer whose
    /// ids are derived, so a rerun finds what it wrote (#1311 distill).
    pub(crate) fn with_id(mut self, id: String) -> Self {
        self.row.id = id.clone();
        self.id = id;
        self
    }

    /// Insert the memory and its index, and retire `supersedes`, each
    /// checked to be a live memory. Joins the caller's transaction.
    pub(crate) fn write(&self, tx: &Store<'_>, supersedes: &[String]) -> Result<()> {
        Memories::new(tx).insert(&self.row)?;
        // `MemoryAddInput::entities` was previously parsed and then dropped, so a
        // caller supplying entity mentions got a silent no-op. Same path as
        // `annotate_memories` so both behave identically.
        crate::boundary::index(
            tx,
            &self.id,
            &self.content,
            &self.input.entities,
            self.input.extract,
            &self.attachments,
            &self.now_iso,
        )?;
        // Stamped, so the change reaches the sync outbox.
        for old in supersedes {
            retire(tx, old, &self.id, &self.now_iso)?;
        }
        Ok(())
    }

    /// What follows a committed write: embedding, topic, session, event.
    /// Run outside any transaction.
    pub(crate) fn finish(&self, store: &Store<'_>) -> Result<Memory> {
        // Best-effort: no embedder configured, or one that fails mid-request,
        // leaves this memory keyword-searchable only — never a reason to fail
        // the write that already succeeded. `remind_me_reindex` is the backstop
        // for anything that lands here without an embedder available.
        if let Some(embedder) = crate::embedder::available_embedder() {
            let _ = crate::vectors::embed_and_store(store, &*embedder, &self.id, &self.content);
        }
        // Best-effort like the embedding above: a write never fails for want of
        // a topic. Reads the saved centroids only; a store without topics pays a
        // file-existence check.
        crate::topic_assign::assign_on_write(store, &self.id);

        let memory = get_memory_by_id(store, &self.id)?.ok_or(StoreError::NotFound)?;
        crate::episodes::ensure_session_for(store, &memory)?;

        // Local mutation, so automation hears about it.
        crate::events::emit(crate::events::Event::Created, &memory.id, &memory.category);

        Ok(memory)
    }
}

/// Mark live memory `old` superseded by `new`, refusing one that is missing,
/// deleted, already superseded or a project claim (claims are append-only).
pub(crate) fn retire(store: &Store<'_>, old: &str, new: &str, now_iso: &str) -> Result<()> {
    let target = get_memory_by_id(store, old)?.filter(|m| m.superseded_by.is_none());
    let Some(target) = target else {
        return Err(StoreError::Invalid(format!(
            "supersedes: {old:?} is not a live memory (missing, deleted or already superseded)"
        )));
    };
    crate::dialog::refuse_protected_edit(&target)?;
    // Before the flag, while `old` is still live: it leaves its partners.
    crate::contested::release(store, old)?;
    Memories::new(store).set_superseded_by(old, new, Some(now_iso))
}

/// `memory`'s version with its outgoing links: what `if_version` is checked
/// against, so a replaced link set is a changed record
/// ([`crate::version::of_linked`]).
///
/// # Errors
///
/// The store's error if the links cannot be read.
pub fn version_of(store: &Store<'_>, memory: &Memory) -> Result<String> {
    let links = crate::db::links::Links::new(store)
        .from(&memory.id, None)?
        .into_iter()
        .map(|l| (l.rel, l.to_id))
        .collect::<Vec<_>>();
    Ok(crate::version::of_linked(memory, &links))
}

pub fn get_memory_by_id(store: &Store<'_>, id: &str) -> Result<Option<Memory>> {
    Memories::new(store).get_live(id)
}

/// [`get_memory_by_id`] for a caller that shows the memory: a dialog's text
/// comes from the dialog store in primary mode
/// ([`crate::dialog_read::body_from_store`]). Write paths keep
/// [`get_memory_by_id`].
///
/// # Errors
///
/// The store's error, or the dialog store's when it cannot give the text.
pub fn read_memory_by_id(store: &Store<'_>, id: &str) -> Result<Option<Memory>> {
    let Some(mut memory) = get_memory_by_id(store, id)? else {
        return Ok(None);
    };
    crate::dialog_read::body_from_store(store, &mut memory)?;
    Ok(Some(memory))
}

/// List memories newest-first, filtered by category, source and/or tags.
///
/// A `limit` below [`LIST_LIMIT_MIN`] is refused as [`StoreError::Invalid`]:
/// it used to clamp to 1, so a caller asking for nothing silently got one row
/// (#223). A `limit` above [`LIST_LIMIT_MAX`] is clamped, and the applied
/// value is echoed back in the result so callers can tell.
pub fn list_memories(store: &Store<'_>, input: &MemoryListInput) -> Result<MemoryListResult> {
    if input.limit < LIST_LIMIT_MIN {
        return Err(StoreError::Invalid(format!(
            "limit must be between {LIST_LIMIT_MIN} and {LIST_LIMIT_MAX}, got {}",
            input.limit
        )));
    }
    let limit = input.limit.min(LIST_LIMIT_MAX);
    // Filters apply before `COUNT`, `LIMIT` and `OFFSET`, so all three agree:
    // the reference hit exactly that pagination bug as `DATA-02`.
    let filter = ListFilter {
        include_sensitive: input.include_sensitive,
        include_quarantined: false,
        category: input.category.clone().filter(|c| !c.is_empty()),
        source: input.source.clone().filter(|s| !s.is_empty()),
        tags: input.tags.clone().unwrap_or_default(),
        scope: input.scope.resolve(store)?,
        memory_type: input.memory_type.clone().filter(|t| !t.is_empty()),
    };
    let (total, mut memories) = Memories::new(store).list_page(&filter, limit, input.offset)?;
    crate::dialog_read::bodies_from_store(store, &mut memories)?;

    Ok(MemoryListResult {
        count: memories.len(),
        memories,
        total,
        limit,
        offset: input.offset,
    })
}

/// [`list_memories`] inside a `since`/`until` window (#1690, the API #764
/// approved): the same filters and page, newest first by instant.
///
/// An unbounded window is [`list_memories`] itself. A bounded one goes
/// through the search's dated listing with no query, so the dialog store
/// bounds the window and every visibility rule a search applies holds here
/// too; raw dialog rows are included, as the plain list includes them.
/// Search orders by validity and trust, not time, so the whole window is
/// taken and sorted here before paging; the search already holds it all.
///
/// # Errors
///
/// [`StoreError::Invalid`] for a limit below [`LIST_LIMIT_MIN`], or when
/// the dated listing cannot read the dialog store (missing, or past the
/// search deadline); any other store error as it comes.
pub fn list_memories_in(
    store: &Store<'_>,
    input: &MemoryListInput,
    window: crate::time_window::TimeWindow,
) -> Result<MemoryListResult> {
    if window.is_unbounded() {
        return list_memories(store, input);
    }
    if input.limit < LIST_LIMIT_MIN {
        return Err(StoreError::Invalid(format!(
            "limit must be between {LIST_LIMIT_MIN} and {LIST_LIMIT_MAX}, got {}",
            input.limit
        )));
    }
    let limit = input.limit.min(LIST_LIMIT_MAX);
    let search = MemorySearchInput {
        query: String::new(),
        category: input.category.clone().filter(|c| !c.is_empty()),
        tags: input.tags.clone().filter(|t| !t.is_empty()),
        limit: usize::MAX,
        token_budget: 0,
        include_sensitive: input.include_sensitive,
        include_raw: true,
        scope: input.scope.clone(),
        filters: crate::models::SearchFilters {
            memory_type: input.memory_type.clone().filter(|t| !t.is_empty()),
            ..Default::default()
        },
        window,
        ..Default::default()
    };
    let hits =
        search_memories_deadlined(store, &search, None, crate::retrieval::Deadline::from_env())?
            .results;
    let source = input.source.as_deref().filter(|s| !s.is_empty());
    let mut rows: Vec<Memory> = hits
        .into_iter()
        .map(|r| r.memory)
        .filter(|m| source.is_none_or(|s| m.source == s))
        .collect();
    rows.sort_by(newest_first);
    let total = rows.len();
    let memories: Vec<Memory> = rows.into_iter().skip(input.offset).take(limit).collect();
    Ok(MemoryListResult {
        count: memories.len(),
        memories,
        total,
        limit,
        offset: input.offset,
    })
}

/// Newest `created_at` first, compared as instants so mixed offsets order
/// correctly; ties (or unparsable stamps, last) fall back to id, descending.
pub(crate) fn newest_first(a: &Memory, b: &Memory) -> std::cmp::Ordering {
    let at = |m: &Memory| crate::time_window::parse_rfc3339(&m.created_at);
    at(b).cmp(&at(a)).then_with(|| b.id.cmp(&a.id))
}

/// Apply a partial update to a memory.
///
/// Deliberately does **not** touch `decay_rate`. An earlier version recomputed
/// it whenever `category` changed, which introduced a second writer: decay is
/// derived from `memory_type`, and [`reclassify_memories`] owns it. With both
/// writing, reclassifying a memory to `decision` and then editing its category
/// to `action_item` would silently contradict the classification. The reference
/// never touches `decay_rate` on update for exactly this reason.
///
/// `vitality`, `base_weight` and `access_count` are left alone too: they encode
/// accrued retrieval history, and resetting them on an edit would discard it.
pub fn update_memory(store: &Store<'_>, input: &MemoryUpdateInput) -> Result<UpdateOutcome> {
    update_memory_with(store, input, &StructuredFields::default())
}

/// Persona rules on an edit (#1555, pack D102): a persona row's metadata
/// is checked; a row moved into `persona` must meet what a new hand-written
/// line must, judged by who wrote it.
fn check_persona_edit(
    stored: &Memory,
    new_category: Option<&str>,
    metadata: &serde_json::Value,
) -> Result<()> {
    let persona = crate::models::PERSONA_CATEGORY;
    let target = new_category
        .filter(|c| !c.is_empty())
        .unwrap_or(&stored.category);
    if target != persona {
        return Ok(());
    }
    if stored.category == persona {
        crate::kinds::validate_persona(metadata)?;
    } else {
        crate::kinds::validate_new_persona(metadata, &stored.written_by)?;
    }
    Ok(())
}

/// [`update_memory`] with the structured fields a writer may set. Validated
/// against the metadata the memory will hold after this edit and the kind it
/// will have, so `outcome` on a `fact`, or a `decision` with no rationale, is
/// refused before anything is written.
///
/// A new `memory_type` also rewrites `decay_rate`, as `reclassify` does:
/// the type owns the rate.
pub fn update_memory_with(
    store: &Store<'_>,
    input: &MemoryUpdateInput,
    fields: &StructuredFields,
) -> Result<UpdateOutcome> {
    update_memory_pausing(store, input, fields, &|| {})
}

/// [`update_memory_with`], calling `after_read` between reading the memory
/// and writing it: where a concurrent writer would otherwise slip in. For
/// tests that put one there.
#[doc(hidden)]
pub fn update_memory_pausing(
    store: &Store<'_>,
    input: &MemoryUpdateInput,
    fields: &StructuredFields,
    after_read: &dyn Fn(),
) -> Result<UpdateOutcome> {
    update_memory_planned(store, input, fields, after_read, &Plan::default())
}

/// [`update_memory_with`] and the links of `plan`, in one transaction: the
/// version check, the edit, and every link replaced with its mirror land
/// together or none does (card #1910). `plan` alone is a valid update. The
/// memory returned is the one committed, links and mirrors included.
pub fn update_memory_linked(
    store: &Store<'_>,
    input: &MemoryUpdateInput,
    fields: &StructuredFields,
    plan: &Plan,
) -> Result<UpdateOutcome> {
    update_memory_planned(store, input, fields, &|| {}, plan)
}

fn update_memory_planned(
    store: &Store<'_>,
    input: &MemoryUpdateInput,
    fields: &StructuredFields,
    after_read: &dyn Fn(),
    plan: &Plan,
) -> Result<UpdateOutcome> {
    let expect = crate::version::Expect::parse(input.if_version.as_deref(), false)?;
    // Read, check and write in one transaction (pack D122), so a writer
    // holding the same version cannot land between the check and the edit.
    let written = store.atomically(|store| -> Result<UpdateOutcome> {
        let Some(stored) = get_memory_by_id(store, &input.memory_id)? else {
            return Ok(UpdateOutcome::NotFound);
        };
        after_read();
        crate::version::check(expect.as_ref(), Some(&version_of(store, &stored)?))?;
        let outcome = write_update(store, input, fields, &stored)?;
        if plan.is_empty()
            || !matches!(outcome, UpdateOutcome::Updated(_) | UpdateOutcome::NoFields)
        {
            return Ok(outcome);
        }
        let current = get_memory_by_id(store, &input.memory_id)?.ok_or(StoreError::NotFound)?;
        plan.replace(store, &current)?;
        Ok(UpdateOutcome::Updated(Box::new(stored)))
    })?;
    if !matches!(written, UpdateOutcome::Updated(_)) {
        return Ok(written);
    }

    // Only a content change invalidates the stored embeddings — category,
    // tags and metadata don't change what the text means. Best-effort, same
    // as `add_memory`: an embedding failure here does not undo the update
    // that already committed.
    if let Some(content) = &input.content {
        if let Some(embedder) = crate::embedder::available_embedder() {
            let _ = crate::vectors::embed_and_store(store, &*embedder, &input.memory_id, content);
        }
    }

    let memory = get_memory_by_id(store, &input.memory_id)?.ok_or(StoreError::NotFound)?;
    crate::events::emit(crate::events::Event::Updated, &memory.id, &memory.category);

    Ok(UpdateOutcome::Updated(Box::new(memory)))
}

/// The checks and the edit of one update, against the row read under the
/// same transaction. Returns `Updated` with the pre-edit row as a marker;
/// the caller re-reads the written one.
fn write_update(
    store: &Store<'_>,
    input: &MemoryUpdateInput,
    fields: &StructuredFields,
    stored: &crate::models::Memory,
) -> Result<UpdateOutcome> {
    crate::dialog::refuse_protected_edit(stored)?;
    let project = crate::context::explicit_project(input.project.as_deref())?;
    // One timestamp for the quarantine record and the edit, so the store's
    // own quarantine pass (`Memories::apply_edit`) reproduces this one.
    let now = Utc::now().to_rfc3339();
    // Replacing metadata keeps the system-owned evidence count (#354), so an
    // edit can neither clobber it nor reset it under an already boosted
    // `base_weight`.
    let mut client_metadata = input
        .metadata
        .clone()
        .map(|m| crate::consolidation::keep_evidence(m, Some(&stored.metadata)))
        .map(|m| {
            let editor = crate::quarantine::Editor::current();
            crate::quarantine::on_edit(m, &stored.metadata, &editor, &now)
        })
        .transpose()
        .map_err(StoreError::Invalid)?;
    // An issued global ref and its row's kind survive every update (D207);
    // no update gives a row one (D208 (2)); a numbered row is rechecked
    // as a numbered add is (D209).
    let dismiss = client_metadata
        .as_mut()
        .is_some_and(|m| crate::contested::keep_on_update(m, &stored.metadata));
    crate::decision_ref::keep_on_update(
        stored,
        fields.memory_type.as_deref(),
        client_metadata.as_mut(),
    )?;
    let question = crate::kinds::MemoryKind::Question.as_str();
    if fields
        .memory_type
        .as_deref()
        .or(stored.memory_type.as_deref())
        == Some(question)
    {
        if let Some(supplied) = client_metadata.as_mut() {
            crate::decision_ref::normalise(question, supplied);
        }
    }
    let metadata = client_metadata.as_ref().unwrap_or(&stored.metadata);
    crate::decision_ref::guard(Some(&stored.metadata), metadata)?;
    fields.validate(metadata, stored.memory_type.as_deref())?;
    let project = crate::decision_ref::recheck_on_update(store, stored, metadata, project)?;
    if client_metadata.is_some() || fields.memory_type.is_some() {
        let kind = fields
            .memory_type
            .as_deref()
            .or(stored.memory_type.as_deref());
        check_dead_end_source(store, kind, metadata)?;
    }
    // Filing a memory as a mute, or editing one, keeps it a valid mute
    // (card #1485).
    let category = input.category.as_deref().unwrap_or(&stored.category);
    crate::mute::check_write(
        store,
        category,
        fields
            .memory_type
            .as_deref()
            .or(stored.memory_type.as_deref()),
        metadata,
    )?;
    // Only metadata this edit supplies: a stored value is never revalidated,
    // so an edit that leaves metadata alone cannot fail on it (pack D86).
    if let Some(supplied) = &client_metadata {
        crate::kinds::validate_occurred_at(supplied)?;
    }
    // A row becoming a decision brings its stored `answers` into the log,
    // so they are checked too (D208 (4)).
    let kind = fields
        .memory_type
        .as_deref()
        .or(stored.memory_type.as_deref())
        .unwrap_or_default();
    let becomes_decision = kind == "decision" && stored.memory_type.as_deref() != Some(kind);
    if client_metadata.is_some() || becomes_decision {
        crate::decision_ref::check_answers(store, kind, metadata)?;
    }
    check_persona_edit(stored, input.category.as_deref(), metadata)?;
    // Becoming a decision schedules its follow-up; staying one does not.
    let scheduled = if stored.memory_type.as_deref() == Some("decision") {
        None
    } else {
        crate::review::schedule_if_decision(fields.memory_type.as_deref(), metadata)
    };

    // `sensitive` is an `Option<bool>`: `None` leaves the flag alone, so an
    // update that does not mention it cannot silently clear it.
    // `clear_superseded` has one direction only: re-superseding is
    // `remind_me_add`'s job, on detecting a contradiction, never something an
    // update asserts directly.
    let edit = MemoryEdit {
        content: input.content.clone(),
        category: input.category.clone(),
        tags: input.tags.clone(),
        metadata: scheduled.or_else(|| client_metadata.clone()),
        sensitive: input.sensitive,
        clear_superseded: input.clear_superseded,
        memory_type: fields.memory_type.clone(),
        decay_rate: fields.memory_type.as_deref().map(get_decay_rate),
        confidence: fields.confidence,
        valid_from: fields.valid_from.clone(),
        valid_until: fields.valid_until.clone(),
        verified_at: fields.verified_at.clone(),
        outcome: fields.outcome.clone(),
        project,
        ..MemoryEdit::at(now.clone())
    };
    let nothing_to_write = MemoryEdit {
        updated_at: edit.updated_at.clone(),
        ..MemoryEdit::default()
    };
    if edit == nothing_to_write {
        return Ok(UpdateOutcome::NoFields);
    }

    // Before the UPDATE, not after: a revision exists to hold the value this
    // edit is about to replace. Issue #109's audit found the reference writes
    // revisions from this path alone — reclassify, normalize, annotate,
    // consolidate and decompose record nothing — so this is the only call
    // site, and `history.rs`'s module docs carry the reasoning.
    //
    // Access tracking never reaches here (it writes `accessed_at` directly),
    // so a read cannot produce a revision.
    let tracked = crate::history::TrackedChanges {
        content: input.content.clone(),
        category: input.category.clone(),
        tags_json: input
            .tags
            .as_ref()
            .map(|t| serde_json::to_string(t).unwrap_or_else(|_| "[]".to_string())),
        metadata_json: client_metadata
            .as_ref()
            .map(|m| serde_json::to_string(m).unwrap_or_else(|_| "{}".to_string())),
        sensitive: input.sensitive,
        project: edit.project.clone().map(Some),
    };
    // The revision and the edit land together or not at all (Q21): a
    // revision without its edit would hold the current value as history.
    // Already inside the caller's transaction, so this joins it.
    store.atomically(|store| -> Result<()> {
        crate::history::capture_revision(store, &input.memory_id, &tracked, None)?;
        Memories::new(store).apply_edit(&input.memory_id, &edit)?;
        // A wholesale metadata edit drops the `answers` mirror its links back.
        if client_metadata.is_some() {
            crate::link_write::restore_answers(store, &input.memory_id, &now)?;
        }
        Ok(())
    })?;
    // A memory made sensitive or quarantined leaves its partners' labels; a dismiss clears both sides.
    // An explicit dismiss wins: it clears both sides and keeps the pair.
    let hidden = Memories::new(store)
        .get_live(&input.memory_id)?
        .is_some_and(|m| !crate::contested::eligible(&m));
    if dismiss {
        crate::contested::dismiss(store, &input.memory_id)?;
    } else if hidden {
        crate::contested::release(store, &input.memory_id)?;
    }
    Ok(UpdateOutcome::Updated(Box::new(stored.clone())))
}

/// Delete a memory. Returns `false` if no live memory had that id.
///
/// Soft-deletes (tombstones via `deleted_at` + bumps `updated_at`) in a store
/// that synced ([`crate::sync::store_syncs`]), so its outbox and its copies
/// agree; the tombstone is excluded from every normal read. A store that
/// never synced has nothing to propagate to, so this is a plain, immediate
/// delete.
///
/// The queued payload carries `deleted_at`, so the tombstone travels. The
/// tombstone keeps no text (ADR-0024): its content becomes
/// [`crate::sync::TOMBSTONE_CONTENT`] and its tags and triple go, and its
/// revision history is deleted on either path. It is never purged, since the
/// row is what a stale copy of the memory loses to.
///
/// The FTS row and `memory_tags` go with the write (`db::derived`). Everything else is
/// cleaned up explicitly, because the reference's schema carries **no foreign
/// keys** on `memory_entities`, `memory_feedback` or `memory_associations` —
/// deliberately, since sync can deliver a link before the memory it points at,
/// and a cascade would reject that. This crate previously relied on a cascade
/// it had added itself; regenerating the schema from `remind_me` removed it.
pub fn delete_memory(store: &Store<'_>, memory_id: &str) -> Result<bool> {
    let memories = Memories::new(store);
    // The category is read before either delete path: a hard delete removes
    // the row, so after this point there is nothing left to read it from, and
    // the event would have to guess.
    let Some(category) = memories.live_category(memory_id)? else {
        return Ok(false);
    };
    refuse_protected(store, &[memory_id.to_string()])?;

    // Every part of the delete lands, or none does (Q21): a crash between
    // them must not leave a deleted memory's revisions holding its text.
    let deleted = store.atomically(|store| -> Result<bool> {
        // A tombstoned memory's embeddings are stale the moment it stops
        // being searchable, same as an incoming sync tombstone's are, so
        // they go on either path.
        crate::vectors::delete_chunks_for_memory(store, memory_id)?;
        // Decisions that answered it must not keep naming a gone question.
        crate::link_write::detach_question(store, memory_id, &Utc::now().to_rfc3339())?;
        crate::contested::release(store, memory_id)?;

        let tombstone_at = crate::sync::store_syncs(store)?.then(|| Utc::now().to_rfc3339());
        if !Memories::new(store).delete_live(memory_id, tombstone_at.as_deref())? {
            return Ok(false);
        }

        // Entities themselves survive — other memories may still mention them.
        crate::db::entities::Entities::new(store).unlink_memory(memory_id)?;
        crate::db::feedback::Feedback::new(store).delete_for(memory_id)?;
        crate::db::related::Related::new(store).unlink_memory(memory_id)?;
        // A link to or from it would name a record that is gone (#1910).
        crate::db::links::Links::new(store).unlink_record(memory_id)?;
        // Its history would keep the text the delete removes (ADR-0024).
        crate::db::history::Revisions::new(store).delete_for(memory_id)?;
        Ok(true)
    })?;
    if !deleted {
        return Ok(false);
    }

    crate::events::emit(crate::events::Event::Deleted, memory_id, &category);

    Ok(true)
}

/// Drop what ADR-0024 says a tombstone must not keep, for the memories
/// deleted before a delete did it: their text, and their revision history.
/// Run at every open; after the first it finds nothing. Returns how many
/// tombstones were emptied and how many revisions went.
pub fn empty_tombstones(store: &Store<'_>) -> Result<(usize, usize)> {
    let emptied = Memories::new(store).empty_tombstones()?;
    let revisions = crate::db::history::Revisions::new(store).delete_of_tombstones()?;
    if emptied > 0 || revisions > 0 {
        eprintln!(
            "rusty-remind-me: dropped the text of {emptied} deleted memories \
             and {revisions} of their revisions (ADR-0024)"
        );
    }
    Ok((emptied, revisions))
}

/// Delete several memories by id in one request.
///
/// Applies the exact same per-memory logic as [`delete_memory`] to each id
/// independently — reused, not reimplemented, so the two paths cannot drift —
/// and one missing id does not fail the rest of the batch.
pub fn bulk_delete(store: &Store<'_>, ids: &[String]) -> Result<BulkDeleteResult> {
    // Checked before any delete, so a claim or dialog in the batch refuses all of it.
    refuse_protected(store, ids)?;
    let mut result = BulkDeleteResult::default();
    for id in ids {
        if delete_memory(store, id)? {
            result.deleted.push(id.clone());
        } else {
            result.not_found.push(id.clone());
        }
    }
    Ok(result)
}

/// Refuse when any of `ids` is append-only: a project claim (ADR-0027) or a
/// dialog row ([`crate::dialog`]). Missing ids are left to the caller.
fn refuse_protected(store: &Store<'_>, ids: &[String]) -> Result<()> {
    let memories = Memories::new(store);
    for id in ids {
        if let Some(memory) = memories.get_live(id)? {
            crate::dialog::refuse_protected_edit(&memory)?;
        }
    }
    Ok(())
}

/// Add, remove, or replace tags on several memories in one request.
///
/// A missing id is recorded in `not_found` and the rest of the batch still
/// applies, matching [`bulk_delete`]'s per-item error handling.
pub fn bulk_tag(store: &Store<'_>, input: &BulkTagInput) -> Result<BulkTagResult> {
    refuse_protected(store, &input.ids)?;
    let memories = Memories::new(store);
    let now = Utc::now().to_rfc3339();
    let mut result = BulkTagResult::default();

    for id in &input.ids {
        let Some(memory) = get_memory_by_id(store, id)? else {
            result.not_found.push(id.clone());
            continue;
        };

        let new_tags = match input.mode {
            TagMode::Set => crate::entity::dedup_preserving_order(input.tags.iter().cloned()),
            TagMode::Remove => memory
                .tags
                .into_iter()
                .filter(|t| !input.tags.contains(t))
                .collect(),
            TagMode::Add => crate::entity::dedup_preserving_order(
                memory.tags.into_iter().chain(input.tags.iter().cloned()),
            ),
        };

        memories.apply_edit(
            id,
            &MemoryEdit {
                tags: Some(new_tags),
                ..MemoryEdit::at(now.as_str())
            },
        )?;
        result.updated.push(id.clone());
    }

    Ok(result)
}

/// Apply a batch of annotations: SPO triple fields and entity mentions.
///
/// Per-item error handling, matching the reference: an unknown `memory_id` is
/// recorded in `errors` and the rest of the batch still applies. An
/// all-or-nothing transaction would mean one stale id from an extraction pass
/// discards up to 99 good annotations.
///
/// Only the SPO fields actually supplied are written; omitted ones keep their
/// current value. `updated_at` moves whenever an annotation is applied, even if
/// it only added entity mentions.
pub fn annotate_memories(store: &Store<'_>, input: &AnnotateInput) -> Result<AnnotateResult> {
    let memories = Memories::new(store);
    let now = Utc::now().to_rfc3339();
    let mut results = Vec::new();
    let mut errors = Vec::new();

    for annotation in &input.annotations {
        let Some(stored) = get_memory_by_id(store, &annotation.memory_id)? else {
            errors.push(AnnotationError {
                memory_id: annotation.memory_id.clone(),
                error: "memory not found".to_string(),
            });
            continue;
        };
        let guarded = crate::project::refuse_reserved_predicate(annotation.predicate.as_deref())
            .and_then(|()| crate::dialog::refuse_protected_edit(&stored))
            .and_then(|()| crate::topic::refuse_topic_entities(&annotation.entities));
        if let Err(refused) = guarded {
            errors.push(AnnotationError {
                memory_id: annotation.memory_id.clone(),
                error: refused.to_string(),
            });
            continue;
        }

        memories.apply_edit(
            &annotation.memory_id,
            &MemoryEdit {
                subject: annotation.subject.clone(),
                predicate: annotation.predicate.clone(),
                object: annotation.object.clone(),
                ..MemoryEdit::at(now.as_str())
            },
        )?;

        let entities_linked = crate::entity::apply_entity_mentions(
            store,
            &annotation.memory_id,
            &annotation.entities,
        )?;

        // After the mentions, never before: the edge is only recorded when both
        // sides of the triple resolve to *known* entities, and the ones this
        // annotation names were created a moment ago.
        crate::entity::maybe_link_entity_relation(
            store,
            annotation.subject.as_deref(),
            annotation.predicate.as_deref(),
            annotation.object.as_deref(),
        )?;

        // Against the triple the memory holds now, which an annotation that
        // set only some of the three completes. Same rule `decompose` applies.
        let superseded_ids = match get_memory_by_id(store, &annotation.memory_id)? {
            Some(m) => crate::entity::supersede_contradicting_facts(
                store,
                &m.id,
                m.subject.as_deref(),
                m.predicate.as_deref(),
                m.object.as_deref(),
            )?,
            None => Vec::new(),
        };

        results.push(AnnotationApplied {
            memory_id: annotation.memory_id.clone(),
            entities_linked,
            superseded_ids,
        });
    }

    Ok(AnnotateResult {
        annotated: results.len(),
        results,
        errors,
    })
}

/// Apply memory-type classifications, updating the decay rate to match.
///
/// `decay_rate` is a pure function of `memory_type` ([`get_decay_rate`]), and
/// this is the only place that writes it. Idempotent: reclassifying overwrites
/// the previous type and rate.
///
/// Unknown ids are collected into `not_found` rather than failing the batch —
/// a classification pass over stale ids should not discard its good work.
/// Vitality and `base_weight` are untouched; classification says what a memory
/// *is*, not how much it has been used.
pub fn reclassify_memories(store: &Store<'_>, input: &ReclassifyInput) -> Result<ReclassifyResult> {
    let memories = Memories::new(store);
    let now = Utc::now().to_rfc3339();
    let mut updated = 0;
    let mut not_found = Vec::new();
    let mut refused = Vec::new();

    for classification in &input.classifications {
        let Some(stored) = get_memory_by_id(store, &classification.memory_id)? else {
            not_found.push(classification.memory_id.clone());
            continue;
        };
        if crate::dialog::is_dialog(&stored) {
            refused.push(classification.memory_id.clone());
            continue;
        }
        // A mute stays a preference (card #1485): another kind would drop it
        // from the mute list silently, with no unmute in its history.
        if stored.category == crate::mute::CATEGORY
            && classification.memory_type != crate::mute::KIND.as_str()
        {
            refused.push(classification.memory_id.clone());
            continue;
        }
        // A row holding a global number keeps its type (D207, D209), so
        // the number stays in its log.
        if crate::decision_ref::holds_global(&stored)
            && stored.memory_type.as_deref() != Some(classification.memory_type.as_str())
        {
            refused.push(classification.memory_id.clone());
            continue;
        }
        // Becoming a decision brings its stored `answers` into the log.
        let becomes_decision = classification.memory_type == "decision"
            && stored.memory_type.as_deref() != Some("decision");
        if becomes_decision {
            match crate::decision_ref::check_answers(store, "decision", &stored.metadata) {
                Err(StoreError::Invalid(_)) => {
                    refused.push(classification.memory_id.clone());
                    continue;
                }
                other => other?,
            }
        }
        // Becoming a decision schedules its follow-up; staying one does not.
        let metadata = if stored.memory_type.as_deref() == Some("decision") {
            None
        } else {
            crate::review::schedule_if_decision(
                Some(classification.memory_type.as_str()),
                &stored.metadata,
            )
        };

        memories.apply_edit(
            &classification.memory_id,
            &MemoryEdit {
                metadata,
                memory_type: Some(classification.memory_type.clone()),
                decay_rate: Some(get_decay_rate(&classification.memory_type)),
                ..MemoryEdit::at(now.as_str())
            },
        )?;
        updated += 1;
    }

    Ok(ReclassifyResult {
        updated,
        not_found,
        refused,
        total: input.classifications.len(),
    })
}

/// Fetch memories still awaiting classification, with a snippet for review.
///
/// `total_unclassified` counts every remaining memory, not just this page, so a
/// caller can tell whether another round is worth requesting.
pub fn unclassified_batch(
    store: &Store<'_>,
    input: &ReclassifyBatchInput,
) -> Result<ReclassifyBatchResult> {
    let batch_size = input
        .batch_size
        .clamp(RECLASSIFY_BATCH_MIN, RECLASSIFY_BATCH_MAX);

    let (total_unclassified, memories) =
        Memories::new(store).of_type_page(UNCLASSIFIED, batch_size)?;

    Ok(ReclassifyBatchResult {
        memories,
        total_unclassified,
    })
}

/// Search with the configured embedder, if one is resolvable and answering.
///
/// Thin wrapper over [`search_memories_with_embedder`]. Every existing caller
/// keeps its behaviour: `available_embedder` probes the configured backend and
/// yields `None` when none is set or it does not answer, which is the same
/// "keyword-only" case the fused ranker already handles.
pub fn search_memories(
    store: &Store<'_>,
    input: &MemorySearchInput,
) -> Result<Vec<MemorySearchResult>> {
    let configured = crate::embedder::available_embedder();
    search_memories_with_embedder(
        store,
        input,
        configured
            .as_ref()
            .map(|e| &**e as &dyn crate::embedder::Embedder),
    )
}

/// The plain-`Vec` form, for the many callers that want results and not the
/// budget accounting. Kept so #200 did not have to churn ten call sites to
/// report five numbers.
pub fn search_memories_with_embedder(
    store: &Store<'_>,
    input: &MemorySearchInput,
    embedder: Option<&dyn crate::embedder::Embedder>,
) -> Result<Vec<MemorySearchResult>> {
    Ok(search_memories_budgeted(store, input, embedder)?.results)
}

/// Search with a caller-supplied embedder, or none.
///
/// [`Embedder`](crate::embedder::Embedder) exists as a trait so "a future
/// backend (ONNX-in-process, say) can be added without touching anything that
/// already depends on this" — its own words. That was not quite true while this
/// function reached for the concrete `available_embedder()` itself: a caller
/// holding a perfectly good `impl Embedder` had no way to get it in here, and
/// the only supported backend was the one this module named.
///
/// `None` means keyword-only, explicitly rather than by a failed probe. That
/// distinction matters to a caller that needs the *same* query to return the
/// *same* rows every time: `search_memories` degrades to keyword-only when the
/// daemon is unreachable, which is the right call for an interactive search and
/// the wrong one where reproducibility is the requirement. Passing `None` — or a
/// deterministic in-process embedder — makes that choice at the call site rather
/// than leaving it to whether a probe happened to succeed.
/// [`search_memories_with_embedder`], but keeping the token-budget counts
/// instead of discarding them (#200).
pub fn search_memories_budgeted(
    store: &Store<'_>,
    input: &MemorySearchInput,
    embedder: Option<&dyn crate::embedder::Embedder>,
) -> Result<crate::retrieval::TrimOutcome> {
    // Reading the deadline here rather than inside means the clock starts
    // before any work — including the FTS query, which is not free on a large
    // store.
    search_memories_deadlined(
        store,
        input,
        embedder,
        crate::retrieval::Deadline::from_env(),
    )
}

/// [`search_memories_budgeted`] with the wall-clock deadline supplied rather
/// than read from the environment (#257).
///
/// Exists for the same reason [`search_memories_with_embedder`] does: the
/// environment-reading wrapper is convenient and untestable. A deadline from
/// `REMIND_ME_SEARCH_DEADLINE_MS` starts its clock when the search starts, so
/// from outside there is no way to arrange for it to have already passed
/// except by making the search itself slow — which is a race, not a test.
///
/// Also useful in production: a background saved-search poll can afford a
/// longer budget than an interactive query, and passing one beats mutating a
/// process-global.
pub fn search_memories_deadlined(
    store: &Store<'_>,
    input: &MemorySearchInput,
    embedder: Option<&dyn crate::embedder::Embedder>,
    deadline: crate::retrieval::Deadline,
) -> Result<crate::retrieval::TrimOutcome> {
    search_ranked(
        store,
        input,
        embedder,
        deadline,
        &|_| false,
        Default::default(),
    )
}

/// [`search_memories_deadlined`] with card #568's recency buckets (off
/// unless the search tool's flag or the eval harness turns them on).
pub fn search_memories_deadlined_with(
    store: &Store<'_>,
    input: &MemorySearchInput,
    embedder: Option<&dyn crate::embedder::Embedder>,
    deadline: crate::retrieval::Deadline,
    time_buckets: crate::time_buckets::Mode,
) -> Result<crate::retrieval::TrimOutcome> {
    search_ranked(store, input, embedder, deadline, &|_| false, time_buckets)
}

/// [`search_memories`] with the memories `skip` matches left out of both
/// ranking lanes, before their limits, so they never take a hit's place and
/// the candidate pool stays the size `input` asks for. For a caller that
/// shows some memories apart or not at all, as the prompt hook does dead ends
/// (card #1484) and muted memories (card #1485).
pub fn search_memories_skipping(
    store: &Store<'_>,
    input: &MemorySearchInput,
    skip: &dyn Fn(&Memory) -> bool,
) -> Result<Vec<MemorySearchResult>> {
    let configured = crate::embedder::available_embedder();
    let embedder = configured
        .as_ref()
        .map(|e| &**e as &dyn crate::embedder::Embedder);
    let deadline = crate::retrieval::Deadline::from_env();
    Ok(search_ranked(store, input, embedder, deadline, skip, Default::default())?.results)
}

/// [`search_memories`] with dead ends left out of both ranking lanes, before
/// their limits, so they never take a hit's place and the candidate pool
/// stays the size `input` asks for. For a caller that shows dead ends apart,
/// as warnings (card #1484). Kept as landed in #440; it is
/// [`search_memories_skipping`] with [`crate::dead_ends::is_dead_end`].
pub fn search_memories_without_dead_ends(
    store: &Store<'_>,
    input: &MemorySearchInput,
) -> Result<Vec<MemorySearchResult>> {
    search_memories_skipping(store, input, &crate::dead_ends::is_dead_end)
}

/// The search behind [`search_memories_deadlined`]. `skip` leaves memories
/// out of both lanes, inside each before its limit; `time_buckets` is card
/// #568's recency mode, applied to what is left before the cut.
fn search_ranked(
    store: &Store<'_>,
    input: &MemorySearchInput,
    embedder: Option<&dyn crate::embedder::Embedder>,
    deadline: crate::retrieval::Deadline,
    skip: &dyn Fn(&Memory) -> bool,
    time_buckets: crate::time_buckets::Mode,
) -> Result<crate::retrieval::TrimOutcome> {
    // Quarantined memories leave both lanes with whatever the caller skips,
    // before each lane's limit, unless asked for (D202).
    let held =
        |m: &Memory| !input.include_quarantined && crate::quarantine::is_quarantined(&m.metadata);
    let skip_or_held = |m: &Memory| skip(m) || held(m);
    let skip: &dyn Fn(&Memory) -> bool = &skip_or_held;
    let trust = crate::trust::TrustConfig::load().weights();
    let memories_repo = Memories::new(store);
    let mut timing = crate::retrieval::SearchTiming {
        deadline_ms: deadline.limit_ms(),
        ..Default::default()
    };

    let weights = choose_rrf_weights(&input.query, input.strategy);

    // Raw user text is not a valid FTS5 MATCH expression — ordinary punctuation
    // is operator syntax there, so a question like "what's the plan?" was a
    // syntax error rather than a search. No phrases leaves nothing to rank —
    // handled below, once the filter exists.
    let phrases = crate::fts::query_phrases(&input.query);
    // An entity the store has never seen matches nothing: an empty result,
    // not an error, as `search_paginated` answers it.
    let scope = input.scope.resolve(store)?;
    let Some(narrowing) = resolve_narrowing(store, input)? else {
        let mut outcome = trim_by_token_budget(Vec::new(), input.token_budget, input.detail);
        timing.elapsed_ms = deadline.elapsed_ms();
        outcome.timing = timing;
        return Ok(outcome);
    };

    // Dormancy is filtered on *effective* vitality, inside the query and before
    // its limit: the stored column never decays, and thinning a page after the
    // limit under-fills it (the reference's `DI-03`).
    // Decisions and preferences are exempt from the default floor, not from a
    // caller's explicit `min_vitality` (Millwright R1).
    let filter = KeywordFilter {
        hide_dormant: !input.include_dormant,
        min_effective_vitality: (input.min_vitality > 0.0).then_some(input.min_vitality),
        category: input.category.clone(),
        include_sensitive: input.include_sensitive,
        scope: scope.clone(),
        exclude_raw: !input.ranks_raw(),
        narrowing: narrowing.clone(),
        window: input.window,
    };

    // Nothing to rank. A bounded window still asks a question — "what
    // happened in the last two days" — so answer it as a newest-first listing;
    // with no window either, nothing was searchable.
    // `limit` applies after `apply_validity`, so a dropped or demoted row
    // gives its place to an eligible one, as in the ranked path.
    if phrases.is_empty() {
        // A dated dialog listing is bounded to what the dialog store holds
        // in the window (#1650, D172); `memories` stays the authority on
        // what a caller may see, so every filter below still applies.
        let in_store = if crate::dialog_listing::wants(input) {
            crate::dialog_listing::ids(store, input, &deadline)?
        } else {
            None
        };
        let mut dormant_excluded = 0;
        let listed = if input.window.is_unbounded() {
            Vec::new()
        } else {
            // With dormant rows admitted, so the ones the floor hides can be
            // counted (#230); then held to the floor like any listing.
            let now = Utc::now();
            let (hits, dormant): (Vec<Memory>, Vec<Memory>) = memories_repo
                .window_hits(&KeywordFilter {
                    hide_dormant: false,
                    ..filter.clone()
                })?
                .into_iter()
                .filter(|m| in_store.as_ref().is_none_or(|ids| ids.contains(&m.id)))
                .filter(|m| !skip(m))
                .partition(|m| filter.vital_enough(m, now));
            dormant_excluded = dormant
                .iter()
                .filter(|m| dormant_only(&filter, input, m, now))
                .count();
            let mut listed = crate::retrieval::apply_validity(
                hits.into_iter().map(listed_result).collect(),
                Utc::now(),
                input.include_expired,
                input.min_confidence,
                &trust,
            );
            listed.truncate(input.limit);
            crate::dialog_read::bodies_from_store(store, listed.iter_mut().map(|r| &mut r.memory))?;
            listed
        };
        if listed.is_empty() && filter.exclude_raw && !input.window.is_unbounded() {
            return raw_fallback(store, input, embedder, deadline, timing, skip, time_buckets);
        }
        let mut outcome = trim_by_token_budget(listed, input.token_budget, input.detail);
        timing.elapsed_ms = deadline.elapsed_ms();
        outcome.timing = timing;
        outcome.dormant_excluded = dormant_excluded;
        return Ok(outcome);
    }

    // In primary mode a ranked search that admits dialogs also takes them
    // from the dialog store's keyword index (D81, D212): `memories` still
    // decides what is visible, and semantic search over dialogs stops. The
    // `memories` matches keep a dialog only by its tags or category, which
    // are indexed only there; its text is the dialog store's to match (D239).
    let category_admits_dialogs = filter
        .category
        .as_deref()
        .is_none_or(|c| c == crate::models::DIALOG_CATEGORY);
    let store_dialogs =
        !filter.exclude_raw && category_admits_dialogs && crate::dialog_index::ranks_dialogs(store);
    let skip_by_text = |m: &Memory| {
        skip(m)
            || (store_dialogs
                && crate::dialog::is_store_dialog(m)
                && !crate::db::memories::matches_fields(m, &phrases))
    };
    // `RrfFusion::Score` mode needs the raw BM25 magnitude alongside each hit.
    let mut keyword_hits =
        memories_repo.keyword_hits_skipping(&phrases, &filter, input.limit * 2, &skip_by_text)?;
    if store_dialogs {
        let matched: std::collections::HashSet<String> =
            keyword_hits.iter().map(|(m, _)| m.id.clone()).collect();
        let now = Utc::now();
        let admit = |m: &Memory| {
            (input.include_sensitive || !m.sensitive)
                && filter.category.as_ref().is_none_or(|c| &m.category == c)
                && scope.matches_memory(m)
                && input.window.contains_memory(m)
                && narrowing.admits(m)
                && !skip(m)
                && filter.vital_enough(m, now)
                && !matched.contains(&m.id)
        };
        let dialog_hits =
            crate::dialog_index::ranked_hits(store, &input.query, input.limit * 2, &admit)?;
        keyword_hits = interleave_by_rank(keyword_hits, dialog_hits, input.limit * 2);
        // Rerank, snippets and the token budget read the text (D231).
        crate::dialog_read::bodies_from_store(store, keyword_hits.iter_mut().map(|(m, _)| m))?;
    }
    let mut keyword_memories = Vec::new();
    let mut keyword_bm25 = std::collections::HashMap::new();
    for (memory, bm25_score) in keyword_hits {
        keyword_bm25.insert(memory.id.clone(), bm25_score);
        keyword_memories.push(memory);
    }
    // Dormant matches the floor kept out, from both halves, so a reader can
    // tell "nothing matched" from "what matched has gone dormant" (#230).
    let dormant_ids = std::cell::RefCell::new(dormant_keyword_matches(
        &memories_repo,
        &phrases,
        &filter,
        input,
        input.limit * 2,
    )?);

    // Semantic augmentation is entirely optional: no embedder passed in — because
    // the caller has none, or because `search_memories` found none configured or
    // reachable — means an empty list, which `rank_rrf` treats as "semantic
    // search did not run" rather than as a real empty result — see its own
    // doc comment. Any failure during the search itself (the embedder
    // rejects the query text, say) degrades the same way rather than
    // failing the keyword search it would otherwise still have been able to
    // answer.
    // The deadline gates *entry* to the semantic stage. Once inside, the
    // embedder's own socket timeouts bound it and this cannot preempt them —
    // see `Deadline`'s doc comment. What this prevents is a search that has
    // already spent its budget on the keyword half going on to spend a
    // connect-timeout more on a daemon that is not answering.
    //
    // Degrading to keyword-only rather than erroring is the same choice the
    // `None` arm below already makes for an unconfigured embedder: partial
    // results with an honest label beat a killed query.
    let semantic_embedder = match embedder {
        Some(_) if deadline.expired() => {
            timing.skipped.push("semantic".to_string());
            None
        }
        other => other,
    };

    let (semantic_memories, semantic_similarity) = match semantic_embedder {
        Some(semantic) => {
            let extra_texts = crate::query_expansion::expand_query(&input.query);
            // Filtering the keyword half alone would not be enough: RRF fuses
            // two independent result sets, so a sensitive, out-of-scope,
            // out-of-window or raw memory excluded there could still arrive
            // through the semantic half. Admitted inside the scan, before its limit,
            // so the filters never starve the semantic list. That includes the
            // vitality floor: a dormant row kept out of the keyword half must
            // not return through vectors (#564).
            let now = Utc::now();
            let hidden = if input.include_sensitive {
                std::collections::HashSet::new()
            } else {
                memories_repo.sensitive_ids()?
            };
            let admit = |m: &Memory| {
                let eligible = !hidden.contains(&m.id)
                    && scope.matches_memory(m)
                    && input.window.contains_memory(m)
                    && narrowing.admits(m)
                    && !skip(m)
                    // Raw rows go before the best `limit * 2` are chosen, or
                    // stronger raw hits would take every slot (ADR-0029).
                    && !(filter.exclude_raw && is_raw_category(&m.category))
                    // Primary mode: dialogs rank by keyword only (D212).
                    && !(store_dialogs && crate::dialog::is_store_dialog(m));
                if !eligible {
                    return false;
                }
                if filter.vital_enough(m, now) {
                    return true;
                }
                if dormant_only(&filter, input, m, now) {
                    dormant_ids.borrow_mut().insert(m.id.clone());
                }
                false
            };
            // A failure here still degrades to keyword-only, as before, but
            // is reported as a failed stage rather than passing for a clean
            // search that found nothing semantically.
            let scored = match crate::vectors::semantic_search_admitted(
                store,
                semantic,
                &input.query,
                &extra_texts,
                input.limit * 2,
                input.category.as_deref(),
                &admit,
            ) {
                Ok(scored) => scored,
                // The error itself is not logged: an embedding error can
                // carry the provider's raw response body.
                Err(_) => {
                    eprintln!("rusty-remind-me: a search's semantic stage failed");
                    timing.failed.push("semantic".to_string());
                    Vec::new()
                }
            };
            let mut memories = Vec::with_capacity(scored.len());
            let mut similarity = std::collections::HashMap::with_capacity(scored.len());
            for (memory, sim) in scored {
                similarity.insert(memory.id.clone(), sim as f64);
                memories.push(memory);
            }
            (memories, similarity)
        }
        None => (Vec::new(), std::collections::HashMap::new()),
    };

    let config = RrfConfig {
        k: rrf_k_from_env(),
        weights,
        fusion: RrfFusion::from_env(),
    };
    let signals = RrfSignals {
        keyword_bm25,
        semantic_similarity,
    };

    let ranked = rank_rrf(keyword_memories, semantic_memories, config, &signals);

    // Query-contextual feedback adjustment (issue #94): nudges `score` by
    // any similarly-worded past feedback before truncating to `limit`, so a
    // memory boosted from just past the cutoff can still make the page.
    let ranked = apply_feedback_adjustment(store, &input.query, ranked)?;

    // Validity and confidence scale the fused score; expired and
    // low-confidence rows can be dropped on request. Before truncation, so
    // a demoted row gives its place to one that is in window.
    let mut ranked = crate::retrieval::apply_validity(
        ranked,
        Utc::now(),
        input.include_expired,
        input.min_confidence,
        &trust,
    );

    // Optional cross-encoder rerank of the head, before truncation. The pool
    // is deliberately wider than `limit`: rescoring only what was already
    // going to be returned would throw away the most useful thing a
    // cross-encoder does, which is promote a candidate from just past the
    // cutoff. Feedback runs first so its nudge perturbs the order feeding the
    // cross-encoder, leaving the cross-encoder with the final say.
    // Recency (card #568) can lift a hit from past the pool, so it keeps the
    // tail aside, unreranked, instead of dropping it here.
    let pool = crate::reranker::pool_size(input.limit).min(ranked.len());
    let mut tail = if time_buckets == crate::time_buckets::Mode::Off {
        Vec::new()
    } else {
        ranked.split_off(pool)
    };
    ranked.truncate(pool);
    // Second gate. The reranker is in-process rather than networked, so this
    // is not about a hung daemon — it is about not spending cross-encoder CPU
    // reordering results for a caller who has already waited longer than they
    // agreed to. The results stay in RRF order, which is a worse ranking, not
    // a wrong one.
    //
    // Guarded on **both** `available()` and `enabled()`, which mean different
    // things: `enabled()` is the setting and defaults to *true*, while
    // `available()` is `cfg!(feature = "rerank")` and is false on a default
    // build. Guarding on `enabled()` alone would report "skipped rerank" on
    // every expired-deadline search in a build with no reranker compiled in —
    // a fabricated degradation signal, and precisely the failure this line
    // exists to avoid.
    let rerank_would_run = crate::reranker::available() && crate::reranker::enabled();
    let mut ranked = if rerank_would_run && deadline.expired() {
        timing.skipped.push("rerank".to_string());
        ranked
    } else {
        crate::reranker::maybe_rerank(&input.query, ranked)
    };
    // Card #568 recency buckets, off unless the caller turns them on: on
    // every candidate (the reranked head, then the tail in rank order), after
    // every ranking stage and before the cut, so pages stay stable.
    if time_buckets != crate::time_buckets::Mode::Off {
        ranked.append(&mut tail);
        ranked = crate::time_buckets::apply(
            ranked,
            time_buckets,
            &input.window,
            input.limit,
            Utc::now(),
        );
    }
    ranked.truncate(input.limit);
    // Every dialog shown, however it was reached, carries the store's text.
    crate::dialog_read::bodies_from_store(store, ranked.iter_mut().map(|r| &mut r.memory))?;

    if ranked.is_empty() && filter.exclude_raw {
        return raw_fallback(store, input, embedder, deadline, timing, skip, time_buckets);
    }

    let mut outcome = trim_by_token_budget(ranked, input.token_budget, input.detail);
    timing.elapsed_ms = deadline.elapsed_ms();
    outcome.timing = timing;
    outcome.dormant_excluded = dormant_ids.into_inner().len();
    Ok(outcome)
}

/// Whether the dormancy floor alone keeps `memory` out: it is dormant, yet
/// clears the caller's explicit `min_effective_vitality` and the validity
/// bars `apply_validity` holds every hit to (expiry, `min_confidence`). Such
/// a row is one `include_dormant` would return, so only it is counted.
fn dormant_only(
    filter: &KeywordFilter,
    input: &MemorySearchInput,
    memory: &Memory,
    now: chrono::DateTime<Utc>,
) -> bool {
    let floor_only = KeywordFilter {
        hide_dormant: false,
        ..filter.clone()
    };
    filter.hide_dormant
        && !filter.vital_enough(memory, now)
        && floor_only.vital_enough(memory, now)
        && crate::retrieval::passes_validity(
            memory,
            now,
            input.include_expired,
            input.min_confidence,
        )
}

/// The ids of keyword matches that only the dormancy floor left out
/// ([`dormant_only`]), among the first `limit` matches with dormant ones
/// admitted. Empty when dormant memories were not hidden. One extra bounded
/// full-text query.
fn dormant_keyword_matches(
    memories: &Memories<'_>,
    phrases: &[String],
    filter: &KeywordFilter,
    input: &MemorySearchInput,
    limit: usize,
) -> Result<std::collections::HashSet<String>> {
    if !filter.hide_dormant || phrases.is_empty() {
        return Ok(std::collections::HashSet::new());
    }
    let with_dormant = KeywordFilter {
        hide_dormant: false,
        ..filter.clone()
    };
    let now = Utc::now();
    Ok(memories
        .keyword_hits(phrases, &with_dormant, limit)?
        .into_iter()
        .map(|(memory, _)| memory)
        .filter(|m| dormant_only(filter, input, m, now))
        .map(|m| m.id)
        .collect())
}

/// Nothing refined matched: a session not yet decomposed is still findable
/// through its dialog, so `input` runs again with raw rows admitted and the
/// result is marked (ADR-0029). Same embedder and deadline, so the second
/// pass skips what the first skipped; both passes' skipped and failed stages
/// are kept.
fn raw_fallback(
    store: &Store<'_>,
    input: &MemorySearchInput,
    embedder: Option<&dyn crate::embedder::Embedder>,
    deadline: crate::retrieval::Deadline,
    first: crate::retrieval::SearchTiming,
    skip: &dyn Fn(&Memory) -> bool,
    time_buckets: crate::time_buckets::Mode,
) -> Result<crate::retrieval::TrimOutcome> {
    let raw = MemorySearchInput {
        include_raw: true,
        ..input.clone()
    };
    // The retry keeps the caller's skip and recency mode.
    let mut outcome = search_ranked(store, &raw, embedder, deadline, skip, time_buckets)?;
    outcome.raw_fallback = !outcome.results.is_empty();
    for stage in first.skipped {
        if !outcome.timing.skipped.contains(&stage) {
            outcome.timing.skipped.push(stage);
        }
    }
    for stage in first.failed {
        if !outcome.timing.failed.contains(&stage) {
            outcome.timing.failed.push(stage);
        }
    }
    Ok(outcome)
}

/// `input`'s tag, entity, repo and memory_type filters, resolved against the
/// store. `None` when the entity names nothing this store knows, so no memory
/// can match. Blank values are unset; an unknown memory_type is an error.
pub(crate) fn resolve_narrowing(
    store: &Store<'_>,
    input: &MemorySearchInput,
) -> Result<Option<Narrowing>> {
    fn clean(v: &Option<String>) -> Option<&str> {
        v.as_deref().map(str::trim).filter(|v| !v.is_empty())
    }
    let memory_type = clean(&input.filters.memory_type)
        .map(str::parse::<crate::kinds::MemoryKind>)
        .transpose()?;
    let entity = match clean(&input.filters.entity) {
        None => None,
        Some(name) => {
            let Some(entity) = crate::entity::resolve_entity(store, name)? else {
                return Ok(None);
            };
            Some(EntityMembers {
                canonical: crate::entity::normalize_entity_name(&entity.name),
                linked: Memories::new(store).linked_ids(&entity.id)?,
            })
        }
    };
    let topic = match clean(&input.filters.topic) {
        None => None,
        Some(name) => {
            let Ok(name) = crate::topic::TopicName::parse(name) else {
                return Ok(None);
            };
            let tree = crate::topic::tree(store)?;
            let subtree = tree.subtree(&name);
            if subtree.is_empty() {
                return Ok(None);
            }
            let memories = Memories::new(store);
            let mut members = std::collections::HashSet::new();
            for t in subtree {
                members.extend(memories.linked_ids(&t.entity_id)?);
            }
            Some(members)
        }
    };
    let tags = input
        .tags
        .iter()
        .flatten()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect();
    let linked = crate::link_args::linked_members(
        store,
        &input.filters,
        &input.scope,
        input.include_sensitive,
    )?;
    Ok(Some(Narrowing {
        linked,
        tags,
        tag_match: input.filters.tag_mode,
        entity,
        topic,
        repo: clean(&input.filters.repo).and_then(crate::context::normalize_remote),
        memory_type,
        projectless: false,
    }))
}

/// A window listing's row. There is no relevance to score, so every row gets
/// the same 1.0: the newest-first order survives `apply_validity`'s stable
/// sort, and its validity and confidence factors still push expired and
/// low-confidence rows down, as they do in a ranked search.
fn listed_result(memory: Memory) -> MemorySearchResult {
    MemorySearchResult {
        memory,
        score: 1.0,
        fts_score: None,
        vec_score: None,
        recency_score: None,
        vitality_score: None,
        idf_score: None,
        feedback_adjustment: None,
        rerank_score: None,
        search_method: None,
    }
}

/// Paginated full-text search behind `GET /api/memories/search`.
///
/// Distinct from [`search_memories`]: that function serves the MCP tool's
/// ranked, token-budgeted response; this one serves a `total`/`has_more`
/// pagination envelope, matching [`list_memories`]'s shape so a client pages
/// through search results the same way it pages through a list.
///
/// `input.entity` — an entity name already extracted from the query text via
/// [`crate::fts::extract_entity_token`] — narrows results to memories linked
/// to that entity (via `memory_entities`) or whose structured subject/object
/// equals its canonical name (`FT-04`). An entity name this store has never
/// seen is not an error: it is a real empty page, reported with `message`
/// rather than a 404, since the free-text portion of the query (if any) was
/// still a well-formed request.
///
/// With no free text left after stripping the `entity:` token, matching
/// memories are listed newest-first instead of FTS-ranked — there is nothing
/// for BM25 to rank.
///
/// Superseded memories are excluded unconditionally in both branches. The
/// reference only applies that exclusion on the entity-scoped path (its
/// plain-FTS branch has no `superseded_by` filter at all); this crate's
/// non-paginated `search_memories` has excluded superseded rows unconditionally
/// since the dormancy-filtering fix, and reproducing the reference's
/// inconsistency here would mean two search entry points disagreeing about
/// whether a stale, superseded chunk is a result.
pub fn search_paginated(store: &Store<'_>, input: &SearchPageInput) -> Result<SearchPageResult> {
    let limit = input.limit.clamp(LIST_LIMIT_MIN, LIST_LIMIT_MAX);
    let offset = input.offset;

    // Deliberately narrower than `list_memories`: the reference's `api_search`
    // supports `category` and `tags`, not `source`. Project, writer, type
    // and date are the Search screen's chips (#1689, D237).
    let chips = input
        .chips
        .clone()
        .validated()
        .map_err(StoreError::Invalid)?;
    let mut filter = PageFilter {
        category: input.category.clone().filter(|c| !c.is_empty()),
        tags: input.tags.clone().unwrap_or_default(),
        entity: None,
        // The paged API has no opt-in: a held memory stays out (D202).
        include_quarantined: false,
        // Nor an opt-in for sensitive rows: hidden, as on `GET /memories`.
        include_sensitive: false,
        window: chips
            .window(chrono::Utc::now())
            .map_err(StoreError::Invalid)?,
        project: chips.project,
        written_by: chips.written_by,
        memory_type: chips.memory_type,
    };
    if let Some(entity_query) = &input.entity {
        let Some(entity) = crate::entity::resolve_entity(store, entity_query)? else {
            return Ok(SearchPageResult {
                total: 0,
                count: 0,
                offset,
                limit,
                has_more: false,
                memories: Vec::new(),
                message: Some(format!("No entity found matching {:?}.", entity_query)),
            });
        };
        filter.entity = Some(EntityScope {
            canonical: crate::entity::normalize_entity_name(&entity.name),
            id: entity.id,
        });
    }

    let phrases = crate::fts::query_phrases(&input.query);
    let admits_dialogs = filter
        .category
        .as_deref()
        .is_none_or(|c| c == crate::models::DIALOG_CATEGORY);
    // In primary, dialogs come from the dialog store's index, as in ranked
    // search (D81, D212), so a stripped dialog is still found by its body.
    let dialogs =
        if !phrases.is_empty() && admits_dialogs && crate::dialog_index::ranks_dialogs(store) {
            Some(crate::dialog_index::matching_ids(store, &input.query)?)
        } else {
            None
        };
    let (total, mut memories) = Memories::new(store).keyword_page_with(
        &phrases,
        &filter,
        dialogs.as_deref(),
        limit,
        offset,
    )?;
    crate::dialog_read::bodies_from_store(store, &mut memories)?;

    let count = memories.len();
    Ok(SearchPageResult {
        total,
        count,
        offset,
        limit,
        has_more: total > offset + count,
        memories,
        message: None,
    })
}

/// Search, reinforce co-retrieval, and attach whichever expansions were asked
/// for.
///
/// Co-retrieval is recorded on **every** search that returns two or more
/// results, whether or not `expand_co_retrieval` is set — surfacing is opt-in,
/// recording is not. This does mean a search mutates, which is why the write is
/// confined to this wrapper: [`search_memories`] stays a pure read for callers
/// that only want results.
///
/// The three expansion sections sit *outside* the ranked list and never merge
/// into it, so they do not consume `limit`. See [`crate::expansion`] for why
/// keeping co-retrieval out of the ranking matters.
pub fn search_with_expansions(
    store: &Store<'_>,
    input: &MemorySearchInput,
) -> Result<MemorySearchResponse> {
    // Links are not kept as history: a link filter reads the graph as it is
    // now, so it cannot be asked about an earlier instant (card #1910).
    if input.filters.links.is_some() && (input.as_of.is_some() || input.valid_at.is_some()) {
        return Err(StoreError::Invalid(
            "linked_to / linked_from read the current links and cannot be combined with as_of or valid_at"
                .into(),
        ));
    }
    // A date phrase in the query becomes the window here, at the tool's
    // boundary, and nowhere deeper: saved searches, the brief and export call
    // the ranker directly and keep searching their text as written.
    let inferred = if crate::date_inference::enabled() {
        crate::date_inference::infer(input, Utc::now(), crate::date_phrase::configured_zone)
            .map_err(StoreError::Invalid)?
    } else {
        None
    };
    let narrowed;
    let (input, inferred_window) = match inferred {
        Some((rewritten, applied)) => {
            narrowed = rewritten;
            (&narrowed, Some(applied))
        }
        None => (input, None),
    };

    if let Some(query) = crate::temporal::TemporalQuery::of(input, Utc::now())? {
        return temporal_response(store, input, &query);
    }

    // Card #568: the search tool reads its setting here, like date phrases;
    // the ranker itself only follows what it is passed.
    let time_buckets = crate::time_buckets::Mode::from_env();

    let configured = crate::embedder::available_embedder();

    // The bootstrap is assembled first because it *spends* from the same
    // budget, and the hits are then searched against what is left. Doing it
    // the other way round — search on the full budget, then prepend — would
    // put the response over budget by exactly the size of the bootstrap,
    // which is the failure #200 spent an issue making visible.
    let bootstrap = if input.bootstrap {
        Some(crate::promotion::bootstrap(store, input.token_budget)?)
    } else {
        None
    };

    // Deliberately *not* shadowing `input`: the response reports the budget
    // the caller set, and reading it off a locally-reduced copy would quietly
    // report 600 to someone who asked for 800 and got a 200-token bootstrap.
    //
    // `saturating_sub` rather than a bare `-`: the reserve is capped at half
    // the budget so this cannot currently go negative, but a future change to
    // the cap should degrade to "no budget left for hits" rather than wrap to
    // an enormous one. A budget of 0 (unlimited) stays 0 here, which is right
    // — an unlimited search does not become limited by having a bootstrap.
    // Dead-end warnings spend from the budget next, like the bootstrap, and
    // reserve at most a quarter of it (card #1484, D117).
    let found = search_warnings(store, input)?;
    let spent = bootstrap.as_ref().map_or(0, |b| b.tokens_used) + found.tokens;
    let hit_input;
    let hit_input = if spent == 0 {
        input
    } else {
        hit_input = MemorySearchInput {
            token_budget: input.token_budget.saturating_sub(spent),
            ..input.clone()
        };
        &hit_input
    };

    let embedder = configured
        .as_ref()
        .map(|e| &**e as &dyn crate::embedder::Embedder);
    let outcome = hits_without_warned(store, hit_input, embedder, &found.warnings, time_buckets)?;
    let memories = outcome.results;
    let ids: Vec<String> = memories.iter().map(|r| r.memory.id.clone()).collect();

    expansion::record_co_retrieval(store, &ids)?;
    // Expansions follow the same quarantine rule as the hits (D202).
    let expands = input.expand_entities || input.include_neighbors || input.expand_co_retrieval;
    let held = if expands && !input.include_quarantined {
        Memories::new(store).quarantined_ids()?
    } else {
        std::collections::HashSet::new()
    };

    // Direct hits only. Expansion results are a discovery aid surfaced by
    // adjacency, not answers to the query, and recording them would inflate
    // the vitality of every neighbour on every expanded search.
    //
    // Ordered after the expansions are built so they read the pre-access state:
    // recording rewrites `vitality` and `accessed_at`, and an expansion should
    // describe the store as the caller found it.
    let response = MemorySearchResponse {
        related_via_entities: if input.expand_entities {
            Some(expansion::expand_via_entities(store, &ids, &held)?)
        } else {
            None
        },
        related_via_neighbors: if input.include_neighbors {
            Some(expansion::expand_via_neighbors(store, &memories, &held)?)
        } else {
            None
        },
        related_via_co_retrieval: if input.expand_co_retrieval {
            Some(expansion::expand_via_co_retrieval(store, &ids, &held)?)
        } else {
            None
        },
        timing: outcome.timing,
        raw_fallback: outcome.raw_fallback,
        dormant_excluded: outcome.dormant_excluded,
        bootstrap,
        inferred_window,
        temporal: None,
        warnings: found.warnings,
        warnings_omitted: found.omitted,
        muted: muted_hits(store, input, &memories)?,
        memories,
        total_candidates: outcome.total_candidates,
        returned: outcome.returned,
        trimmed: outcome.trimmed,
        trimmed_ids: outcome.trimmed_ids,
        // Hits only, matching this field's documented meaning. The bootstrap
        // carries its own `tokens_used`, so the response total is the sum of
        // the two rather than either one restated — see the renderer, which
        // prints both.
        tokens_used: outcome.tokens_used,
        // The budget the *caller* set, not what was left after the reserve.
        budget: input.token_budget,
    };

    crate::vitality::record_accesses(store, &ids)?;

    Ok(response)
}

/// A temporal search (card #1724) as a response: a scan, trimmed to the token
/// budget, with no expansions and no access recorded, since reading the past
/// must not reinforce it.
fn temporal_response(
    store: &Store<'_>,
    input: &MemorySearchInput,
    query: &crate::temporal::TemporalQuery,
) -> Result<MemorySearchResponse> {
    let (found, mut report) = crate::temporal::search(store, input, query)?;
    let results = found
        .into_iter()
        .map(|(memory, score)| MemorySearchResult {
            memory,
            score,
            fts_score: None,
            vec_score: None,
            recency_score: None,
            vitality_score: None,
            idf_score: None,
            feedback_adjustment: None,
            rerank_score: None,
            search_method: None,
        })
        .collect();
    let outcome = crate::retrieval::trim_by_token_budget(results, input.token_budget, input.detail);
    let kept: std::collections::HashSet<&str> = outcome
        .results
        .iter()
        .map(|r| r.memory.id.as_str())
        .collect();
    report.notes.retain(|n| kept.contains(n.id.as_str()));
    Ok(MemorySearchResponse {
        memories: outcome.results,
        total_candidates: outcome.total_candidates,
        returned: outcome.returned,
        trimmed: outcome.trimmed,
        trimmed_ids: outcome.trimmed_ids,
        tokens_used: outcome.tokens_used,
        budget: input.token_budget,
        timing: outcome.timing,
        raw_fallback: false,
        dormant_excluded: 0,
        bootstrap: None,
        inferred_window: None,
        temporal: Some(report),
        warnings: Vec::new(),
        warnings_omitted: 0,
        muted: std::collections::HashSet::new(),
        related_via_entities: None,
        related_via_neighbors: None,
        related_via_co_retrieval: None,
    })
}

/// The ids of `hits` a mute in force covers (card #1485): global mutes,
/// and those of the search's project.
fn muted_hits(
    store: &Store<'_>,
    input: &MemorySearchInput,
    hits: &[MemorySearchResult],
) -> Result<std::collections::HashSet<String>> {
    if hits.is_empty() {
        return Ok(std::collections::HashSet::new());
    }
    let mutes = crate::mute::MuteSet::load(store, input.scope.project.as_deref(), None)?;
    Ok(hits
        .iter()
        .filter(|r| mutes.covers(&r.memory))
        .map(|r| r.memory.id.clone())
        .collect())
}

/// The ranked hits less any dead end already shown as a warning (card
/// #1484). The warned ids are left out of both lanes, before `limit`, the
/// recency slots (card #568) and the token budget apply, so the remaining
/// matches fill the page and the envelope counts only what is returned.
fn hits_without_warned(
    store: &Store<'_>,
    input: &MemorySearchInput,
    embedder: Option<&dyn crate::embedder::Embedder>,
    warnings: &[crate::dead_ends::Warning],
    time_buckets: crate::time_buckets::Mode,
) -> Result<crate::retrieval::TrimOutcome> {
    let warned: std::collections::HashSet<&str> = warnings.iter().map(|w| w.id.as_str()).collect();
    let skip = |m: &Memory| warned.contains(m.id.as_str());
    let deadline = crate::retrieval::Deadline::from_env();
    search_ranked(store, input, embedder, deadline, &skip, time_buckets)
}

/// A search's dead-end warnings and the tokens they spend.
struct SearchWarnings {
    warnings: Vec<crate::dead_ends::Warning>,
    omitted: usize,
    tokens: usize,
}

/// The dead ends a search's query repeats (card #1484, D116-D117): at most
/// [`crate::dead_ends::SEARCH_LIMIT`], within a quarter of the token budget
/// (none dropped when it is unlimited). A listing (empty query) has none.
fn search_warnings(store: &Store<'_>, input: &MemorySearchInput) -> Result<SearchWarnings> {
    let query = input.query.trim();
    if query.is_empty() {
        return Ok(SearchWarnings {
            warnings: Vec::new(),
            omitted: 0,
            tokens: 0,
        });
    }
    let request = crate::dead_ends::Request {
        query: Some(query),
        project: input.scope.project.as_deref(),
        include_sensitive: input.include_sensitive,
    };
    let found = crate::dead_ends::find(
        store,
        &request,
        crate::dead_ends::SEARCH_LIMIT,
        Utc::now(),
        &|_| true,
    )?;
    let reserve = input.token_budget / 4;
    let mut kept = Vec::new();
    let mut tokens = 0;
    let mut omitted = found.omitted;
    for warning in found.warnings {
        let cost = crate::retrieval::estimated_content_tokens(
            &serde_json::to_string(&warning).unwrap_or_default(),
        );
        if input.token_budget > 0 && tokens + cost > reserve {
            omitted += 1;
            continue;
        }
        tokens += cost;
        kept.push(warning);
    }
    Ok(SearchWarnings {
        warnings: kept,
        omitted,
        tokens,
    })
}

/// A page of memories awaiting extraction, newest first.
///
/// The read half of the annotation loop: `remind_me_annotate` writes triples
/// and mentions, and this is what tells a caller which memories still need
/// them. Without it, annotation could only be applied to memories the caller
/// already happened to know about.
pub fn unannotated_batch(
    store: &Store<'_>,
    input: &ExtractBatchInput,
) -> Result<ExtractBatchResult> {
    let batch_size = input.batch_size.clamp(EXTRACT_BATCH_MIN, EXTRACT_BATCH_MAX);
    let (total_unannotated, memories) = Memories::new(store).unannotated_page(batch_size)?;

    Ok(ExtractBatchResult {
        memories,
        total_unannotated,
    })
}

/// Merge two keyword lists ranked by different indexes into one, best first,
/// cut to `limit`. Their bm25 values come from different corpus statistics and
/// do not compare, so the merge goes by rank: the `n`th of each list sit side
/// by side, `primary`'s first. A `secondary` hit takes the bm25 of `primary`'s
/// hit at its rank (or `primary`'s worst, or its own when `primary` is empty),
/// so the merged list's scores stay in one scale and in order.
fn interleave_by_rank(
    primary: Vec<(Memory, f64)>,
    secondary: Vec<(Memory, f64)>,
    limit: usize,
) -> Vec<(Memory, f64)> {
    let best_first = |mut hits: Vec<(Memory, f64)>| {
        hits.sort_by(|(a, x), (b, y)| x.total_cmp(y).then_with(|| a.id.cmp(&b.id)));
        hits
    };
    let primary = best_first(primary);
    let secondary = best_first(secondary);
    let scale: Vec<f64> = primary.iter().map(|(_, score)| *score).collect();
    let mut merged = Vec::with_capacity(primary.len() + secondary.len());
    let mut primary = primary.into_iter();
    let mut secondary = secondary.into_iter().enumerate();
    loop {
        let first = primary.next();
        let second = secondary.next().map(|(rank, (memory, own))| {
            let score = scale.get(rank).or(scale.last()).copied().unwrap_or(own);
            (memory, score)
        });
        if first.is_none() && second.is_none() {
            break;
        }
        merged.extend(first);
        merged.extend(second);
    }
    merged.truncate(limit);
    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::memories::NewMemory;

    fn put(store: &Store<'_>, id: &str, content: &str, days: i64, hot: bool) {
        let when = (Utc::now() - chrono::Duration::days(days)).to_rfc3339();
        let repo = Memories::new(store);
        repo.insert(&NewMemory::new(id, content, &when)).unwrap();
        if hot {
            repo.record_access(id, &Utc::now().to_rfc3339(), 30, 3.0, "active")
                .unwrap();
        }
    }

    fn warning(id: &str) -> crate::dead_ends::Warning {
        crate::dead_ends::Warning {
            id: id.into(),
            tried: "x".into(),
            why_failed: "y".into(),
            cost: None,
            project: None,
            created_at: Utc::now().to_rfc3339(),
            score: 1.0,
        }
    }

    fn hit(id: &str, score: f64) -> (Memory, f64) {
        let row = crate::db::memories::NewMemory::new(id, "text", "2026-12-04T00:00:00Z");
        let memory = crate::db::memory_row::MemoryRow::from_new(&row).to_memory();
        (memory, score)
    }

    fn ids_and_scores(hits: &[(Memory, f64)]) -> Vec<(&str, f64)> {
        hits.iter().map(|(m, s)| (m.id.as_str(), *s)).collect()
    }

    #[test]
    fn interleaving_merges_by_rank_not_by_incomparable_bm25() {
        // The dialog index's tiny corpus scores near zero; by bm25 alone every
        // fact would outrank every dialog.
        let facts = vec![hit("f1", -3.71), hit("f2", -3.71), hit("f3", -2.0)];
        let dialogs = vec![hit("d1", -0.000002), hit("d2", -0.000001)];
        let merged = interleave_by_rank(facts, dialogs, 4);
        assert_eq!(
            ids_and_scores(&merged),
            [("f1", -3.71), ("d1", -3.71), ("f2", -3.71), ("d2", -3.71)]
        );
    }

    #[test]
    fn interleaving_a_longer_or_lone_secondary_keeps_one_scale() {
        let merged = interleave_by_rank(
            vec![hit("f1", -5.0)],
            vec![hit("d1", -0.1), hit("d2", -0.05)],
            10,
        );
        assert_eq!(
            ids_and_scores(&merged),
            [("f1", -5.0), ("d1", -5.0), ("d2", -5.0)]
        );
        let alone = interleave_by_rank(Vec::new(), vec![hit("d2", -0.05), hit("d1", -0.1)], 10);
        assert_eq!(ids_and_scores(&alone), [("d1", -0.1), ("d2", -0.05)]);
        assert!(interleave_by_rank(Vec::new(), Vec::new(), 10).is_empty());
    }

    #[test]
    fn a_warned_hit_leaves_its_recency_slot_to_the_next_fresh_one() {
        // Card #568 x #1484: the warned fresh hit is the newest bucket's best,
        // so dropping it after the cut used to lose that bucket.
        let db = crate::db::Database::open_in_memory().unwrap();
        let store = db.store();
        for n in 0..3 {
            put(
                &store,
                &format!("old{n}"),
                "kestrel kestrel nest survey",
                20,
                true,
            );
        }
        put(&store, "warned", "kestrel kestrel", 1, false);
        put(
            &store,
            "fresh2",
            "kestrel nest survey notes from the hide",
            1,
            false,
        );
        put(
            &store,
            "week",
            "kestrel nest survey notes from the hide",
            5,
            false,
        );
        let input = MemorySearchInput {
            query: "kestrel".into(),
            limit: 3,
            ..Default::default()
        };

        let outcome = hits_without_warned(
            &store,
            &input,
            None,
            &[warning("warned")],
            crate::time_buckets::Mode::Recency,
        )
        .unwrap();

        let ids: Vec<&str> = outcome
            .results
            .iter()
            .map(|r| r.memory.id.as_str())
            .collect();
        assert_eq!(ids.len(), 3, "{ids:?}");
        assert!(!ids.contains(&"warned"), "{ids:?}");
        assert!(ids.contains(&"fresh2"), "{ids:?}");
    }

    #[test]
    fn recency_reaches_past_the_rerank_pool_when_limit_fills_it() {
        // Codex on #446: with limit >= the rerank pool (20), the pool cut left
        // exactly `limit` rows, so no missing bucket could be lifted.
        let db = crate::db::Database::open_in_memory().unwrap();
        let store = db.store();
        let limit = crate::reranker::pool_size(1);
        for n in 0..limit {
            put(
                &store,
                &format!("old{n:02}"),
                "kestrel kestrel nest survey",
                20,
                true,
            );
        }
        put(
            &store,
            "fresh",
            "kestrel nest survey notes from the hide",
            1,
            false,
        );
        let input = MemorySearchInput {
            query: "kestrel".into(),
            limit,
            ..Default::default()
        };
        let ids = |mode| -> Vec<String> {
            let deadline = crate::retrieval::Deadline::from_env();
            search_ranked(&store, &input, None, deadline, &|_| false, mode)
                .unwrap()
                .results
                .into_iter()
                .map(|r| r.memory.id)
                .collect()
        };

        let off = ids(crate::time_buckets::Mode::Off);
        let recency = ids(crate::time_buckets::Mode::Recency);

        assert!(!off.iter().any(|id| id == "fresh"), "{off:?}");
        assert_eq!(recency.len(), limit, "{recency:?}");
        assert!(recency.iter().any(|id| id == "fresh"), "{recency:?}");
    }
}
