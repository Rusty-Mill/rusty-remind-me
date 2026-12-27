//! The store operations the CLI asks of the daemon.
//!
//! The daemon speaks the node's own operations, not SQL (ADR-0023 §2): MCP
//! clients send MCP tool calls, and the CLI sends these. Each one is a store
//! call the CLI used to make directly; its result travels back as the same
//! typed value, so the CLI renders it exactly as before.
//!
//! [`execute`] is also what the CLI runs in-process, so both paths share one
//! implementation and one serialization round trip.

use crate::db::{Database, Store};
use crate::models::{EntityInput, MemoryAddInput, MemoryListInput, MemorySearchInput};
use crate::{
    claude_export, db::queries, entity, entity_duplicates, session_ops, stats, wiki, wiki_import,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    /// Complete durable inventory, with optional supplemental ranked retrieval.
    ImpactExport {
        query: Option<String>,
    },
    /// Dry-run normalise plan; see [`crate::decisions_backfill`]. Writes nothing.
    DecisionsNormalizePlan {
        project: Option<String>,
        /// Project folds (`--fold FROM=TO`, pack D83); absent from older
        /// clients, which then plan none.
        #[serde(default)]
        folds: Vec<crate::decisions_backfill::Fold>,
    },
    /// Carry out the normalise plan's `respell`, `retype` and `add_ref`
    /// rows, re-planned at apply time; see
    /// [`crate::decisions_backfill::apply_normalize_with`]. The only decisions op
    /// that writes besides `DecisionsImportApply`. It needs no authorization
    /// beyond the daemon token every
    /// op presents, as `Add`, `Resolve` and `TopicsApply` do. Claim rows
    /// are skipped, as every generic edit refuses them.
    DecisionsNormalizeApply {
        project: Option<String>,
        /// As on [`Op::DecisionsNormalizePlan`].
        #[serde(default)]
        folds: Vec<crate::decisions_backfill::Fold>,
    },
    /// Dry-run import plan for one `DECISIONS.md`, sent as text so the
    /// daemon never reads the client's paths. Writes nothing.
    DecisionsImportPlan {
        project: String,
        source: String,
        text: String,
        #[serde(default)]
        refs: crate::decisions_backfill::RefOptions,
    },
    /// Add the import plan's `new` entries as decisions and carry out the
    /// supersedes links the file states, re-planned at apply time; see
    /// [`crate::decisions_backfill::apply_import`]. Never overwrites a
    /// stored decision. Authorized as `DecisionsNormalizeApply` is.
    DecisionsImportApply {
        project: String,
        source: String,
        text: String,
        #[serde(default)]
        refs: crate::decisions_backfill::RefOptions,
    },
    /// How the stored project names stand against Mill Board's list, as
    /// `{markdown, report}`; see [`crate::project_reconcile`]. Against
    /// `board` when given (fetched by the caller, so a dry run need not turn
    /// the list on), else the list in force. Writes nothing.
    ProjectsReconcile {
        #[serde(default)]
        board: Option<crate::board_projects::BoardList>,
    },
    /// Plan, or with `apply` write, the import of a directory's ADR files
    /// (sent as text) as decisions; see [`crate::adr_log::import`]. Never
    /// overwrites a stored ADR; writes nothing when it reports a problem.
    AdrImport {
        project: String,
        repo: String,
        dir: String,
        files: Vec<crate::adr_log::AdrFile>,
        apply: bool,
    },
    /// One project's decisions as a markdown log; see [`crate::decisions_log`].
    DecisionsLog {
        project: String,
        include_superseded: bool,
        /// Which view; `decisions` for a client that names none.
        #[serde(default)]
        template: crate::decisions_log::Template,
        /// Keep or drop rows by tag or ref prefix (D1155).
        #[serde(default)]
        filter: Option<crate::export_filter::ExportFilter>,
    },
    Search {
        input: MemorySearchInput,
    },
    Add {
        input: MemoryAddInput,
    },
    List {
        input: MemoryListInput,
    },
    Get {
        id: String,
    },
    UpsertEntity {
        input: EntityInput,
    },
    /// Likely duplicate entities; see [`crate::entity_duplicates`].
    EntityDuplicates,
    WikiWrite {
        slug: String,
        title: String,
        content: String,
    },
    WikiRead {
        slug: String,
    },
    /// `dir` must be absolute: the daemon's working directory is not the
    /// client's.
    WikiImport {
        dir: PathBuf,
    },
    /// Compile pending memories into wiki pages with the configured local
    /// model; see [`crate::wiki_compile`].
    WikiAutoCompile {
        max_batches: usize,
        allow_shrink: bool,
    },
    /// Start, drop or (with `dry_run`) count the compile's recent lane; see
    /// [`crate::wiki_lane::set_since`].
    WikiCompileSince {
        since: String,
        dry_run: bool,
    },
    /// Distil pending clipped pages into `research` memories with the
    /// configured local model; see [`crate::research_distill`]. Takes the
    /// database, like [`Op::WikiAutoCompile`].
    ResearchDistill {
        limit: usize,
        dry_run: bool,
    },
    /// Close a decision or action item; see [`crate::resolve`].
    Resolve {
        memory_id: String,
        outcome: String,
        note: Option<String>,
    },
    /// Record a decision's follow-up review; see [`crate::review`].
    Review {
        memory_id: String,
        outcome: String,
        note: Option<String>,
    },
    Stats,
    /// Mute an entity, topic or tag; see [`crate::mute`].
    Mute {
        target: String,
        value: String,
        project: Option<String>,
    },
    /// Release a quarantined memory ([`crate::quarantine`]); the caller's
    /// session must be a person's.
    QuarantineRelease {
        id: String,
    },
    /// The held decision and question candidates ([`crate::candidates`]).
    CandidatesList,
    /// Keep a held candidate and number it; the caller's session must be a
    /// person's.
    CandidateKeep {
        id: String,
        source: String,
    },
    /// Drop a held candidate; the caller's session must be a person's.
    CandidateDrop {
        id: String,
        reason: Option<String>,
    },
    /// Turn a mute off, keeping its record.
    Unmute {
        target: String,
        value: String,
        project: Option<String>,
    },
    /// Every mute record, on or off.
    Mutes,
    /// Check the dialog store against `memories`; see
    /// [`crate::dialog_reconcile`]. `full` re-hashes every blob.
    DialogsCheck {
        full: bool,
    },
    /// The newest and oldest dialog and the row count; see
    /// [`crate::dialog_status`].
    DialogsStatus,
    /// Catch up the dialog keyword index, or with `full` rebuild it; see
    /// [`crate::dialog_index`].
    DialogsReindex {
        full: bool,
    },
    /// Rebuild every dialog into a scratch store and compare; see
    /// [`crate::dialog_rebuild`]. `scratch` absolute, or `None` for the
    /// default beside the database.
    DialogsRebuildCheck {
        scratch: Option<PathBuf>,
        keep: bool,
    },
    /// Compare dialog keyword hits on both read paths; see
    /// [`crate::dialog_parity`]. Read only.
    DialogsParity {
        queries: Vec<String>,
        limit: usize,
    },
    /// Dry run of the dialog backfill; see [`crate::dialog_backfill`].
    /// `export_dir` absolute: original chat exports for files with no
    /// archive.
    DialogsBackfill {
        #[serde(default)]
        export_dir: Option<PathBuf>,
    },
    /// Apply the dialog backfill (D168); see [`crate::dialog_apply`].
    /// Refused unless the recomputed plan's `append_digest` is the one
    /// given and it has no findings.
    DialogsBackfillApply {
        append_digest: String,
        #[serde(default)]
        export_dir: Option<PathBuf>,
    },
    /// Dry run of the S2 strip; see [`crate::dialog_strip`].
    DialogsStrip,
    /// Apply the S2 strip (D219, D225). Refused unless in primary, with no
    /// refusals, and the recomputed `strip_digest` is the one given.
    DialogsStripApply {
        strip_digest: String,
    },
    /// Write stubs' text back from the store; with `apply` unset, count.
    DialogsRestoreBodies {
        #[serde(default)]
        apply: bool,
    },
    /// The session subcommands (`crate::session_ops`). Paths are absolute.
    SessionStart {
        session_id: String,
        cwd: PathBuf,
        client: Option<String>,
    },
    SessionEnd {
        session_id: String,
        cwd: PathBuf,
        reason: Option<String>,
    },
    CaptureTranscript {
        path: PathBuf,
        session_id: String,
        cwd: Option<PathBuf>,
        reason: Option<String>,
    },
    /// `capture-transcript --format messages`: the transcript as a JSON
    /// list of `{role, text}` (ADR-0028 §5), not a path.
    CaptureMessages {
        messages: String,
        session_id: String,
        cwd: Option<PathBuf>,
        reason: Option<String>,
    },
    ImportSessions {
        dir: PathBuf,
        /// `None` reads Claude Code and Codex logs, each as it says it is.
        #[serde(default)]
        format: Option<crate::session_import::SessionFormat>,
    },
    /// A claude.ai data export: its `conversations.json` or the unzipped
    /// folder holding it (card #1652).
    ImportClaudeExport {
        path: PathBuf,
    },
    Context {
        cwd: Option<PathBuf>,
        project: Option<String>,
        branch: Option<String>,
        prompt: Option<String>,
        budget: usize,
        #[serde(default)]
        hits_only: bool,
    },
    SessionTimeline {
        session_id: String,
    },
    /// A project brief; see [`crate::context_brief`].
    Brief {
        project: String,
        since: Option<String>,
        budget: usize,
    },
    /// Cluster refined memories into a seed run; see [`crate::topic_seed`].
    TopicsSeed,
    /// Name a seed run's nodes with the configured local model. Takes the
    /// database, like [`Op::WikiAutoCompile`].
    TopicsName {
        run: String,
        max_nodes: usize,
    },
    /// Write a named seed run's topics and memberships, or show the plan.
    TopicsApply {
        run: String,
        dry_run: bool,
    },
    /// Rebuild topic centroids and assign every unplaced memory; see
    /// [`crate::topic_assign`].
    TopicsAssign,
    /// The rebalance check; see [`crate::topic_curate::report`].
    TopicsReport,
    /// Split leaves over the split size; `apply` writes, else only the plan.
    /// See [`crate::topic_rebalance`].
    TopicsRebalance {
        apply: bool,
    },
    /// A tree change; see [`crate::topic_curate`].
    TopicsCurate {
        action: TopicAction,
        because: String,
    },
    /// Measure hierarchical routing against flat search; see
    /// [`crate::routing`]. Takes the database: the queries are embedded with
    /// no store handle held.
    RoutingEval {
        request: crate::routing::EvalRequest,
    },
    /// The daemon's own state. Answered by the daemon, not [`execute`].
    Status,
    /// Stop the daemon. Answered by the daemon, not [`execute`].
    Shutdown,
}

/// The answer to one [`Op`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpReply {
    Ok(Value),
    Err(String),
}

impl OpReply {
    /// The result as `T`, or the operation's error.
    pub fn into_result<T: DeserializeOwned>(self) -> Result<T, String> {
        match self {
            OpReply::Ok(value) => serde_json::from_value(value).map_err(|e| e.to_string()),
            OpReply::Err(message) => Err(message),
        }
    }
}

/// One change to the topic tree, by topic name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum TopicAction {
    Merge { from: String, into: String },
    Rename { from: String, to: String },
    Move { topic: String, parent: String },
    Retire { topic: String },
}

/// Whether `op` writes outside the main store, or only exists to.
fn writes_beyond_the_store(op: &Op) -> bool {
    matches!(
        op,
        Op::WikiWrite { .. }
            | Op::WikiImport { .. }
            | Op::WikiAutoCompile { .. }
            | Op::WikiCompileSince { dry_run: false, .. }
            | Op::ResearchDistill { dry_run: false, .. }
            | Op::TopicsName { .. }
            | Op::DialogsReindex { .. }
            | Op::DialogsBackfillApply { .. }
            | Op::DialogsStripApply { .. }
            | Op::DialogsRestoreBodies { apply: true }
    )
}

/// Run an operation against `db`. Every operation but four runs under one
/// store handle; [`Op::WikiAutoCompile`], [`Op::TopicsName`] and
/// [`Op::RoutingEval`] take the database, so the handle, which holds the
/// database lock, is not held while a model runs, and
/// [`Op::DialogsBackfill`] with an export folder reads that folder before
/// it takes the handle.
pub fn execute_on(db: &Database, op: &Op) -> OpReply {
    // Ops that write outside the main store (wiki files, the dialog files)
    // or spend a model on a write that cannot land: refused up front on a
    // read-only node, before any work starts.
    if db.store().is_read_only() && writes_beyond_the_store(op) {
        return OpReply::Err(crate::db::node_mode::refusal().to_string());
    }
    let result = match op {
        Op::WikiAutoCompile {
            max_batches,
            allow_shrink,
        } => {
            let options = crate::wiki_compile::AutoOptions {
                max_batches: *max_batches,
                allow_shrink: *allow_shrink,
                ..Default::default()
            };
            let wiki = crate::wiki_fs::Wiki::from_env();
            crate::wiki_llm::compile_with_configured_model(&wiki, db, &options)
                .and_then(|report| serde_json::to_value(report).map_err(|e| e.to_string()))
        }
        Op::ResearchDistill { limit, dry_run } => {
            crate::wiki_llm::distill_with_configured_model(db, *limit, *dry_run)
                .and_then(|report| serde_json::to_value(report).map_err(|e| e.to_string()))
        }
        Op::TopicsName { run, max_nodes } => {
            crate::wiki_llm::name_topics_with_configured_model(db, run, *max_nodes)
                .and_then(|report| serde_json::to_value(report).map_err(|e| e.to_string()))
        }
        Op::RoutingEval { request } => crate::routing::eval_on(db, request)
            .and_then(|outcome| serde_json::to_value(outcome).map_err(|e| e.to_string())),
        Op::DialogsBackfill {
            export_dir: Some(dir),
        } => backfill_with_exports(db, dir),
        Op::DialogsBackfillApply {
            append_digest,
            export_dir,
        } => backfill_apply(db, append_digest, export_dir.as_deref()),
        Op::DialogsStripApply { strip_digest } => crate::dialog_strip::apply(db, strip_digest)
            .map_err(|e| e.to_string())
            .and_then(|applied| serde_json::to_value(applied).map_err(|e| e.to_string())),
        Op::DialogsRestoreBodies { apply } => crate::dialog_strip::restore(db, *apply)
            .map_err(|e| e.to_string())
            .and_then(|done| serde_json::to_value(done).map_err(|e| e.to_string())),
        _ => return execute(&db.store(), op),
    };
    match result {
        Ok(value) => OpReply::Ok(value),
        Err(message) => OpReply::Err(message),
    }
}

/// Run a store operation against `store`.
pub fn execute(store: &Store<'_>, op: &Op) -> OpReply {
    match run(store, op) {
        Ok(value) => OpReply::Ok(value),
        Err(message) => OpReply::Err(message),
    }
}

fn run(store: &Store<'_>, op: &Op) -> Result<Value, String> {
    match op {
        Op::ImpactExport { query } => crate::export::impact_snapshot(store, query.as_deref()),
        Op::DecisionsNormalizePlan { project, folds } => {
            let folds = crate::decisions_backfill::Folds::new(folds.clone())?;
            to_value(
                crate::db::memories::Memories::new(store)
                    .all_live()
                    .map(|all| {
                        crate::decisions_backfill::plan_normalize_with(
                            &all,
                            project.as_deref(),
                            &folds,
                        )
                    }),
            )
        }
        Op::DecisionsNormalizeApply { project, folds } => {
            let folds = crate::decisions_backfill::Folds::new(folds.clone())?;
            to_value(crate::decisions_backfill::apply_normalize_with(
                store,
                project.as_deref(),
                &folds,
            ))
        }
        Op::DecisionsImportPlan {
            project,
            source,
            text,
            refs,
        } => to_value(
            crate::db::memories::Memories::new(store)
                .live_of_type("decision")
                .map(|all| {
                    let log = crate::decisions_backfill::parse_log_with(text, refs);
                    crate::decisions_backfill::plan_import(&log, project, source, &all)
                }),
        ),
        Op::DecisionsImportApply {
            project,
            source,
            text,
            refs,
        } => to_value(crate::decisions_backfill::apply_import(
            store,
            &crate::decisions_backfill::parse_log_with(text, refs),
            project,
            source,
        )),
        Op::AdrImport {
            project,
            repo,
            dir,
            files,
            apply,
        } => to_value(crate::adr_log::import(
            store, project, repo, dir, files, *apply,
        )),
        Op::ProjectsReconcile { board } => projects_reconcile(store, board.clone()),
        Op::DecisionsLog {
            project,
            include_superseded,
            template,
            filter,
        } => to_value(
            crate::decisions_log::export_template(
                store,
                *template,
                &crate::decisions_log::DecisionsQuery {
                    project: project.clone(),
                    include_superseded: *include_superseded,
                    filter: filter.clone(),
                },
            )
            .map(|log| log.markdown),
        ),
        Op::Search { input } => to_value(queries::search_memories(store, input)),
        Op::Add { input } => to_value(queries::add_memory(store, input.clone())),
        Op::List { input } => to_value(queries::list_memories(store, input)),
        Op::Get { id } => to_value(queries::read_memory_by_id(store, id)),
        Op::UpsertEntity { input } => to_value(
            crate::topic::refuse_topic_name(&input.name)
                .and_then(|()| entity::upsert_entity(store, input)),
        ),
        Op::EntityDuplicates => to_value(entity_duplicates::entity_duplicates(store)),
        Op::WikiWrite {
            slug,
            title,
            content,
        } => to_value(wiki::write_wiki_page(store, slug, title, content, "")),
        Op::WikiRead { slug } => to_value(wiki::get_wiki_page(store, slug)),
        Op::WikiCompileSince { since, dry_run } => {
            to_value(crate::wiki_lane::set_since(store, since, *dry_run))
        }
        Op::WikiImport { dir } => {
            let report =
                wiki_import::import_wiki_dir(store, dir, true).map_err(|e| e.to_string())?;
            serde_json::to_value(report).map_err(|e| e.to_string())
        }
        Op::WikiAutoCompile { .. } => {
            Err("a wiki auto compile needs the database: run it with execute_on".to_string())
        }
        Op::ResearchDistill { .. } => {
            Err("a research distill needs the database: run it with execute_on".to_string())
        }
        Op::Resolve {
            memory_id,
            outcome,
            note,
        } => to_value(crate::resolve::resolve_memory(
            store,
            memory_id,
            outcome,
            note.as_deref(),
        )),
        Op::Review {
            memory_id,
            outcome,
            note,
        } => to_value(crate::review::record_review(
            store,
            memory_id,
            outcome,
            note.as_deref(),
        )),
        Op::Stats => to_value(stats::collect(store)),
        Op::Mute {
            target,
            value,
            project,
        } => to_value(
            crate::mute::Target::parse(target)
                .and_then(|t| crate::mute::mute(store, t, value, project.as_deref())),
        ),
        Op::Unmute {
            target,
            value,
            project,
        } => to_value(
            crate::mute::Target::parse(target)
                .and_then(|t| crate::mute::unmute(store, t, value, project.as_deref())),
        ),
        Op::Mutes => to_value(crate::mute::list(store)),
        Op::QuarantineRelease { id } => to_value(crate::quarantine::release_memory(store, id)),
        Op::CandidatesList => to_value(crate::candidates::list_held(store)),
        Op::CandidateKeep { id, source } => to_value(crate::candidates::keep(store, id, source)),
        Op::CandidateDrop { id, reason } => to_value(crate::candidates::drop_candidate(
            store,
            id,
            reason.as_deref(),
        )),
        Op::DialogsCheck { full } => {
            let depth = if *full {
                crate::dialog_reconcile::Depth::Full
            } else {
                crate::dialog_reconcile::Depth::Quick
            };
            to_value(crate::dialog_reconcile::check(store, depth))
        }
        Op::DialogsStatus => to_value(crate::dialog_status::status(store)),
        Op::DialogsReindex { full } => to_value(crate::dialog_index::reindex(store, *full)),
        Op::DialogsBackfill { export_dir: None } => to_value(crate::dialog_backfill::plan(store)),
        Op::DialogsBackfill {
            export_dir: Some(_),
        } => Err("dialogs backfill with an export folder needs the database, not a store".into()),
        Op::DialogsBackfillApply { .. } => {
            Err("dialogs backfill --apply needs the database, not a store".into())
        }
        Op::DialogsStrip => to_value(crate::dialog_strip::plan(store)),
        Op::DialogsStripApply { .. } => {
            Err("dialogs strip --apply needs the database, not a store".into())
        }
        Op::DialogsRestoreBodies { .. } => {
            Err("dialogs restore-bodies needs the database, not a store".into())
        }
        Op::DialogsParity { queries, limit } => {
            to_value(crate::dialog_parity::probe(store, queries, *limit))
        }
        Op::DialogsRebuildCheck { scratch, keep } => to_value(crate::dialog_rebuild::check(
            store,
            scratch.as_deref(),
            *keep,
        )),
        Op::SessionStart {
            session_id,
            cwd,
            client,
        } => session_ops::session_start(store, session_id, cwd, client.as_deref())
            .map_err(|e| e.to_string()),
        Op::SessionEnd {
            session_id,
            cwd,
            reason,
        } => session_ops::session_end(store, session_id, cwd, reason.as_deref())
            .map_err(|e| e.to_string()),
        Op::CaptureTranscript {
            path,
            session_id,
            cwd,
            reason,
        } => session_ops::capture_transcript(
            store,
            path,
            session_id,
            cwd.as_deref(),
            reason.as_deref(),
        )
        .map_err(|e| e.to_string()),
        Op::CaptureMessages {
            messages,
            session_id,
            cwd,
            reason,
        } => session_ops::capture_messages(
            store,
            messages,
            session_id,
            cwd.as_deref(),
            reason.as_deref(),
        )
        .map_err(|e| e.to_string()),
        Op::ImportSessions { dir, format } => {
            session_ops::import_sessions(store, dir, *format).map_err(|e| e.to_string())
        }
        Op::ImportClaudeExport { path } => claude_export::import(store, path)
            .map_err(|e| e.to_string())
            .and_then(|report| serde_json::to_value(report).map_err(|e| e.to_string())),
        Op::Context {
            cwd,
            project,
            branch,
            prompt,
            budget,
            hits_only,
        } => session_ops::context(
            store,
            &session_ops::ContextArgs {
                cwd: cwd.as_deref(),
                project: project.as_deref(),
                branch: branch.as_deref(),
                prompt: prompt.as_deref(),
                budget: *budget,
                hits_only: *hits_only,
            },
        )
        .map_err(|e| e.to_string()),
        Op::Brief {
            project,
            since,
            budget,
        } => {
            session_ops::brief(store, project, since.as_deref(), *budget).map_err(|e| e.to_string())
        }
        Op::SessionTimeline { session_id } => {
            session_ops::session_timeline(store, session_id).map_err(|e| e.to_string())
        }
        Op::TopicsSeed => {
            crate::topic_seed::seed(store, &Default::default()).and_then(|snapshot| {
                serde_json::to_value(seed_summary(&snapshot)).map_err(|e| e.to_string())
            })
        }
        Op::TopicsName { .. } => {
            Err("naming topics needs the database: run it with execute_on".to_string())
        }
        Op::RoutingEval { .. } => {
            Err("routing eval needs the database: run it with execute_on".to_string())
        }
        Op::TopicsApply { run, dry_run } => crate::topic_seed::apply(store, run, "human", *dry_run)
            .and_then(|report| serde_json::to_value(report).map_err(|e| e.to_string())),
        Op::TopicsAssign => crate::topic_assign::assign_pending(store)
            .and_then(|report| serde_json::to_value(report).map_err(|e| e.to_string())),
        Op::TopicsReport => crate::topic_curate::report(store)
            .and_then(|report| serde_json::to_value(report).map_err(|e| e.to_string())),
        Op::TopicsRebalance { apply } => crate::topic_rebalance::rebalance(store, *apply)
            .and_then(|report| serde_json::to_value(report).map_err(|e| e.to_string())),
        Op::TopicsCurate { action, because } => {
            use crate::topic_curate as curate;
            match action {
                TopicAction::Merge { from, into } => curate::merge(store, from, into, because),
                TopicAction::Rename { from, to } => curate::rename(store, from, to, because),
                TopicAction::Move { topic, parent } => {
                    curate::move_to(store, topic, parent, because)
                }
                TopicAction::Retire { topic } => curate::retire(store, topic, because),
            }
            .and_then(|outcome| serde_json::to_value(outcome).map_err(|e| e.to_string()))
        }
        Op::Status | Op::Shutdown => Err("only a daemon answers status and shutdown".into()),
    }
}

/// A seed run without its member lists, which can be tens of thousands of
/// ids: the run id, the node count, and the size of each level.
fn seed_summary(snapshot: &crate::topic_seed::Snapshot) -> Value {
    let mut levels: std::collections::BTreeMap<usize, usize> = Default::default();
    for node in &snapshot.nodes {
        *levels.entry(node.depth).or_default() += 1;
    }
    serde_json::json!({
        "run": snapshot.run,
        "nodes": snapshot.nodes.len(),
        "memories": snapshot.nodes.iter().filter(|n| n.depth == 1).map(|n| n.size).sum::<usize>(),
        "nodes_per_level": levels,
    })
}

/// [`Op::ProjectsReconcile`]: refused until a board list is in force.
fn projects_reconcile(
    store: &Store<'_>,
    board: Option<crate::board_projects::BoardList>,
) -> Result<Value, String> {
    let board = board.or_else(|| crate::board_projects::in_force(store)).ok_or(
        "no Mill Board project list: set REMIND_ME_MILL_BOARD_URL and REMIND_ME_MILL_BOARD_TOKEN_FILE",
    )?;
    let report = crate::project_reconcile::report(store, &board).map_err(|e| e.to_string())?;
    Ok(serde_json::json!({
        "markdown": crate::project_reconcile::render(&report),
        "report": report,
    }))
}

fn to_value<T: Serialize>(result: crate::db::Result<T>) -> Result<Value, String> {
    let value = result.map_err(|e| e.to_string())?;
    serde_json::to_value(value).map_err(|e| e.to_string())
}

/// Refusal while another export-folder scan runs.
const EXPORT_SCAN_BUSY: &str =
    "dialogs backfill: another export-folder scan is running; retry when it ends";

/// The backfill dry run against original exports, one scan at a time in
/// the daemon (D154). The database lock is held only to read: the folder
/// is read and hashed before it, the split runs between two short holds.
fn backfill_with_exports(db: &Database, dir: &Path) -> Result<Value, String> {
    let planned = backfill_phased(db, dir, || {})?;
    serde_json::to_value(planned.into_report()).map_err(|e| e.to_string())
}

/// Plan again, as the dry run does, refuse unless it is the approved one,
/// then apply it (D168).
fn backfill_apply(db: &Database, digest: &str, dir: Option<&Path>) -> Result<Value, String> {
    let planned = match dir {
        Some(dir) => backfill_phased(db, dir, || {})?,
        None => crate::dialog_backfill::planned(&db.store()).map_err(|e| e.to_string())?,
    };
    let applied = crate::dialog_apply::apply(db, planned, digest).map_err(|e| e.to_string())?;
    serde_json::to_value(applied).map_err(|e| e.to_string())
}

/// The export-folder plan, calling `between` while the split runs with
/// no lock held: the seam a test pauses at.
fn backfill_phased(
    db: &Database,
    dir: &Path,
    between: impl FnOnce(),
) -> Result<crate::dialog_backfill::Planned, String> {
    use crate::dialog_backfill::{Finished, Snapshot, STALE};
    use crate::dialog_exports::{ExportFiles, Exports, Limits, ScanSlot};
    let _slot = ScanSlot::try_take().ok_or(EXPORT_SCAN_BUSY)?;
    let files = ExportFiles::read(dir, Limits::DEFAULT).map_err(|e| e.to_string())?;
    let snapshot = {
        let store = db.store();
        let exports = Exports::matched(&store, files).map_err(|e| e.to_string())?;
        Snapshot::take(&store, exports).map_err(|e| e.to_string())?
    };
    between();
    let splits = snapshot.split();
    let finished = snapshot
        .finish(&db.store(), &splits)
        .map_err(|e| e.to_string())?;
    match finished {
        Finished::Planned(planned) => Ok(*planned),
        Finished::Stale => Err(STALE.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Memory;
    use crate::Database;

    #[test]
    fn a_backfill_with_an_export_dir_reads_it_before_taking_the_store() {
        let db = Database::open_in_memory().unwrap();
        let dir = std::env::temp_dir().join(format!("rm-ops-exports-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let op = |export_dir: PathBuf| Op::DialogsBackfill {
            export_dir: Some(export_dir),
        };

        let report: crate::dialog_backfill::Report =
            execute_on(&db, &op(dir.clone())).into_result().unwrap();
        assert_eq!(report.export_dir.map(|c| c.files), Some(0));
        assert!(matches!(
            execute_on(&db, &op(dir.join("missing"))),
            OpReply::Err(_)
        ));
        assert!(matches!(
            execute(&db.store(), &op(dir.clone())),
            OpReply::Err(_)
        ));
        let held = crate::dialog_exports::ScanSlot::try_take().expect("slot free");
        let busy = execute_on(&db, &op(dir.clone())).into_result::<Value>();
        assert_eq!(
            busy,
            Err(EXPORT_SCAN_BUSY.to_string()),
            "one scan at a time"
        );
        drop(held);
        assert!(execute_on(&db, &op(dir.clone()))
            .into_result::<Value>()
            .is_ok());

        // Paused between the reads, another request still takes the store:
        // the split runs with no lock held. One test, as the scan slot is
        // process-wide.
        let now = "2026-11-28T00:00:00Z";
        crate::db::memories::Memories::new(&db.store())
            .insert(&crate::db::memories::NewMemory {
                category: crate::models::DIALOG_CATEGORY.into(),
                ..crate::db::memories::NewMemory::new("mem_pause", "before the pause", now)
            })
            .unwrap();
        let paused = |edit: bool| {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::scope(|scope| {
                backfill_phased(&db, &dir, || {
                    scope.spawn(|| {
                        let store = db.store();
                        let memories = crate::db::memories::Memories::new(&store);
                        let _ = memories.get_live("mem_pause");
                        if edit {
                            let edit = crate::db::memories::MemoryEdit {
                                content: Some("edited during the pause".into()),
                                ..crate::db::memories::MemoryEdit::at("2026-11-28T00:00:01Z")
                            };
                            memories.apply_edit("mem_pause", &edit).unwrap();
                        }
                        tx.send(()).unwrap();
                    });
                    rx.recv_timeout(std::time::Duration::from_secs(10))
                        .expect("a store request completed during the split");
                })
            })
        };
        assert!(paused(false).is_ok(), "a read leaves the snapshot current");
        assert_eq!(
            paused(true).err(),
            Some(crate::dialog_backfill::STALE.to_owned()),
            "an edit makes it stale: retry, no report"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_backfill_apply_needs_the_database_and_the_approved_digest() {
        let op: Op =
            serde_json::from_str(r#"{"op":"dialogs_backfill_apply","append_digest":"00"}"#)
                .unwrap();
        assert!(matches!(
            &op,
            Op::DialogsBackfillApply { append_digest, export_dir: None } if append_digest == "00"
        ));
        let db = Database::open_in_memory().unwrap();
        assert!(matches!(execute(&db.store(), &op), OpReply::Err(_)));
        let refused = execute_on(&db, &op).into_result::<Value>().unwrap_err();
        assert!(refused.contains("append_digest") && refused.contains("nothing was written"));
    }

    #[test]
    fn a_backfill_request_without_an_export_dir_still_parses() {
        let op: Op = serde_json::from_str(r#"{"op":"dialogs_backfill"}"#).unwrap();
        assert!(matches!(op, Op::DialogsBackfill { export_dir: None }));
    }

    fn add(store: &Store<'_>, content: &str) -> Memory {
        let input = MemoryAddInput {
            sensitive: false,
            content: content.into(),
            category: "note".into(),
            tags: vec![],
            source: "cli".into(),
            metadata: serde_json::json!({}),
            subject: None,
            predicate: None,
            object: None,
            entities: vec![],
            ..Default::default()
        };
        execute(store, &Op::Add { input }).into_result().unwrap()
    }

    #[test]
    fn ops_survive_the_wire_both_ways() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        let added = add(&store, "the wire keeps its shape");

        let op = Op::Get {
            id: added.id.clone(),
        };
        let op: Op = serde_json::from_str(&serde_json::to_string(&op).unwrap()).unwrap();
        let reply = execute(&store, &op);
        let reply: OpReply = serde_json::from_str(&serde_json::to_string(&reply).unwrap()).unwrap();
        let got: Option<Memory> = reply.into_result().unwrap();
        let got = got.expect("the memory");
        // Serialized identically, so the CLI prints the same bytes either way.
        assert_eq!(
            serde_json::to_string(&got).unwrap(),
            serde_json::to_string(&added).unwrap()
        );
    }

    #[test]
    fn resolve_answers_with_the_resolved_memory_or_an_error() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        let resolve = |id: &str, outcome: &str| {
            execute(
                &store,
                &Op::Resolve {
                    memory_id: id.into(),
                    outcome: outcome.into(),
                    note: None,
                },
            )
        };
        // A plain note tracks no outcome, so resolving it is refused.
        let note = add(&store, "just a note");
        assert!(matches!(resolve(&note.id, "done"), OpReply::Err(_)));
        let missing: Option<Memory> = resolve("mem_ghost", "done").into_result().unwrap();
        assert!(missing.is_none());

        let input = serde_json::from_value(serde_json::json!({
            "content": "ship it", "metadata": { "rationale": "r" }
        }))
        .unwrap();
        let decision = crate::db::queries::add_memory_with(
            &store,
            input,
            &crate::kinds::StructuredFields {
                memory_type: Some("decision".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let done: Option<Memory> = resolve(&decision.id, "done").into_result().unwrap();
        assert_eq!(done.unwrap().outcome.as_deref(), Some("done"));

        // Executed is not the same as held up: the review is its own call.
        let review = |id: &str, outcome: &str| {
            execute(
                &store,
                &Op::Review {
                    memory_id: id.into(),
                    outcome: outcome.into(),
                    note: Some("still right".into()),
                },
            )
        };
        assert!(decision.metadata["review"]["due"].is_string());
        let held: Option<Memory> = review(&decision.id, "held").into_result().unwrap();
        let held = held.unwrap();
        assert_eq!(held.metadata["review"]["outcome"], "held");
        assert_eq!(held.outcome.as_deref(), Some("done"));
        assert!(matches!(review(&note.id, "held"), OpReply::Err(_)));
        assert!(matches!(review(&decision.id, "fine"), OpReply::Err(_)));
    }

    #[test]
    fn a_missing_row_is_ok_none_and_control_ops_are_refused() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        let got: Option<Memory> = execute(&store, &Op::Get { id: "nope".into() })
            .into_result()
            .unwrap();
        assert!(got.is_none());
        assert!(matches!(execute(&store, &Op::Shutdown), OpReply::Err(_)));
    }
}
