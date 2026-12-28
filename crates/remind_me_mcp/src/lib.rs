// The `tools/list` response is one `json!` literal covering every tool, and
// `json!` expands recursively — so the limit is reached by the *number* of
// tools as well as by any one schema's nesting depth. Extracting a schema into
// its own function (see `annotate_input_schema`) fixes the depth case; nothing
// but a higher limit fixes the breadth case short of building the array as a
// `Vec<Value>` from several smaller literals. Raise this when it bites again,
// or do that restructuring — the literal is around thirty tools now, and the
// restructuring is the better answer once it is closer to sixty.
#![recursion_limit = "512"]

#[cfg(test)]
#[path = "../../remind_me_core/src/test_env.rs"]
mod test_env;

pub mod daemon_proxy;
pub mod references;
pub mod render;
pub mod surface;

/// What an MCP client is told about the server on `initialize`, over every
/// transport: when to reach for which tool. Kept short; it is paid for in every session.
pub const SERVER_INSTRUCTIONS: &str = "Long-term memory for the user. Search (remind_me_search) \
before answering anything about the user, their projects or past decisions. Call remind_me_add \
for each durable fact, decision or preference the user states, passing memory_type (a decision \
needs metadata.rationale) and confidence when known. Call remind_me_auto_capture at the end of \
any substantive conversation. Close decisions and action items with remind_me_resolve when they \
are done, abandoned or reverted, and with its `review` once a due decision held up or not.";

/// A tool error's text: a rejected input reads as such, anything else is
/// the store's failure, under `prefix`.
fn store_error_text(prefix: &str, e: &remind_me_core::db::StoreError) -> String {
    match e {
        remind_me_core::db::StoreError::Invalid(why) => format!("Invalid input: {why}"),
        other => format!("{prefix}: {other}"),
    }
}

/// `remind_me_entity_upsert`'s answer: the entity, plus `possible_duplicates`
/// when it likely names something already stored (card #65). The upsert has
/// committed by then, so a failed report is named in the answer as
/// `possible_duplicates_error` rather than turning a saved entity into an error.
fn upserted_entity_payload(store: &remind_me_core::db::Store<'_>, ent: &entity::Entity) -> Value {
    let mut payload = serde_json::to_value(ent).unwrap_or(json!({}));
    let Some(object) = payload.as_object_mut() else {
        return payload;
    };
    match entity_duplicates::possible_duplicates(store, ent) {
        Ok(found) if found.is_empty() => {}
        Ok(found) => {
            object.insert("possible_duplicates".into(), json!(found));
        }
        Err(e) => {
            object.insert("possible_duplicates_error".into(), json!(e.to_string()));
        }
    }
    payload
}

/// `remind_me_wiki_compile` with `since`: move or count the recent lane.
fn wiki_since(store: &remind_me_core::db::Store<'_>, args: &Value) -> Value {
    use remind_me_core::wiki_lane::{dry_run_of, set_since};
    let queue = args
        .get("since")
        .and_then(Value::as_str)
        .ok_or_else(|| "`since` must be YYYY-MM-DD or none".to_string())
        .and_then(|since| {
            dry_run_of(args.get("dry_run"))
                .and_then(|dry_run| set_since(store, since, dry_run))
                .map_err(|e| e.to_string())
        });
    match queue {
        Ok(queue) => json!({ "content": [{ "type": "text", "text": json!(queue).to_string() }] }),
        Err(why) => {
            json!({ "isError": true, "content": [{ "type": "text", "text": format!("Wiki compile error: {why}") }] })
        }
    }
}

/// `remind_me_entity_upsert`: create or update an entity, or preview, apply
/// or revert a person-confirmed merge (card #567). An error is the text the
/// caller sees.
fn entity_upsert(store: &remind_me_core::db::Store<'_>, args: Value) -> Result<Value, String> {
    use remind_me_core::entity_merge;
    use remind_me_core::models::{EntityUpsertAction, EntityUpsertInput};
    let input: EntityUpsertInput =
        serde_json::from_value(args).map_err(|e| format!("Invalid entity input: {e}"))?;
    let action = input
        .action()
        .map_err(|why| format!("Invalid input: {why}"))?;
    let entity_error = |e: remind_me_core::db::StoreError| store_error_text("Entity error", &e);
    match action {
        EntityUpsertAction::Upsert(ent_input) => {
            let ent = remind_me_core::topic::refuse_topic_name(&ent_input.name)
                .and_then(|()| entity::upsert_entity(store, ent_input))
                .map_err(entity_error)?;
            Ok(upserted_entity_payload(store, &ent))
        }
        EntityUpsertAction::Preview { from, into } => {
            serde_json::to_value(entity_merge::preview(store, from, into).map_err(entity_error)?)
                .map_err(|e| format!("Entity error: {e}"))
        }
        EntityUpsertAction::Merge { from, into } => {
            serde_json::to_value(entity_merge::merge(store, from, into).map_err(entity_error)?)
                .map_err(|e| format!("Entity error: {e}"))
        }
        EntityUpsertAction::Revert { record_id, from } => serde_json::to_value(
            entity_merge::revert(store, record_id, from).map_err(entity_error)?,
        )
        .map_err(|e| format!("Entity error: {e}")),
    }
}

/// Most ids one `remind_me_get` call fetches (card #51): enough for a page of
/// search hits, small enough that a stray call cannot dump the store.
const GET_IDS_MAX: usize = 20;

/// `remind_me_get` with `memory_ids`: every memory found, plus the ids that
/// were not, so one stale id does not fail the whole fetch.
/// `links` and `linked_from` on a fetched memory: only ends the caller may
/// read (record links, card #1910). A store that cannot read them (a snapshot
/// from before links) leaves the fields off rather than failing the get.
fn with_links(store: &remind_me_core::db::Store<'_>, value: &mut Value, id: &str) {
    let gate = remind_me_core::link_view::Gate::default();
    if let Ok(view) = remind_me_core::link_view::view(store, id, &gate) {
        value["links"] = json!(view.links);
        value["linked_from"] = json!(view.linked_from);
    }
}

fn get_memories(store: &remind_me_core::db::Store<'_>, raw: &Value) -> Value {
    let ids: Option<Vec<&str>> = raw
        .as_array()
        .map(|items| items.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
        .unwrap_or(None);
    let ids = match ids {
        Some(ids) if !ids.is_empty() && ids.len() <= GET_IDS_MAX => ids,
        _ => {
            return json!({ "isError": true, "content": [{ "type": "text", "text": format!(
                "Invalid input: memory_ids must be an array of 1 to {GET_IDS_MAX} id strings"
            ) }] })
        }
    };
    let mut memories = Vec::new();
    let mut missing = Vec::new();
    for id in ids {
        match queries::read_memory_by_id(store, id) {
            Ok(Some(mem)) => match references::memory_json(store, &mem) {
                Ok(mut value) => {
                    value["version"] = json!(queries::version_of(store, &mem)
                        .unwrap_or_else(|_| remind_me_core::version::of_memory(&mem)));
                    with_links(store, &mut value, &mem.id);
                    memories.push(value);
                }
                Err(e) => {
                    return json!({ "isError": true, "content": [{ "type": "text", "text": format!("Error: {e}") }] })
                }
            },
            Ok(None) => missing.push(id),
            Err(e) => {
                return json!({ "isError": true, "content": [{ "type": "text", "text": format!("Error: {e}") }] })
            }
        }
    }
    let payload = json!({ "memories": memories, "missing": missing });
    json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&payload).unwrap_or_default() }] })
}

/// The response format a call asked for, defaulting to **JSON** (#206).
///
/// Read from the raw arguments rather than added as a field to twelve separate
/// input models — four of those tools have no input model at all, so there is
/// nowhere to put it, and the remaining eight would each need a bespoke
/// `#[serde(default)]` that disagreed with `ResponseFormat`'s own crate-wide
/// Markdown default.
///
/// JSON is the default because JSON is what these twelve already returned.
/// Every existing caller keeps working and Markdown is purely additive; the
/// reference's own default is Markdown, so the *defaults* still differ, but
/// flipping this would break every current caller in order to imitate a
/// limitation.
///
/// Anything unrecognised falls through to JSON rather than erroring: an
/// unknown format is a caller mistake that should still return their data,
/// not a failed call.
///
/// Tools that already carry `response_format` in their own input model —
/// `remind_me_history`, `remind_me_list`, `remind_me_search` — keep parsing it
/// there, with their existing defaults. This value is only consulted by arms
/// that had no choice before.
/// Selects the fallback format for the tools that have no reference-mandated
/// one. `json` (the default) or `markdown`.
pub const DEFAULT_FORMAT_ENV: &str = "REMIND_ME_DEFAULT_RESPONSE_FORMAT";

fn requested_format(args: &serde_json::Value) -> ResponseFormat {
    format_or(args, configured_default_format())
}

/// The configured fallback for the [`requested_format`] population.
///
/// The client registry's `format` for the resolved caller wins (ADR-0028 §2,
/// per caller), then [`DEFAULT_FORMAT_ENV`].
fn configured_default_format() -> ResponseFormat {
    if let Some(format) = remind_me_core::clients::current_entry().and_then(|e| e.format) {
        return format;
    }
    // Per session: on the daemon, each client keeps its own default.
    default_format_from(remind_me_core::daemon::session::var(DEFAULT_FORMAT_ENV).as_deref())
}

/// [`configured_default_format`] with the raw variable injected.
///
/// Separate so the parsing can be tested without `set_var`, which is
/// process-global and races every other test in the binary.
///
/// # Why this moves twelve tools and not sixty-three
///
/// After #224 this port matches the reference's default for every tool that
/// mirrors a reference input model — Markdown for `search`, `list`,
/// `wiki_list`, `stats`, `history`, `digest` and `list_reminders`, JSON for
/// `vitality_report`. Those defaults are *fixed by the reference* and this
/// variable deliberately does not touch them: making `vitality_report` render
/// Markdown because someone asked for "markdown defaults" would move the port
/// away from the reference, which is the opposite of the point.
///
/// What remains is the twelve tools from #211, for which the reference has no
/// `response_format` at all — it returns Markdown and offers no JSON. The port
/// added the parameter as a pure addition and defaulted it to JSON so existing
/// callers were unaffected (#206). That choice is right for this port's own
/// callers and wrong for anyone substituting this binary into a client
/// configured against `remind_me`, and one default cannot serve both.
///
/// So: unset leaves every byte as it is today; `markdown` makes those twelve
/// match the reference, which is the last thing standing between this and a
/// drop-in MCP server (#226).
fn default_format_from(raw: Option<&str>) -> ResponseFormat {
    match raw.map(str::trim) {
        // Case-insensitive because this arrives from a shell or a JSON config
        // by hand, where `Markdown` is at least as likely as `markdown`.
        Some(v) if v.eq_ignore_ascii_case("markdown") => ResponseFormat::Markdown,
        // Everything else -- unset, blank, `json`, or a typo -- is JSON. A
        // misspelled value silently selecting Markdown would be a worse
        // failure than one silently selecting the documented default.
        _ => ResponseFormat::Json,
    }
}

/// Read `response_format` from raw arguments, falling back to `default`.
///
/// The fallback is a parameter rather than a constant because the right default
/// is per-tool, not global (#224). Two populations, and they disagree for good
/// reasons:
///
/// - Tools that mirror a reference model take **that model's** default. The
///   reference sets MARKDOWN on seven of its eight `response_format` fields and
///   JSON on `VitalityReportInput`; matching per-tool is what makes an MCP
///   client configured against `remind_me` behave the same way here.
/// - The twelve tools from #211 take **JSON**, via [`requested_format`]. The
///   reference has no `response_format` field for those at all — it returns
///   Markdown and offers no JSON — so the parameter is a pure addition here and
///   JSON keeps every existing caller of this port unaffected (#206).
///
/// An unrecognised value falls through to `default` rather than erroring, which
/// is what `requested_format` has always done for unknown strings.
fn format_or(args: &serde_json::Value, default: ResponseFormat) -> ResponseFormat {
    match args.get("response_format").and_then(|v| v.as_str()) {
        Some("markdown") => ResponseFormat::Markdown,
        Some("json") => ResponseFormat::Json,
        _ => default,
    }
}

use remind_me_core::db::StoreError;
use remind_me_core::kinds::StructuredFields;
use remind_me_core::link_args::LinkArgs;
use remind_me_core::{
    backup, capture, consolidation::consolidate, context_brief, contradictions, db::queries,
    dbs_import, digest, duplicates, entity, entity_duplicates, export, history, importer,
    mempalace_import, normalize, recalibrate, saved_searches, stats, status, undo_import, updater,
    vectors, vitality, watcher, webhook::Webhook, wiki, wiki_fs::Wiki, wiki_import, AnnotateInput,
    AnswerPinnedInput, AutoCaptureInput, BriefInput, BulkImportDirInput, ChatImportInput,
    ConsolidateInput, ContradictionCandidatesInput, Database, DbsImportInput, DecomposeBatchInput,
    DecomposeInput, DigestInput, EntityLookupInput, EntityTraverseInput, ExportInput,
    ExtractBatchInput, FeedbackInput, HistoryInput, ListRemindersInput, MemoryAddInput,
    MemoryListInput, MemorySearchInput, MemoryStatsInput, MemoryUpdateInput, MempalaceImportInput,
    NormalizeApplyInput, NormalizeBatchInput, RecalibrateCandidatesInput, ReclassifyBatchInput,
    ReclassifyInput, ResponseFormat, RevertInput, SaveSearchInput, SavedMemory,
    SavedSearchNameInput, SearchDetail, SetReminderInput, UndoImportInput, UpdateOutcome,
    WikiDeleteOutcome, ANNOTATE_BATCH_MAX, ANNOTATE_BATCH_MIN, CONSOLIDATE_LIMIT_MAX,
    CONSOLIDATE_LIMIT_MIN, CONSOLIDATE_SIMILARITY_MAX, CONSOLIDATE_SIMILARITY_MIN,
    CONTRADICTION_LIMIT_MAX, CONTRADICTION_LIMIT_MIN, DBS_IMPORT_LIMIT_MAX, DBS_IMPORT_LIMIT_MIN,
    DECOMPOSE_BATCH_MAX, DECOMPOSE_BATCH_MIN, DECOMPOSE_FACTS_MAX, DECOMPOSE_FACTS_MIN,
    ENTITY_LOOKUP_LIMIT_MAX, ENTITY_LOOKUP_LIMIT_MIN, EXTRACT_BATCH_MAX, EXTRACT_BATCH_MIN,
    EXTRACT_MODES, HISTORY_LIMIT_MAX, HISTORY_LIMIT_MIN, IMPORT_MAX_LENGTH_MAX,
    IMPORT_MAX_LENGTH_MIN, MEMPALACE_IMPORT_LIMIT_MAX, MEMPALACE_IMPORT_LIMIT_MIN,
    NORMALIZE_APPLY_MAX, NORMALIZE_APPLY_MIN, NORMALIZE_BATCH_MAX, NORMALIZE_BATCH_MIN,
    PIN_EVIDENCE_MAX, PROMOTION_LIMIT_DEFAULT, PROMOTION_LIMIT_MAX, PROMOTION_LIMIT_MIN,
    RECALIBRATE_LIMIT_MAX, RECALIBRATE_LIMIT_MIN, RECLASSIFY_BATCH_MAX, RECLASSIFY_BATCH_MIN,
    REMINDER_LIMIT_MAX, REMINDER_LIMIT_MIN, STALE_CANDIDATES_LIMIT_DEFAULT,
    STALE_CANDIDATES_LIMIT_MAX, STALE_CANDIDATES_LIMIT_MIN, UNDO_IMPORT_LIMIT_MAX,
    UNDO_IMPORT_LIMIT_MIN,
};
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::sync::Arc;

/// Input schema for `remind_me_annotate`.
///
/// Built here rather than inline in the `tools/list` literal: that literal is
/// one `json!` invocation covering every tool, and this schema's nesting depth
/// pushed the macro past its expansion recursion limit. Interpolating an
/// already-built `Value` costs no expansion depth. Any further deeply-nested
/// schema should be extracted the same way.
fn annotate_input_schema() -> Value {
    let entity = json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "kind": { "type": "string" },
            "aliases": { "type": "array", "items": { "type": "string" } }
        },
        "required": ["name"]
    });

    let annotation = json!({
        "type": "object",
        "properties": {
            "memory_id": { "type": "string" },
            "subject": { "type": "string" },
            "predicate": { "type": "string" },
            "object": { "type": "string" },
            "entities": { "type": "array", "items": entity }
        },
        "required": ["memory_id"]
    });

    json!({
        "type": "object",
        "properties": {
            "annotations": {
                "type": "array",
                "minItems": ANNOTATE_BATCH_MIN,
                "maxItems": ANNOTATE_BATCH_MAX,
                "items": annotation
            }
        },
        "required": ["annotations"]
    })
}

/// Input schema for `remind_me_normalize_apply`.
///
/// Extracted for the same reason as [`annotate_input_schema`] — nesting an
/// entity array inside an entry array inside the batch pushes the shared
/// `json!` literal past its expansion recursion limit.
fn normalize_apply_input_schema() -> Value {
    let entity = json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "kind": { "type": "string" },
            "aliases": { "type": "array", "items": { "type": "string" } }
        },
        "required": ["name"]
    });

    let entry = json!({
        "type": "object",
        "properties": {
            "memory_id": { "type": "string", "description": "The raw import being distilled" },
            "question": { "type": "string", "maxLength": 500 },
            "summary": { "type": "string", "maxLength": 10000 },
            "resolution": { "type": "string", "maxLength": 5000 },
            "refs": { "type": "array", "items": { "type": "string" }, "maxItems": 20 },
            "entities": { "type": "array", "items": entity, "maxItems": 20 }
        },
        "required": ["memory_id", "question", "summary"]
    });

    json!({
        "type": "object",
        "properties": {
            "normalizations": {
                "type": "array",
                "minItems": NORMALIZE_APPLY_MIN,
                "maxItems": NORMALIZE_APPLY_MAX,
                "items": entry
            }
        },
        "required": ["normalizations"]
    })
}

/// Input schema for `remind_me_decompose`.
///
/// Extracted for the same reason as [`annotate_input_schema`]: an entity array
/// nested inside a fact array inside the batch exceeds the shared `json!`
/// literal's expansion recursion limit.
fn decompose_input_schema() -> Value {
    let entity = json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "kind": { "type": "string" },
            "aliases": { "type": "array", "items": { "type": "string" } }
        },
        "required": ["name"]
    });

    let fact = json!({
        "type": "object",
        "properties": {
            "content": { "type": "string", "minLength": 1, "maxLength": 50000, "description": "One self-contained fact in a full sentence: who, what, when (an absolute date) and why" },
            "memory_type": { "type": "string", "description": "decision, preference, fact, insight, learning, blocker or action_item; defaults to unclassified" },
            "extra_tags": { "type": "array", "items": { "type": "string" }, "description": "Merged with the parent capture's tags" },
            "subject": { "type": "string", "maxLength": 200 },
            "predicate": { "type": "string", "maxLength": 200 },
            "object": { "type": "string", "maxLength": 500 },
            "entities": { "type": "array", "items": entity, "maxItems": 20 },
            "metadata": { "type": "object", "description": "basis: stated, inferred or pattern; premises: the memory ids an inferred (1+) or pattern (2+) fact rests on. A decision also needs rationale. occurred_at: when the event happened, RFC 3339 or {from, to}" }
        },
        "required": ["content"]
    });

    json!({
        "type": "object",
        "properties": {
            "capture_id": { "type": "string", "minLength": 1 },
            "capture_revision": { "type": "string", "description": "The capture_revision the decompose queue listed: the capture leaves the queue only up to it, so a session recaptured meanwhile is offered again" },
            "facts": {
                "type": "array",
                "minItems": DECOMPOSE_FACTS_MIN,
                "maxItems": DECOMPOSE_FACTS_MAX,
                "items": fact
            }
        },
        "required": ["capture_id", "facts"]
    })
}

/// Input schema shared by the two import tools.
///
/// `directory` takes a folder and a `recursive` flag; `file_path` takes one
/// file. Everything else is identical, so the shape is built once.
fn import_input_schema(directory: bool) -> Value {
    let mut properties = json!({
        "category": { "type": "string", "default": "chat_import", "description": "Category for imported memories. A document import replaces the chat default with 'document'." },
        "tags": { "type": "array", "items": { "type": "string" } },
        "extract_mode": {
            "type": "string",
            "enum": EXTRACT_MODES,
            "default": "assistant_messages",
            "description": "Which turns to keep from a chat export"
        },
        "max_length": { "type": "integer", "default": 10000, "minimum": IMPORT_MAX_LENGTH_MIN, "maximum": IMPORT_MAX_LENGTH_MAX, "description": "Characters per memory; longer content is chunked" },
        "kind": {
            "type": "string",
            // `obsidian` and `readwise` are reachable only by naming them.
            // `auto` deliberately never selects either: a Readwise export and
            // a chat export are both an unadorned `.json`, and guessing wrong
            // silently corrupts a working chat import.
            "enum": ["auto", "chat", "document", "obsidian", "readwise", "pdf", "image", "audio"],
            "default": "auto",
            "description": "auto/chat/document sniff by content; pdf, image (.png/.jpg/.jpeg, OCR) and audio (.mp3/.m4a/.wav/.ogg, transcription) are picked automatically from the extension and need the `pdf`, `ocr` and `audio` build features respectively; obsidian (.md, frontmatter + [[wikilinks]] + #tags) and readwise (.json export, one memory per highlight) must be named explicitly"
        }
    });
    let object = properties.as_object_mut().expect("just built an object");
    if directory {
        object.insert("directory".into(), json!({ "type": "string" }));
        object.insert(
            "recursive".into(),
            json!({ "type": "boolean", "default": true, "description": "Search subdirectories" }),
        );
    } else {
        object.insert("file_path".into(), json!({ "type": "string" }));
    }

    json!({
        "type": "object",
        "properties": properties,
        "required": [if directory { "directory" } else { "file_path" }]
    })
}

pub struct McpServer {
    /// Declared **before** `db`, and that ordering is load-bearing: Rust drops
    /// struct fields in declaration order, `Webhook`'s drop joins its serving
    /// thread, and that thread writes through the database. Listed after `db`
    /// it would still be sound — the thread holds its own `Arc` — but the
    /// connections would stay open until the thread noticed, which is the
    /// shutdown ordering `SE-07` exists to pin down.
    webhook: Webhook,
    db: Arc<Database>,
    wiki: Wiki,
}

/// `"name/version"` from an MCP `initialize`, or `None` if it said nothing
/// useful.
///
/// The version is appended when present because "which agent" and "which
/// build of it" are different questions, and a provenance field that answers
/// only the first goes stale the moment the interesting difference is between
/// two releases of the same client.
///
/// A blank or absent name yields `None` rather than an empty string, so
/// `configured_client` falls through to the configured value instead of
/// recording a client called "".
fn client_identity(req: &serde_json::Value) -> Option<String> {
    let info = req.get("params")?.get("clientInfo")?;
    let name = info.get("name")?.as_str()?;
    identity(name, info.get("version").and_then(|v| v.as_str()))
}

/// The request `_meta` key a transport serving many callers from one handler
/// puts each call's caller under: a `"name/version"` string, or `null` for a
/// caller that named nobody.
///
/// The caller travels in the request itself because the request is all that
/// crosses to the daemon. The remote connector relays every caller's lines
/// over one daemon connection, so neither that connection's session nor any
/// scope in the connector's own process can say who made a call; a field on
/// the line can, on whichever thread finally runs it.
///
/// Advisory, like `clientInfo`: whoever sends a line can set it.
pub const CALLER_META_KEY: &str = "rusty-remind-me/caller";

/// The tool a capture-only caller may call (ADR-0036).
pub const CAPTURE_TOOL: &str = "remind_me_capture_transcript";

/// The client name the remote gate gives every session opened with the
/// capture-only credential (ADR-0036, D67): the mark on its writes, and the
/// caller [`capture_caller_call`] lets reach [`CAPTURE_TOOL`].
pub use remind_me_core::clients::CAPTURE_CLIENT;

/// Whether this call is the capture-only caller calling [`CAPTURE_TOOL`],
/// which it may do under any tool profile (D68). The tool stays out of
/// `tools/list` wherever the profile hides it, and every other tool, alias
/// included, keeps the profile check. A connector-token client that names
/// itself [`CAPTURE_CLIENT`] reaches this one tool too; it already holds
/// full access.
fn capture_caller_call(tool: &str) -> bool {
    tool == CAPTURE_TOOL
        && remind_me_core::sync::handshake_client()
            .is_some_and(|client| client.split('/').next() == Some(CAPTURE_CLIENT))
}

/// The caller a request names under [`CALLER_META_KEY`]: `Some(None)` for a
/// caller that named nobody, `None` for a request that does not say.
fn forwarded_caller(request_json: &str) -> Option<Option<String>> {
    // Most lines never carry the key; skip the second parse for them.
    if !request_json.contains(CALLER_META_KEY) {
        return None;
    }
    let req: Value = serde_json::from_str(request_json).ok()?;
    let caller = req.get("params")?.get("_meta")?.get(CALLER_META_KEY)?;
    Some(caller.as_str().map(str::to_string))
}

/// `"name/version"` for a client's reported `name` and `version`, or `None`
/// for a blank name: the identity [`client_identity`] reads from a stdio
/// handshake, for transports that receive the handshake already parsed.
pub fn identity(name: &str, version: Option<&str>) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    match version.map(str::trim) {
        Some(version) if !version.is_empty() => Some(format!("{name}/{version}")),
        _ => Some(name.to_string()),
    }
}

/// `remind_me_capture_transcript`: the hook-facing capture, for a caller with
/// no CLI on its machine. The caller's context is taken as given: its cwd is
/// on another machine, so nothing here probes it.
fn capture_transcript_tool(
    store: &remind_me_core::db::Store<'_>,
    args: &Value,
) -> Result<remind_me_core::transcript::TranscriptOutcome, String> {
    use remind_me_core::models::WriteContext;
    use remind_me_core::transcript::{
        capture_transcript, encoded_len, TranscriptRequest, MAX_TRANSCRIPT_BYTES,
    };
    let text = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    let session_id = text("session_id").ok_or("session_id is required")?;
    let transcript = args
        .get("transcript")
        .and_then(Value::as_str)
        .ok_or("transcript is required")?;
    let size = encoded_len(transcript);
    if size > MAX_TRANSCRIPT_BYTES {
        return Err(format!(
            "transcript is {size} bytes JSON-escaped; send at most {MAX_TRANSCRIPT_BYTES}, its tail cut at a line"
        ));
    }
    let reason = text("reason");
    if let Some(r) = reason.as_deref() {
        if !matches!(r, "stop" | "precompact" | "end") {
            return Err(format!("reason must be stop, precompact or end, not {r:?}"));
        }
    }
    let context = WriteContext {
        project: text("project"),
        session_id: Some(session_id.clone()),
        git_remote: text("git_remote"),
        git_branch: text("git_branch"),
        git_sha: text("git_sha"),
        cwd: text("cwd"),
    };
    let request = TranscriptRequest {
        session_id: &session_id,
        cwd: None,
        reason: reason.as_deref(),
        context: Some(&context),
    };
    capture_transcript(store, transcript, &request).map_err(|e| e.to_string())
}

impl McpServer {
    /// `remind_me_wiki_compile` with `auto=true`: the configured local model
    /// writes the pages. Runs on the database rather than a store handle, so
    /// other tools are served while the model writes.
    fn wiki_auto_compile(&self, args: &Value, format: ResponseFormat) -> Value {
        let options = remind_me_core::wiki_compile::AutoOptions {
            max_batches: args
                .get("max_batches")
                .and_then(Value::as_u64)
                .map(|v| v as usize)
                .unwrap_or(1)
                .clamp(1, 20),
            allow_shrink: args
                .get("allow_shrink")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            ..Default::default()
        };
        match remind_me_core::wiki_llm::compile_with_configured_model(
            &self.wiki, &self.db, &options,
        ) {
            Ok(report) => {
                let text = match format {
                    ResponseFormat::Json => {
                        serde_json::to_string_pretty(&report).unwrap_or_default()
                    }
                    ResponseFormat::Markdown => render::wiki_auto_compile(&report),
                };
                json!({ "content": [{ "type": "text", "text": text }] })
            }
            Err(e) => {
                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Wiki compile error: {e}") }] })
            }
        }
    }

    pub fn new(db: Database) -> Self {
        Self::with_wiki(db, Wiki::from_env())
    }

    /// Build a server against a specific wiki directory.
    ///
    /// Tests need this: the default root is a real shared directory, so a test
    /// using it would write into whatever wiki the machine's user actually has.
    pub fn with_wiki(db: Database, wiki: Wiki) -> Self {
        Self::shared(Arc::new(db), wiki)
    }

    /// Build a server over a database other servers also use: the daemon
    /// runs this and the dashboard API over one store.
    pub fn shared(db: Arc<Database>, wiki: Wiki) -> Self {
        Self {
            // A no-op without `REMIND_ME_WEBHOOK_SECRET`, which is the ordinary
            // case — nothing binds a port unless someone asked for one.
            webhook: Webhook::from_env(Arc::clone(&db)),
            db,
            wiki,
        }
    }

    /// Stop the push endpoint without tearing the server down.
    pub fn stop_webhook(&mut self) {
        self.webhook.stop();
    }

    /// The push endpoint's state, as `remind_me_webhook_status` reports it.
    pub fn webhook_status(&self) -> remind_me_core::webhook::WebhookStatus {
        self.webhook.status()
    }

    /// Answer one JSON-RPC request, or `None` for a notification.
    ///
    /// Every successful reply is stamped with `resultType: "complete"`
    /// before it leaves (see [`stamp_result_type`]) — a `2026-07-28`
    /// client requires it on every result, and this server has echoed
    /// back whatever `protocolVersion` a client asked for since the
    /// handshake was made dynamic, so it has been *claiming* that
    /// revision without meeting it. The one field is stamped here, at
    /// the single point every reply passes through, rather than at the
    /// several hundred `json!` sites that build them.
    pub fn handle_request(&self, request_json: &str) -> Option<Value> {
        let mut response = match forwarded_caller(request_json) {
            Some(caller) => remind_me_core::sync::with_call_client(caller, || {
                self.dispatch_request(request_json)
            }),
            None => self.dispatch_request(request_json),
        }?;
        stamp_result_type(&mut response);
        Some(response)
    }

    fn dispatch_request(&self, request_json: &str) -> Option<Value> {
        let req: Value = serde_json::from_str(request_json).ok()?;
        let method = req.get("method")?.as_str()?;
        let id = req.get("id").cloned();

        match method {
            "initialize" => {
                let req_id = id.unwrap_or(json!(1));
                let requested_version = req
                    .get("params")
                    .and_then(|p| p.get("protocolVersion"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("2024-11-05");

                // The handshake carries who is calling, and this handler used
                // to read `protocolVersion` and drop the rest. Meanwhile every
                // memory recorded `client` from an environment variable
                // defaulting to "unknown" — the identity was on the wire and
                // being thrown away (#258).
                //
                // Advisory, not authentication: a client supplies its own name
                // and nothing verifies it. Good enough for "which agent wrote
                // this", which is the question `client` answers; not a basis
                // for any access decision, and this store has none anyway.
                remind_me_core::sync::set_handshake_client(client_identity(&req));

                Some(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "protocolVersion": requested_version,
                        "capabilities": {
                            "tools": {
                                "listChanged": true
                            },
                            "resources": {
                                "listChanged": true,
                                "subscribe": true
                            },
                            "prompts": {
                                "listChanged": true
                            },
                            "logging": {}
                        },
                        "serverInfo": {
                            "name": "rusty_remind_me",
                            "version": "0.1.0"
                        },
                        "instructions": SERVER_INSTRUCTIONS
                    }
                }))
            }
            "notifications/initialized" => None,
            "notifications/cancelled" => None,
            "ping" => {
                let req_id = id.unwrap_or(json!(1));
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {}
                }))
            }
            "tools/list" => {
                let req_id = id.unwrap_or(json!(1));
                let mut listed = handler_table(req_id);
                // The literal above is every handler under its own name;
                // what is advertised is the public surface built from it
                // (ADR-0030). Handlers keep their pre-0.5 names so an alias
                // reaches its own handler unchanged.
                #[cfg(test)]
                if tests::HANDLER_VIEW.with(std::cell::Cell::get) {
                    return Some(listed);
                }
                let handlers = listed["result"]["tools"].take();
                listed["result"]["tools"] = Value::Array(surface::public_tools(
                    handlers.as_array().map(Vec::as_slice).unwrap_or_default(),
                ));
                // Pruned once, here, after the whole surface is declared —
                // rather than by guarding each entry, which would put the
                // tier decision in 62 places and let the next tool forget it.
                let profile = request_profile();
                if let Some(tools) = listed["result"]["tools"].as_array_mut() {
                    tools.retain(|tool| {
                        tool.get("name")
                            .and_then(Value::as_str)
                            .map(|name| remind_me_core::tool_profiles::tool_allowed(&profile, name))
                            .unwrap_or(true)
                    });
                }
                Some(listed)
            }
            "resources/list" => {
                let req_id = id.unwrap_or(json!(1));
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "resources": [
                            {
                                "uri": "memory://stats",
                                "name": "Memory Engine Statistics",
                                "mimeType": "application/json"
                            }
                        ]
                    }
                }))
            }
            "resources/read" => {
                let req_id = id.unwrap_or(json!(1));
                let store = self.db.store();
                match stats::collect(&store) {
                    Ok(s) => Some(json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "contents": [
                                {
                                    "uri": "memory://stats",
                                    "mimeType": "application/json",
                                    "text": serde_json::to_string_pretty(&s).unwrap()
                                }
                            ]
                        }
                    })),
                    Err(e) => Some(json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "error": { "code": -32603, "message": format!("Stats error: {}", e) }
                    })),
                }
            }
            "prompts/list" => {
                let req_id = id.unwrap_or(json!(1));
                let mut listed = json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": {
                        "prompts": [
                            {
                                "name": "recall_context",
                                "description": "Recall long-term memory facts relevant to the ongoing conversation topic.",
                                "arguments": [
                                    { "name": "topic", "description": "Topic or entity keyword to search", "required": true }
                                ]
                            }
                        ]
                    }
                });
                // A no-op today — this crate offers no maintenance prompts yet
                // — but wired now so one added later is hidden with the tier
                // it drives. A prompt sequencing invisible tools walks the
                // model into calls that will be refused.
                let profile = request_profile();
                if let Some(prompts) = listed["result"]["prompts"].as_array_mut() {
                    prompts.retain(|prompt| {
                        prompt
                            .get("name")
                            .and_then(Value::as_str)
                            .map(|name| {
                                remind_me_core::tool_profiles::prompt_allowed(&profile, name)
                            })
                            .unwrap_or(true)
                    });
                }
                Some(listed)
            }
            "tools/call" => {
                let req_id = id.unwrap_or(json!(1));
                let params = req.get("params")?;
                let tool_name = params.get("name")?.as_str()?;
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                // Read before `args` is moved into any tool's input model.
                let format = requested_format(&args);
                // Hidden means gone, not merely undocumented: a model that
                // guessed the name would otherwise still reach it, and a
                // caller who trimmed their surface would never know it was
                // porous.
                let profile = request_profile();
                if !remind_me_core::tool_profiles::tool_allowed(&profile, tool_name)
                    && !capture_caller_call(tool_name)
                {
                    return Some(json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": {
                            "isError": true,
                            "content": [{
                                "type": "text",
                                "text": profile_refusal(tool_name, &profile)
                            }]
                        }
                    }));
                }
                // Before the store handle is taken: it holds the database
                // lock, and a model writing pages can take minutes.
                let canonical =
                    remind_me_core::tool_profiles::replacement(tool_name).unwrap_or(tool_name);
                if canonical == "remind_me_wiki_compile"
                    && args.get("auto").and_then(Value::as_bool) == Some(true)
                    && args.get("since").is_none_or(Value::is_null)
                {
                    return Some(json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": self.wiki_auto_compile(&args, format),
                    }));
                }
                let store = self.db.store();
                let surface::Route { handler, mut args } = match surface::route(tool_name, args) {
                    Ok(route) => route,
                    Err(why) => {
                        return Some(json!({
                            "jsonrpc": "2.0",
                            "id": req_id,
                            "result": {
                                "isError": true,
                                "content": [{ "type": "text", "text": format!("Invalid input: {why}") }]
                            }
                        }));
                    }
                };
                // After routing: the handler that will run decides whether it
                // takes a format (a reference search does not; get's history does).
                apply_client_format(&handler, &mut args);
                let mut span = remind_me_core::telemetry::maybe_span(&format!("tool.{tool_name}"));
                // Started unconditionally: `record_tool_call` decides for
                // itself whether metrics are on, the same way `maybe_span`
                // above does, so this dispatch never grows an `if enabled`.
                let started = std::time::Instant::now();
                // Reference-counted for the life of this dispatch. The guard
                // drops at the end of this arm -- including on an early return
                // or a panic -- so a stuck call cannot leave the watchdog armed
                // forever, and an overlapping call keeps it armed after this
                // one finishes.
                let _watchdog = remind_me_core::watchdog::arm(tool_name);

                let result = match handler.as_str() {
                    "remind_me_add" => {
                        // Link arguments resolve first: a bad number refuses
                        // the call before anything is stored.
                        let linked = LinkArgs::parse(&args).and_then(|l| {
                            let decision = args.get("memory_type").and_then(Value::as_str)
                                == Some("decision");
                            if l.answers_any() && !decision {
                                return Err(StoreError::Invalid(
                                    "answers: only a decision answers a question (memory_type decision)".into(),
                                ));
                            }
                            l.resolve(&store)
                        });
                        // The structured fields sit beside the input model, not
                        // in it, so both read from the same arguments.
                        let input = serde_json::from_value::<MemoryAddInput>(args.clone())
                            .and_then(|i| {
                                serde_json::from_value::<StructuredFields>(args).map(|f| (i, f))
                            });
                        match (input, linked) {
                            (_, Err(e)) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": store_error_text("Invalid input", &e) }] })
                            }
                            (Ok((add_input, fields)), Ok(plan)) => {
                                match queries::add_memory_linked(&store, add_input, &fields, &plan)
                                {
                                    Ok(mem) => {
                                        let check = contradictions::check_on_save(&store, &mem.id);
                                        let duplicates = duplicates::check_on_save(&store, &mem.id);
                                        json!({ "content": [{ "type": "text", "text": match format {
    ResponseFormat::Json => serde_json::to_string_pretty(&SavedMemory { memory: &mem, check, duplicates, version: queries::version_of(&store, &mem).unwrap_or_else(|_| remind_me_core::version::of_memory(&mem)) }).unwrap(),
    ResponseFormat::Markdown => render::memory_stored(&mem) + &render::save_check(&check) + &render::duplicate_check(&duplicates),
} }] })
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": store_error_text("Database error", &e) }] })
                                    }
                                }
                            }
                            (Err(e), _) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_get" if args.get("memory_ids").is_some() => {
                        if args.get("memory_id").is_some() || args.get("id").is_some() {
                            json!({ "isError": true, "content": [{ "type": "text", "text": "Invalid input: pass memory_id or memory_ids, not both" }] })
                        } else {
                            get_memories(&store, &args["memory_ids"])
                        }
                    }
                    "remind_me_get" => {
                        // "memory_id" is the canonical parameter, matching every
                        // other single-memory tool. "id" is a deprecated alias
                        // kept so existing callers don't break; it's only
                        // consulted when "memory_id" is absent.
                        let id = args
                            .get("memory_id")
                            .and_then(|v| v.as_str())
                            .or_else(|| args.get("id").and_then(|v| v.as_str()))
                            .unwrap_or("");
                        match queries::read_memory_by_id(&store, id) {
                            Ok(Some(mem)) => match references::memory_json(&store, &mem) {
                                Ok(mut with_refs) => {
                                    with_refs["version"] = json!(queries::version_of(&store, &mem)
                                        .unwrap_or_else(|_| remind_me_core::version::of_memory(
                                            &mem
                                        )));
                                    with_links(&store, &mut with_refs, &mem.id);
                                    if let Ok(Some(current)) =
                                        remind_me_core::temporal::current_id(&store, &mem)
                                    {
                                        with_refs["current_id"] = json!(current);
                                    }
                                    json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&with_refs).unwrap() }] })
                                }
                                Err(e) => {
                                    json!({ "isError": true, "content": [{ "type": "text", "text": format!("Error: {}", e) }] })
                                }
                            },
                            Ok(None) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": "Memory not found" }] })
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Error: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_list" => {
                        let input: Result<MemoryListInput, _> = serde_json::from_value(args);
                        match input {
                            Ok(list_input) => match queries::list_memories(&store, &list_input) {
                                Ok(page) => {
                                    // Same as search above: the field was
                                    // parsed with the reference's Markdown
                                    // default (models.py:365) and discarded.
                                    let text = match list_input.response_format {
                                        ResponseFormat::Json => {
                                            serde_json::to_string_pretty(&page).unwrap()
                                        }
                                        ResponseFormat::Markdown => {
                                            remind_me_core::reminders::render_memory_page_markdown(
                                                &page.memories,
                                                page.total,
                                            )
                                        }
                                    };
                                    json!({ "content": [{ "type": "text", "text": text }] })
                                }
                                Err(e) => {
                                    json!({ "isError": true, "content": [{ "type": "text", "text": format!("List error: {}", e) }] })
                                }
                            },
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid list input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_update" => {
                        let linked = LinkArgs::parse(&args).and_then(|l| {
                            let stored = args
                                .get("memory_id")
                                .and_then(Value::as_str)
                                .map(|id| queries::get_memory_by_id(&store, id))
                                .transpose()?
                                .flatten();
                            let kind = args
                                .get("memory_type")
                                .and_then(Value::as_str)
                                .or_else(|| stored.as_ref().and_then(|m| m.memory_type.as_deref()));
                            if l.answers_any() && kind != Some("decision") {
                                return Err(StoreError::Invalid(
                                    "answers: only a decision answers a question (memory_type decision)".into(),
                                ));
                            }
                            l.resolve(&store)
                        });
                        let input = serde_json::from_value::<MemoryUpdateInput>(args.clone())
                            .and_then(|i| {
                                serde_json::from_value::<StructuredFields>(args).map(|f| (i, f))
                            });
                        match (input, linked) {
                            (_, Err(e)) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": store_error_text("Update error", &e) }] })
                            }
                            (Ok((update_input, fields)), Ok(plan)) => {
                                let outcome = queries::update_memory_linked(
                                    &store,
                                    &update_input,
                                    &fields,
                                    &plan,
                                );
                                match outcome {
                                    Ok(UpdateOutcome::Updated(mem)) => {
                                        let check = contradictions::check_on_update(
                                            &store,
                                            &update_input,
                                            &fields,
                                        );
                                        json!({ "content": [{ "type": "text", "text": match format {
    ResponseFormat::Json => serde_json::to_string_pretty(&SavedMemory { memory: &mem, check, duplicates: Default::default(), version: queries::version_of(&store, &mem).unwrap_or_else(|_| remind_me_core::version::of_memory(&mem)) }).unwrap(),
    ResponseFormat::Markdown => render::memory_updated(&mem) + &render::save_check(&check) + &format!("\n\nversion: `{}`", queries::version_of(&store, &mem).unwrap_or_else(|_| remind_me_core::version::of_memory(&mem))),
} }] })
                                    }
                                    Ok(UpdateOutcome::NotFound) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("Memory `{}` not found", update_input.memory_id) }] })
                                    }
                                    Ok(UpdateOutcome::NoFields) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": "Nothing to update — no fields provided" }] })
                                    }
                                    Err(remind_me_core::db::StoreError::Conflict {
                                        current_version,
                                    }) => {
                                        let updated_at = queries::get_memory_by_id(
                                            &store,
                                            &update_input.memory_id,
                                        )
                                        .ok()
                                        .flatten()
                                        .map(|m| m.updated_at);
                                        version_conflict(
                                            &current_version,
                                            updated_at.as_deref(),
                                            "remind_me_get",
                                        )
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": store_error_text("Update error", &e) }] })
                                    }
                                }
                            }
                            (Err(e), _) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid update input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_delete" => {
                        let memory_id =
                            args.get("memory_id").and_then(|v| v.as_str()).unwrap_or("");
                        match queries::delete_memory(&store, memory_id) {
                            Ok(true) => {
                                json!({ "content": [{ "type": "text", "text": format!("Memory `{}` deleted", memory_id) }] })
                            }
                            Ok(false) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Memory `{}` not found", memory_id) }] })
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Delete error: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_search" => {
                        // The tool defaults to compact; the library keeps full
                        // so its other callers are unchanged (card #51).
                        let mut args = args;
                        if let Some(object) = args.as_object_mut() {
                            object.entry("detail").or_insert(json!("compact"));
                        }
                        let input: Result<MemorySearchInput, _> = serde_json::from_value(args);
                        match input {
                            Ok(search_input) => {
                                match queries::search_with_expansions(&store, &search_input) {
                                    Ok(res) => {
                                        // `MemorySearchInput` already carries
                                        // `response_format`, already defaulting
                                        // to Markdown like the reference's
                                        // `MemorySearchInput` (models.py:199).
                                        // The value was parsed and then thrown
                                        // away here, so a markdown request got
                                        // a successful JSON response (#224).
                                        let detail = search_input.detail;
                                        let text = match (search_input.response_format, detail) {
                                            (ResponseFormat::Json, SearchDetail::Compact) => {
                                                serde_json::to_string_pretty(
                                                    &render::compact_search_json(&res),
                                                )
                                                .unwrap()
                                            }
                                            (ResponseFormat::Json, SearchDetail::Full) => {
                                                serde_json::to_string_pretty(&{
                                                    let mut value =
                                                        references::search_json(&store, &res)
                                                            .unwrap_or_else(|_| json!(res));
                                                    remind_me_core::mute::mark_hits(
                                                        &mut value, &res.muted,
                                                    );
                                                    value
                                                })
                                                .unwrap()
                                            }
                                            (ResponseFormat::Markdown, SearchDetail::Compact) => {
                                                render::search_response(&res, detail)
                                            }
                                            (ResponseFormat::Markdown, SearchDetail::Full) => {
                                                render::search_response(&res, detail)
                                                    + &references::search_markdown_footer(
                                                        &store, &res,
                                                    )
                                            }
                                        };
                                        json!({ "content": [{ "type": "text", "text": text }] })
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("Search error: {}", e) }] })
                                    }
                                }
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid search input: {}", e) }] })
                            }
                        }
                    }
                    // Read-only, matching the reference. A miss reports
                    // `found: false` rather than creating the entity -- see
                    // `EntityLookupInput`'s docs for why that distinction is
                    // load-bearing rather than cosmetic.
                    // One tool, one entry point: `project_tool::call` is
                    // what `/api/projects` calls too, so a model and the
                    // dashboard cannot be told different things.
                    "remind_me_project" => {
                        match remind_me_core::project_tool::call(&store, &args) {
                            Ok(payload) => {
                                json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&payload).unwrap() }] })
                            }
                            Err(remind_me_core::db::StoreError::Conflict { current_version }) => {
                                version_conflict(
                                    &current_version,
                                    None,
                                    "remind_me_project action=get",
                                )
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": store_error_text("Project error", &e) }] })
                            }
                        }
                    }
                    "remind_me_brief" => brief_tool(&store, args),
                    "remind_me_entity" => {
                        let input: Result<EntityLookupInput, _> = serde_json::from_value(args);
                        match input {
                            Ok(lookup) => {
                                let limit = lookup
                                    .limit
                                    .clamp(ENTITY_LOOKUP_LIMIT_MIN, ENTITY_LOOKUP_LIMIT_MAX);
                                match entity::entity_profile(&store, &lookup.name, limit) {
                                    Ok(Some(profile)) => {
                                        // `found` alongside the profile's own
                                        // fields, not wrapping them -- the
                                        // reference spreads the payload
                                        // (`{"found": True, **profile}`), and a
                                        // caller written against one shape
                                        // must not have to unwrap the other.
                                        let mut payload =
                                            serde_json::to_value(&profile).unwrap_or(json!({}));
                                        if let Some(object) = payload.as_object_mut() {
                                            object.insert("found".into(), json!(true));
                                        }
                                        json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&payload).unwrap() }] })
                                    }
                                    // Not `isError`: an unknown name is a valid
                                    // answer to a lookup, and the reference
                                    // returns a normal payload for it too.
                                    Ok(None) => {
                                        let payload = json!({
                                            "found": false,
                                            "query": lookup.name,
                                            "message": format!("No entity found matching {:?}.", lookup.name),
                                        });
                                        json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&payload).unwrap() }] })
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("Entity error: {}", e) }] })
                                    }
                                }
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid entity input: {}", e) }] })
                            }
                        }
                    }
                    // Target-only: the reference has no upsert tool. This is
                    // where `remind_me_entity`'s old write behaviour lives, so
                    // the capability is kept rather than dropped -- it is just
                    // no longer reachable by a call that meant to read.
                    "remind_me_entity_upsert" => match entity_upsert(&store, args).and_then(|p| {
                        serde_json::to_string_pretty(&p).map_err(|e| format!("Entity error: {e}"))
                    }) {
                        Ok(text) => json!({ "content": [{ "type": "text", "text": text }] }),
                        Err(text) => {
                            json!({ "isError": true, "content": [{ "type": "text", "text": text }] })
                        }
                    },
                    "remind_me_extract_batch" => {
                        let input: ExtractBatchInput = serde_json::from_value(args)
                            .unwrap_or(ExtractBatchInput { batch_size: 20 });
                        match queries::unannotated_batch(&store, &input) {
                            Ok(batch) => {
                                json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&batch).unwrap() }] })
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Extract batch error: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_import_chat" => {
                        let input: Result<ChatImportInput, _> = serde_json::from_value(args);
                        match input {
                            Ok(import_input) => {
                                match importer::import_chat(&store, &import_input) {
                                    Ok(outcome) => {
                                        json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&outcome).unwrap() }] })
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("Import error: {}", e) }] })
                                    }
                                }
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid import input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_import_directory" => {
                        let input: Result<BulkImportDirInput, _> = serde_json::from_value(args);
                        match input {
                            Ok(import_input) => {
                                match importer::import_directory(&store, &import_input) {
                                    Ok(result) => {
                                        json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&result).unwrap() }] })
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("Directory import error: {}", e) }] })
                                    }
                                }
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid directory import input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_watch_status" => {
                        // The running loop first (#203). Falling straight to
                        // `from_env()` would report on a Watcher constructed
                        // microseconds ago that has never scanned, so every
                        // counter would read zero while a real loop was busy.
                        let mut report = match watcher::live_status() {
                            Some(live) => live,
                            None => match watcher::Watcher::from_env() {
                                Some(w) => w.status(),
                                None => watcher::disabled_status(),
                            },
                        };
                        // Added by the tool rather than the watcher, matching
                        // the reference: the count is a property of the wiki,
                        // not of the folder scan, and the watcher has no
                        // connection to ask.
                        report.pending_wiki_compile =
                            remind_me_core::wiki_fs::pending_compile_count(&store).unwrap_or(0);
                        json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&report).unwrap() }] })
                    }
                    "remind_me_check_update" => {
                        let status = updater::check_for_update();
                        json!({ "content": [{ "type": "text", "text": match format {
    ResponseFormat::Json => serde_json::to_string_pretty(&status).unwrap(),
    ResponseFormat::Markdown => render::update_status(&status),
} }] })
                    }
                    "remind_me_revoke_clients" => {
                        let client_id = args.get("client_id").and_then(Value::as_str).unwrap_or("");
                        let store = remind_me_core::remote::OAuthStateStore::new(
                            remind_me_core::remote::oauth_state_file_path(),
                        );
                        let body = if client_id.is_empty() {
                            json!({
                                "clients": store
                                    .list_clients()
                                    .iter()
                                    .map(remind_me_core::remote::oauth_client_json)
                                    .collect::<Vec<_>>(),
                                "state_file": store.path().to_string_lossy(),
                                "hint": "Pass client_id to revoke a client and all of its tokens.",
                            })
                        } else {
                            match store.revoke_client(client_id) {
                                Ok(Some(summary)) => {
                                    let mut body =
                                        remind_me_core::remote::oauth_revoke_json(&summary);
                                    body["status"] = json!("revoked");
                                    body
                                }
                                Ok(None) => json!({
                                    "status": "error",
                                    "error": format!("Unknown client_id: {}", client_id),
                                }),
                                // Distinct from "unknown client": the client
                                // exists and is STILL AUTHORIZED. Reporting
                                // it as revoked would be the worst possible
                                // answer here (issue #160).
                                Err(e) => json!({
                                    "status": "error",
                                    "error": format!(
                                        "Could not persist revocation for {}: {}. \
                                         The client remains authorized.",
                                        client_id, e
                                    ),
                                }),
                            }
                        };
                        json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&body).unwrap() }] })
                    }
                    "remind_me_reindex" => match vectors::reindex(&store) {
                        Ok(result) => {
                            json!({ "content": [{ "type": "text", "text": match format {
    ResponseFormat::Json => serde_json::to_string_pretty(&result).unwrap(),
    ResponseFormat::Markdown => render::reindex_result(&result),
} }] })
                        }
                        Err(e) => {
                            json!({ "isError": true, "content": [{ "type": "text", "text": format!("Reindex error: {}", e) }] })
                        }
                    },
                    "remind_me_import_dbs" => {
                        let input: Result<DbsImportInput, _> = serde_json::from_value(args);
                        match input {
                            Ok(import_input) => match dbs_import::pull_dbs(&store, &import_input) {
                                Ok(result) => {
                                    json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&result).unwrap() }] })
                                }
                                Err(e) => {
                                    json!({ "isError": true, "content": [{ "type": "text", "text": format!("dbs import error: {}", e) }] })
                                }
                            },
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid dbs import input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_import_mempalace" => {
                        let input: Result<MempalaceImportInput, _> = serde_json::from_value(args);
                        match input {
                            Ok(import_input) => {
                                match mempalace_import::pull_mempalace(&store, &import_input) {
                                    Ok(result) => {
                                        json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&result).unwrap() }] })
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("MemPalace import error: {}", e) }] })
                                    }
                                }
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid MemPalace import input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_webhook_status" => {
                        let report = self.webhook.status();
                        json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&report).unwrap() }] })
                    }
                    "remind_me_list_connectors" => {
                        let body = json!({
                            "connectors": importer::connectors(),
                            "file_import_kinds": ["chat", "document"],
                        });
                        json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&body).unwrap() }] })
                    }
                    "remind_me_server_status" => match status::server_status(&store) {
                        Ok(report) => {
                            // The webhook's/sync peer's state lives on these
                            // structs, not on the connection, so they are
                            // merged in here rather than gathered by
                            // `server_status`. The sync worker's state does
                            // not live on `self` at all -- unlike the webhook
                            // and sync peer, it is not something this struct
                            // owns (see the `McpServer` field doc), so its
                            // status is read the same way
                            // `remind_me_watch_status` already reads the
                            // watcher's: a process-global "whichever one is
                            // actually running" lookup, not an instance field.
                            let mut report = serde_json::to_value(&report).unwrap_or(json!({}));
                            report["webhook"] =
                                serde_json::to_value(self.webhook.status()).unwrap_or(json!({}));
                            // The remote MCP connector (FT-05, #85) has no
                            // running state to merge in the way the webhook/
                            // sync do -- remind_me_remote::run() only exists
                            // when the CLI process opts in, and this crate
                            // stays synchronous, so there is no live server
                            // handle here to ask. remind_me_core::remote::remote_status
                            // reports config/token state the same way the
                            // reference's get_remote_status() does, purely
                            // from env vars and the token file.
                            report["remote"] =
                                serde_json::to_value(remind_me_core::remote::remote_status())
                                    .unwrap_or(json!({}));
                            // Embeddings (#90): `status::server_status` above
                            // already reports config-only state without a
                            // network call (its own stated contract);
                            // `embedding_status` adds the live "and
                            // reachable" probe (cached -- see
                            // `available_embedder`), matching the
                            // sync/webhook/remote overrides' shape: replace,
                            // don't merge.
                            report["embeddings"] =
                                serde_json::to_value(remind_me_core::embedder::embedding_status())
                                    .unwrap_or(json!({}));
                            // Dashboard (#90): genuinely cross-process --
                            // `rusty-remind-me api` is a separate OS process
                            // from this one, so the only shared state is the
                            // PID file it writes on start. An in-memory
                            // database has nowhere to put one, which is not
                            // an error: it just means there is no dashboard
                            // to find.
                            report["dashboard"] = match remind_me_core::pid::pid_file_path(&store)
                            {
                                Ok(path) => serde_json::to_value(
                                    remind_me_core::pid::dashboard_status(&path),
                                )
                                .unwrap_or(json!({})),
                                Err(_) => serde_json::to_value(status::SubsystemStatus::NotImplemented {
                                    reason: "in-memory database has no on-disk location for a dashboard PID file".to_string(),
                                })
                                .unwrap_or(json!({})),
                            };
                            report["tool_profile"] = json!({
                                "profile": profile,
                                "groups": remind_me_core::tool_profiles::allowed_groups(&profile)
                                    .map(|g| g.into_iter().collect::<Vec<_>>()),
                                "tools": remind_me_core::tool_profiles::allowed_tools(&profile)
                                    .map(|t| t.len()),
                                "env": remind_me_core::tool_profiles::TOOL_PROFILE_ENV,
                            });
                            {
                                let text = match format {
                                    ResponseFormat::Json => {
                                        serde_json::to_string_pretty(&report).unwrap()
                                    }
                                    ResponseFormat::Markdown => render::server_status(&report),
                                };
                                json!({ "content": [{ "type": "text", "text": text }] })
                            }
                        }
                        Err(e) => {
                            json!({ "isError": true, "content": [{ "type": "text", "text": format!("Server status error: {}", e) }] })
                        }
                    },
                    "remind_me_export_memories" => {
                        // Fail closed: malformed arguments used to fall back to
                        // a default full export, which a mistyped `template`
                        // would turn into a dump of every memory.
                        // An explicit `template: null` is a selector that names
                        // nothing, not an omitted one: refused, not a full export.
                        let null_template = args.get("template").is_some_and(Value::is_null);
                        let parsed: Result<ExportInput, String> = if args.is_null() {
                            Ok(ExportInput::default())
                        } else if null_template {
                            Err("template must be a string".to_string())
                        } else {
                            serde_json::from_value(args).map_err(|e| e.to_string())
                        };
                        match parsed
                            .map_err(|e| format!("Export error: invalid arguments: {e}"))
                            .and_then(|input| {
                                export::export_memories(&store, &input)
                                    .map_err(|e| format!("Export error: {e}"))
                            }) {
                            Ok(result) => {
                                json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&result).unwrap() }] })
                            }
                            Err(text) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": text }] })
                            }
                        }
                    }
                    "remind_me_decompose" => {
                        let input: Result<DecomposeInput, _> = serde_json::from_value(args);
                        match input {
                            Ok(decompose_input) => {
                                if decompose_input.facts.len() < DECOMPOSE_FACTS_MIN
                                    || decompose_input.facts.len() > DECOMPOSE_FACTS_MAX
                                {
                                    json!({ "isError": true, "content": [{ "type": "text", "text": format!("facts must hold {}..={} entries", DECOMPOSE_FACTS_MIN, DECOMPOSE_FACTS_MAX) }] })
                                } else {
                                    match capture::decompose(&store, &decompose_input) {
                                        Ok(Some(result)) => {
                                            json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&result).unwrap() }] })
                                        }
                                        Ok(None) => {
                                            json!({ "isError": true, "content": [{ "type": "text", "text": format!("No memory found with capture_id {:?}.", decompose_input.capture_id) }] })
                                        }
                                        Err(e) => {
                                            json!({ "isError": true, "content": [{ "type": "text", "text": store_error_text("Decompose error", &e) }] })
                                        }
                                    }
                                }
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid decompose input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_decompose_batch" => {
                        // Omitted fields take their defaults; a supplied one
                        // that does not parse is refused, never replaced by a
                        // default that would drop the settle guard.
                        match serde_json::from_value::<DecomposeBatchInput>(args) {
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid input: {e}") }] })
                            }
                            Ok(input) => match capture::undecomposed_batch(&store, &input) {
                                Ok(batch) => {
                                    json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&batch).unwrap() }] })
                                }
                                Err(e) => {
                                    json!({ "isError": true, "content": [{ "type": "text", "text": format!("Decompose batch error: {}", e) }] })
                                }
                            },
                        }
                    }
                    "remind_me_auto_capture" => {
                        let input: Result<AutoCaptureInput, _> = serde_json::from_value(args);
                        match input {
                            Ok(capture_input) => {
                                match capture::auto_capture(&store, &capture_input) {
                                    Ok(result) => {
                                        json!({ "content": [{ "type": "text", "text": match format {
    ResponseFormat::Json => serde_json::to_string_pretty(&result).unwrap(),
    ResponseFormat::Markdown => render::capture_result(&result),
} }] })
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("Auto capture error: {}", e) }] })
                                    }
                                }
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid auto capture input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_capture_transcript" => {
                        match capture_transcript_tool(&store, &args) {
                            Ok(outcome) => {
                                json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&outcome).unwrap() }] })
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Capture transcript error: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_get_capture" => {
                        let capture_id = args
                            .get("capture_id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        match capture::get_capture(&store, capture_id) {
                            Ok(Some(found)) => {
                                json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&found).unwrap() }] })
                            }
                            Ok(None) => {
                                json!({ "content": [{ "type": "text", "text": format!("No capture found with id {:?}.", capture_id) }] })
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Get capture error: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_archive_prune" => {
                        // Defaults to a dry run: this is the one tool here
                        // that deletes data the caller cannot get back, so
                        // the destructive reading must be the explicit one.
                        let dry_run = args
                            .get("dry_run")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(true);
                        match remind_me_core::archive::prune(&store, dry_run) {
                            Ok(report) => {
                                json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&report).unwrap() }] })
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Archive prune error: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_promotion_candidates" => {
                        let rung: std::result::Result<remind_me_core::Rung, _> =
                            serde_json::from_value(
                                args.get("rung").cloned().unwrap_or(serde_json::Value::Null),
                            );
                        let limit = args
                            .get("limit")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(PROMOTION_LIMIT_DEFAULT as u64)
                            as usize;
                        match rung {
                            Ok(rung) => {
                                match remind_me_core::promotion::promotion_candidates(
                                    &store, rung, limit,
                                ) {
                                    Ok(found) => {
                                        // The whole backlog rides along, not
                                        // just this rung's: a caller working
                                        // one rung has no other way to notice
                                        // the one below it filling up.
                                        let backlog = remind_me_core::promotion::backlog(&store)
                                            .unwrap_or_default();
                                        // Uncapped, unlike `backlog` above (which probes
                                        // only up to BACKLOG_PROBE per rung so it stays
                                        // cheap): this is the real count behind *this*
                                        // rung's page, so it keeps moving past the probe
                                        // ceiling instead of reading as stuck (#283).
                                        let total_candidates =
                                            remind_me_core::promotion::count_candidates(
                                                &store, rung,
                                            )
                                            .unwrap_or_default();
                                        json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&json!({
                                            "rung": rung,
                                            "count": found.len(),
                                            "candidates": found,
                                            "total_candidates": total_candidates,
                                            "backlog": backlog,
                                            "backlog_summary": backlog.summary(),
                                            // Not `nudge_interval().is_some()`: that only
                                            // proves an interval is *configured*, which
                                            // `start_nudge_for` already requires before it
                                            // registers a loop, so a crashed nudge thread and
                                            // an unconfigured one used to read identically
                                            // here -- both `true`, only one of them lying
                                            // (#270).
                                            "nudge_enabled": remind_me_core::promotion::nudge_running(),
                                        })).unwrap() }] })
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("Promotion candidates error: {}", e) }] })
                                    }
                                }
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid rung: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_promote" => {
                        let parsed: std::result::Result<remind_me_core::PromoteInput, _> =
                            serde_json::from_value(args.clone());
                        match parsed {
                            Ok(input) => match remind_me_core::promotion::promote(&store, &input) {
                                Ok(result) => {
                                    json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&result).unwrap() }] })
                                }
                                Err(e) => {
                                    json!({ "isError": true, "content": [{ "type": "text", "text": format!("Promotion error: {}", e) }] })
                                }
                            },
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid promotion input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_stale_candidates" => {
                        let limit = args
                            .get("limit")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(STALE_CANDIDATES_LIMIT_DEFAULT as u64)
                            as usize;
                        match remind_me_core::code_refs::stale_candidates(&store, limit) {
                            Ok(found) => {
                                json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&json!({
                                    "count": found.candidates.len(),
                                    "candidates": found.candidates,
                                    "total_candidates": found.total_candidates,
                                })).unwrap() }] })
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Stale candidates error: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_persona" => {
                        let include_demoted = args
                            .get("include_demoted")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        match remind_me_core::promotion::persona_card(&store) {
                            Ok((statements, total)) => {
                                let demoted = if include_demoted {
                                    remind_me_core::promotion::demoted(&store).unwrap_or_default()
                                } else {
                                    Vec::new()
                                };
                                let mut payload = json!({
                                    "count": statements.len(),
                                    "total": total,
                                    "persona": statements,
                                });
                                if include_demoted {
                                    payload["demoted"] = json!(demoted);
                                }
                                json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&payload).unwrap() }] })
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Persona error: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_provenance" => {
                        let memory_id =
                            args.get("memory_id").and_then(|v| v.as_str()).unwrap_or("");
                        match remind_me_core::promotion::provenance(&store, memory_id) {
                            Ok(found) => {
                                json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&found).unwrap() }] })
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Provenance error: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_references" => match references::run(&store, &args) {
                        Ok(found) => {
                            json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&found).unwrap() }] })
                        }
                        Err(e) => {
                            json!({ "isError": true, "content": [{ "type": "text", "text": format!("References error: {}", e) }] })
                        }
                    },
                    "remind_me_session_timeline" => {
                        let text_arg = |key: &str| args.get(key).and_then(|v| v.as_str());
                        let limit = args
                            .get("limit")
                            .and_then(|v| v.as_u64())
                            .map(|n| n as usize)
                            .unwrap_or(remind_me_core::session_ops::DEFAULT_TIMELINE_LIMIT);
                        match remind_me_core::session_ops::timeline_text(
                            &store,
                            text_arg("session_id"),
                            text_arg("project"),
                            limit,
                            matches!(format, ResponseFormat::Markdown),
                        ) {
                            Ok(text) => json!({ "content": [{ "type": "text", "text": text }] }),
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Session timeline error: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_candidates" => {
                        let text = |value: serde_json::Value| json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&value).unwrap() }] });
                        let fail = |message: String| json!({ "isError": true, "content": [{ "type": "text", "text": format!("Candidates error: {message}") }] });
                        let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
                        match action {
                            "due" => match remind_me_core::candidates::since_from_env() {
                                Err(e) => fail(e.to_string()),
                                Ok(None) => text(json!({
                                    "enabled": false,
                                    "reason": format!("{} is not set, so no dialog is scanned", remind_me_core::candidates::SINCE_ENV),
                                    "dialogs": [],
                                })),
                                Ok(Some(since)) => {
                                    let limit = args
                                        .get("limit")
                                        .and_then(|v| v.as_u64())
                                        .unwrap_or(20)
                                        .clamp(1, 100)
                                        as usize;
                                    let idle = args
                                        .get("idle_minutes")
                                        .and_then(|v| v.as_u64())
                                        .unwrap_or(60)
                                        .min(u64::from(u32::MAX))
                                        as u32;
                                    match remind_me_core::candidates::due_now(
                                        &store, since, idle, limit,
                                    ) {
                                        Ok(dialogs) => text(
                                            json!({ "enabled": true, "since": since, "dialogs": dialogs }),
                                        ),
                                        Err(e) => fail(e.to_string()),
                                    }
                                }
                            },
                            "add" => match serde_json::from_value::<
                                remind_me_core::candidates::CandidateInput,
                            >(args.clone())
                            {
                                Ok(input) => match remind_me_core::candidates::since_from_env() {
                                    Ok(Some(since)) => {
                                        match remind_me_core::candidates::add_since(
                                            &store,
                                            &input,
                                            Some(since),
                                        ) {
                                            Ok(added) => {
                                                text(serde_json::to_value(added).unwrap())
                                            }
                                            Err(e) => fail(e.to_string()),
                                        }
                                    }
                                    Ok(None) => fail(
                                        "candidate scanning is off: REMIND_ME_CANDIDATES_SINCE is not set"
                                            .to_string(),
                                    ),
                                    Err(e) => fail(e.to_string()),
                                },
                                Err(e) => fail(format!("invalid candidate: {e}")),
                            },
                            "scanned" => {
                                let field = |k: &str| {
                                    args.get(k)
                                        .and_then(|v| v.as_str())
                                        .filter(|s| !s.trim().is_empty())
                                };
                                match (field("dialog_id"), field("revision")) {
                                    (Some(dialog_id), Some(revision)) => {
                                        match remind_me_core::candidates::since_from_env() {
                                            Ok(Some(since)) => {
                                                match remind_me_core::candidates::mark_scanned(
                                                    &store,
                                                    dialog_id,
                                                    revision,
                                                    Some(since),
                                                ) {
                                                    Ok(()) => text(
                                                        json!({ "scanned": dialog_id, "revision": revision }),
                                                    ),
                                                    Err(e) => fail(e.to_string()),
                                                }
                                            }
                                            Ok(None) => fail(
                                                "candidate scanning is off: REMIND_ME_CANDIDATES_SINCE is not set"
                                                    .to_string(),
                                            ),
                                            Err(e) => fail(e.to_string()),
                                        }
                                    }
                                    _ => fail("scanned needs dialog_id and revision".to_string()),
                                }
                            }
                            other => {
                                fail(format!("unknown action {other:?}: use due, add or scanned"))
                            }
                        }
                    }
                    "remind_me_skeleton_write" => {
                        let parsed: std::result::Result<remind_me_core::SkeletonWriteInput, _> =
                            serde_json::from_value(args.clone());
                        match parsed {
                            Ok(input) => {
                                match remind_me_core::skeleton::write_skeleton(&store, &input) {
                                    Ok(written) => {
                                        json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&written).unwrap() }] })
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("Skeleton write error: {}", e) }] })
                                    }
                                }
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid skeleton input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_skeleton_read" => {
                        let capture_id = args
                            .get("capture_id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        // An empty `node` is treated as absent rather than as a
                        // node named "": a client that sends the field
                        // unconditionally should get the diagram, not a
                        // not-found for a node nobody could have written.
                        let node = args
                            .get("node")
                            .and_then(|v| v.as_str())
                            .filter(|n| !n.trim().is_empty());
                        match node {
                            Some(node) => {
                                match remind_me_core::skeleton::node_slice(&store, capture_id, node)
                                {
                                    Ok(Some(slice)) => {
                                        json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&slice).unwrap() }] })
                                    }
                                    Ok(None) => {
                                        json!({ "content": [{ "type": "text", "text": format!("No node {:?} in the skeleton for capture {:?}.", node, capture_id) }] })
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("Skeleton read error: {}", e) }] })
                                    }
                                }
                            }
                            None => {
                                match remind_me_core::skeleton::read_skeleton(&store, capture_id) {
                                    Ok(Some(skeleton)) => {
                                        json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&skeleton).unwrap() }] })
                                    }
                                    Ok(None) => {
                                        json!({ "content": [{ "type": "text", "text": format!("No skeleton for capture {:?}. Write one with remind_me_skeleton_write.", capture_id) }] })
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("Skeleton read error: {}", e) }] })
                                    }
                                }
                            }
                        }
                    }
                    "remind_me_source" => {
                        let memory_id =
                            args.get("memory_id").and_then(|v| v.as_str()).unwrap_or("");
                        let include_sensitive = args
                            .get("include_sensitive")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        match remind_me_core::archive::source_for(
                            &store,
                            memory_id,
                            include_sensitive,
                        ) {
                            Ok(Some(found)) => {
                                json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&found).unwrap() }] })
                            }
                            // One message for every "nothing to show" case, on
                            // purpose. Distinguishing "retention was off" from
                            // "this memory is sensitive" would let a caller
                            // probe the sensitive flag of memories it is being
                            // refused, which is the one thing the refusal is
                            // for.
                            Ok(None) => {
                                json!({ "content": [{ "type": "text", "text": format!(
                                    "No archived source for memory {:?}. Raw retention is only recorded for file imports made while REMIND_ME_ARCHIVE_DIR was set.",
                                    memory_id
                                ) }] })
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Source lookup error: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_normalize_batch" => {
                        let input: NormalizeBatchInput = serde_json::from_value(args)
                            .unwrap_or(NormalizeBatchInput { batch_size: 20 });
                        match normalize::unnormalized_batch(&store, &input) {
                            Ok(batch) => {
                                json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&batch).unwrap() }] })
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Normalize batch error: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_api_key" => {
                        use remind_me_core::api_keys;
                        let action = args
                            .get("action")
                            .and_then(Value::as_str)
                            .unwrap_or("list")
                            .to_string();
                        let name = args
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        match action.as_str() {
                            "list" => {
                                json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&api_keys::list_keys()).unwrap() }] })
                            }
                            "issue" => {
                                let scope = args
                                    .get("scope")
                                    .and_then(Value::as_str)
                                    .unwrap_or(api_keys::SCOPE_READ);
                                // An admin key is minted on the host only, by
                                // `rusty-remind-me admin api-key` (card #1696).
                                let minted = if scope == api_keys::SCOPE_ADMIN {
                                    Err(api_keys::ApiKeyError::Invalid(
                                        "an admin key is issued only on the host: rusty-remind-me admin api-key '{\"action\":\"issue\",\"name\":\"…\",\"scope\":\"admin\"}'".to_string(),
                                    ))
                                } else {
                                    api_keys::create_key(&name, scope)
                                };
                                match minted {
                                    // The only time the plaintext exists in
                                    // readable form anywhere. Said plainly,
                                    // because a caller who does not copy it
                                    // now cannot recover it later.
                                    Ok(plaintext) => {
                                        json!({ "content": [{ "type": "text", "text": format!(
                                        "Issued API key '{}' (scope={}).\n\n{}\n\nThis is the only time this key is shown — only its hash is stored. Copy it now; if lost, revoke it and issue another.",
                                        name, scope, plaintext
                                    ) }] })
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("Could not issue key: {}", e) }] })
                                    }
                                }
                            }
                            "revoke" => match api_keys::revoke_key(&name) {
                                Ok(true) => {
                                    json!({ "content": [{ "type": "text", "text": format!("Revoked API key '{}'.", name) }] })
                                }
                                // Distinct from success: reporting a revoke
                                // that did nothing would leave the caller
                                // believing a key they cannot see is gone.
                                Ok(false) => {
                                    json!({ "content": [{ "type": "text", "text": format!("No API key named '{}'. Nothing was revoked.", name) }] })
                                }
                                Err(e) => {
                                    json!({ "isError": true, "content": [{ "type": "text", "text": format!("Could not revoke key: {}", e) }] })
                                }
                            },
                            other => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Unknown action '{}'; expected issue, list, or revoke.", other) }] })
                            }
                        }
                    }
                    "remind_me_reminders_ics_url" => {
                        // The path is always returned; the full URL only when
                        // there is an HTTP surface to serve it from. A stdio-only
                        // connection has none, and inventing a base would hand
                        // back a URL that silently never resolves.
                        let token = remind_me_core::ics::resolve_ics_token();
                        let feed_path = remind_me_core::ics::feed_path(&token);
                        let status = remind_me_core::pid::pid_file_path(&store)
                            .ok()
                            .map(|path| remind_me_core::pid::dashboard_status(&path));
                        let text = match status.filter(|s| s.running).and_then(|s| s.url) {
                            Some(base) => format!("{}{}", base.trim_end_matches('/'), feed_path),
                            None => format!(
                                "No HTTP surface is currently active to serve the reminders \
                                 calendar feed. Start the dashboard (`rusty-remind-me api`) and \
                                 call this tool again for the full URL. Feed path once running: {}",
                                feed_path
                            ),
                        };
                        json!({ "content": [{ "type": "text", "text": text }] })
                    }
                    "remind_me_set_reminder" => {
                        match serde_json::from_value::<SetReminderInput>(args) {
                            Ok(input) => match remind_me_core::reminders::set_reminder(
                                &store,
                                &input.memory_id,
                                input.remind_at.as_deref(),
                            ) {
                                Ok(outcome) => {
                                    json!({ "content": [{ "type": "text", "text": match format {
    ResponseFormat::Json => serde_json::to_string_pretty(&outcome).unwrap(),
    ResponseFormat::Markdown => render::set_reminder_outcome(&outcome),
} }] })
                                }
                                Err(e) => {
                                    json!({ "isError": true, "content": [{ "type": "text", "text": format!("Set reminder error: {}", e) }] })
                                }
                            },
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid set_reminder input: {}. memory_id is required.", e) }] })
                            }
                        }
                    }
                    "remind_me_list_reminders" => {
                        let input: ListRemindersInput =
                            serde_json::from_value(args).unwrap_or_default();
                        let limit = input.limit.clamp(REMINDER_LIMIT_MIN, REMINDER_LIMIT_MAX);
                        match remind_me_core::reminders::list_reminders(&store, input.when, limit) {
                            Ok(memories) => {
                                let text = match input.response_format {
                                    ResponseFormat::Json => json!({
                                        "count": memories.len(),
                                        "memories": memories,
                                    })
                                    .to_string(),
                                    ResponseFormat::Markdown => {
                                        remind_me_core::reminders::render_memories_markdown(
                                            &memories,
                                        )
                                    }
                                };
                                json!({ "content": [{ "type": "text", "text": text }] })
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("List reminders error: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_digest" => {
                        let mut input: DigestInput =
                            serde_json::from_value(args).unwrap_or(DigestInput {
                                since_days: digest::DEFAULT_SINCE_DAYS,
                                response_format: Default::default(),
                            });
                        input.since_days = input
                            .since_days
                            .clamp(digest::DIGEST_SINCE_DAYS_MIN, digest::DIGEST_SINCE_DAYS_MAX);
                        match digest::build_digest(&store, input.since_days) {
                            Ok(data) => {
                                let text = match input.response_format {
                                    ResponseFormat::Json => {
                                        serde_json::to_string_pretty(&data).unwrap()
                                    }
                                    ResponseFormat::Markdown => digest::render_markdown(&data),
                                };
                                json!({ "content": [{ "type": "text", "text": text }] })
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Digest error: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_contradiction_candidates" => {
                        let mut input: ContradictionCandidatesInput = serde_json::from_value(args)
                            .unwrap_or(ContradictionCandidatesInput {
                                limit: 20,
                                after_a: None,
                                after_b: None,
                            });
                        input.limit = input
                            .limit
                            .clamp(CONTRADICTION_LIMIT_MIN, CONTRADICTION_LIMIT_MAX);
                        match input.cursor() {
                            // A half cursor is refused, not ignored: paging
                            // from the start while the caller believes it is
                            // resuming is the same invisible-no-progress
                            // failure the cursor exists to fix.
                            Err(message) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": message }] })
                            }
                            Ok(cursor) => {
                                match contradictions::candidates(&store, input.limit, cursor) {
                                    Ok(result) => {
                                        json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&result).unwrap() }] })
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("Contradiction candidates error: {}", e) }] })
                                    }
                                }
                            }
                        }
                    }
                    "remind_me_history" => match serde_json::from_value::<HistoryInput>(args) {
                        Ok(mut input) => {
                            input.limit = input.limit.clamp(HISTORY_LIMIT_MIN, HISTORY_LIMIT_MAX);
                            if !history::memory_is_live(&store, &input.memory_id).unwrap_or(false) {
                                json!({ "content": [{ "type": "text", "text": format!("Memory '{}' not found.", input.memory_id) }] })
                            } else {
                                match history::history(&store, &input.memory_id, input.limit) {
                                    Ok(revisions) => {
                                        let text = match input.response_format {
                                            // The reference's JSON branch is an
                                            // envelope, not the bare array this
                                            // used to emit -- `count` saves a
                                            // caller re-deriving what the
                                            // producer already knew.
                                            ResponseFormat::Json => {
                                                serde_json::to_string_pretty(&json!({
                                                    "memory_id": input.memory_id,
                                                    "count": revisions.len(),
                                                    "revisions": revisions,
                                                }))
                                                .unwrap()
                                            }
                                            ResponseFormat::Markdown => {
                                                history::render_revisions_markdown(
                                                    &input.memory_id,
                                                    &revisions,
                                                )
                                            }
                                        };
                                        json!({ "content": [{ "type": "text", "text": text }] })
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("History error: {}", e) }] })
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid history input: {}", e) }] })
                        }
                    },
                    "remind_me_revert" => match serde_json::from_value::<RevertInput>(args) {
                        Ok(input) => match history::revert(
                            &store,
                            &input.memory_id,
                            input.revision_id,
                            input.reason.as_deref(),
                        ) {
                            Ok(outcome) => {
                                json!({ "content": [{ "type": "text", "text": match format {
    ResponseFormat::Json => serde_json::to_string_pretty(&outcome).unwrap(),
    ResponseFormat::Markdown => render::revert_outcome(&outcome),
} }] })
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Revert error: {}", e) }] })
                            }
                        },
                        Err(e) => {
                            json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid revert input: {}", e) }] })
                        }
                    },
                    "remind_me_save_search" => {
                        match serde_json::from_value::<SaveSearchInput>(args) {
                            Ok(input) => match saved_searches::save_search(&store, &input) {
                                Ok(saved) => {
                                    json!({ "content": [{ "type": "text", "text": match format {
    ResponseFormat::Json => serde_json::to_string_pretty(&saved).unwrap(),
    ResponseFormat::Markdown => render::saved_search(&saved),
} }] })
                                }
                                Err(e) => {
                                    json!({ "isError": true, "content": [{ "type": "text", "text": format!("Save search error: {}", e) }] })
                                }
                            },
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid save_search input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_list_saved_searches" => {
                        match saved_searches::list_saved_searches(&store) {
                            Ok(searches) => {
                                json!({ "content": [{ "type": "text", "text": match format {
    ResponseFormat::Json => serde_json::to_string_pretty(&searches).unwrap(),
    ResponseFormat::Markdown => render::saved_search_list(&searches),
} }] })
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("List saved searches error: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_run_saved_search" => {
                        match serde_json::from_value::<SavedSearchNameInput>(args) {
                            Ok(input) => {
                                match saved_searches::get_saved_search(&store, &input.name) {
                                    Ok(Some(saved)) => {
                                        match saved_searches::run_saved_search(&store, &saved) {
                                            Ok(results) => {
                                                json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&results).unwrap() }] })
                                            }
                                            Err(e) => {
                                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Run saved search error: {}", e) }] })
                                            }
                                        }
                                    }
                                    // A missing name is a caller mistake with an
                                    // obvious remedy, not a server error — same
                                    // posture the reference takes.
                                    Ok(None) => {
                                        json!({ "content": [{ "type": "text", "text": format!("Saved search '{}' not found.", input.name) }] })
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("Run saved search error: {}", e) }] })
                                    }
                                }
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid run_saved_search input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_pin_saved_search" => {
                        match serde_json::from_value::<SavedSearchNameInput>(args) {
                            Ok(input) => {
                                match saved_searches::pin_saved_search(&store, &input.name) {
                                    Ok(Some(saved)) => {
                                        json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&saved).unwrap() }] })
                                    }
                                    Ok(None) => {
                                        json!({ "content": [{ "type": "text", "text": format!("Saved search '{}' not found.", input.name) }] })
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("Pin saved search error: {}", e) }] })
                                    }
                                }
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid pin input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_answer_pinned" => {
                        match serde_json::from_value::<AnswerPinnedInput>(args) {
                            Ok(input) => match saved_searches::answer_pinned(&store, &input) {
                                Ok(saved) => {
                                    json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&saved).unwrap() }] })
                                }
                                Err(e) => {
                                    json!({ "isError": true, "content": [{ "type": "text", "text": format!("Answer pinned question error: {}", e) }] })
                                }
                            },
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid answer input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_list_stale_pinned" => match saved_searches::stale_report(&store) {
                        Ok(report) => {
                            json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&json!({
                                "count": report.stale.len(),
                                "checked_at": report.checked_at,
                                "stale": report.stale,
                            })).unwrap() }] })
                        }
                        Err(e) => {
                            json!({ "isError": true, "content": [{ "type": "text", "text": format!("List stale pinned error: {}", e) }] })
                        }
                    },
                    "remind_me_delete_saved_search" => {
                        match serde_json::from_value::<SavedSearchNameInput>(args) {
                            Ok(input) => {
                                match saved_searches::delete_saved_search(&store, &input.name) {
                                    Ok(true) => {
                                        json!({ "content": [{ "type": "text", "text": format!("Saved search '{}' deleted.", input.name) }] })
                                    }
                                    Ok(false) => {
                                        json!({ "content": [{ "type": "text", "text": format!("Saved search '{}' not found.", input.name) }] })
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("Delete saved search error: {}", e) }] })
                                    }
                                }
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid delete_saved_search input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_undo_import" => {
                        // Unlike the batch readers, a malformed input is
                        // rejected rather than defaulted: there is no safe
                        // default for *which* import to destroy, and guessing
                        // one is how you delete the wrong thing.
                        match serde_json::from_value::<UndoImportInput>(args) {
                            Ok(mut input) => {
                                input.limit = input
                                    .limit
                                    .clamp(UNDO_IMPORT_LIMIT_MIN, UNDO_IMPORT_LIMIT_MAX);
                                match undo_import::undo_import(&store, &input) {
                                    Ok(result) => {
                                        json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&result).unwrap() }] })
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("Undo import error: {}", e) }] })
                                    }
                                }
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid undo_import input: {}. import_kind must be one of chat, dbs, mempalace.", e) }] })
                            }
                        }
                    }
                    "remind_me_recalibrate_candidates" => {
                        // Same clamp-don't-reject posture as the other batch
                        // readers here: an out-of-range limit is a caller
                        // mistake with an obvious right answer, and refusing
                        // costs a round trip to learn a bound the schema
                        // already advertises.
                        let mut input: RecalibrateCandidatesInput = serde_json::from_value(args)
                            .unwrap_or(RecalibrateCandidatesInput { limit: 20 });
                        input.limit = input
                            .limit
                            .clamp(RECALIBRATE_LIMIT_MIN, RECALIBRATE_LIMIT_MAX);
                        match recalibrate::candidates(&store, &input) {
                            Ok(batch) => {
                                json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&batch).unwrap() }] })
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Recalibrate candidates error: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_normalize_apply" => {
                        let input: Result<NormalizeApplyInput, _> = serde_json::from_value(args);
                        match input {
                            Ok(apply_input) => {
                                if apply_input.normalizations.len() < NORMALIZE_APPLY_MIN
                                    || apply_input.normalizations.len() > NORMALIZE_APPLY_MAX
                                {
                                    json!({ "isError": true, "content": [{ "type": "text", "text": format!("normalizations must hold {}..={} entries", NORMALIZE_APPLY_MIN, NORMALIZE_APPLY_MAX) }] })
                                } else {
                                    match normalize::apply_normalizations(&store, &apply_input) {
                                        Ok(result) => {
                                            json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&result).unwrap() }] })
                                        }
                                        Err(e) => {
                                            json!({ "isError": true, "content": [{ "type": "text", "text": format!("Normalize apply error: {}", e) }] })
                                        }
                                    }
                                }
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid normalize apply input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_entity_traverse" => {
                        let input: Result<EntityTraverseInput, _> = serde_json::from_value(args);
                        match input {
                            Ok(traverse_input) => {
                                match entity::traverse_from_name(&store, &traverse_input) {
                                    Ok(result) => {
                                        json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&result).unwrap() }] })
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("Entity traverse error: {}", e) }] })
                                    }
                                }
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid entity traverse input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_wiki_write" => {
                        let slug = args.get("slug").and_then(|v| v.as_str()).unwrap_or("");
                        let title = args.get("title").and_then(|v| v.as_str()).unwrap_or("");
                        let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
                        let log_note = args.get("log_note").and_then(|v| v.as_str());
                        // The slug is derived from the title now that files are
                        // canonical: a caller-supplied slug disagreeing with the
                        // title would name a file the index could not find. A
                        // `slug` argument is still tolerated as the title when
                        // none is given, so an older caller is not broken.
                        let title = if title.is_empty() { slug } else { title };
                        let expect = remind_me_core::version::field(&args)
                            .and_then(|raw| remind_me_core::version::Expect::parse(raw, true));
                        let written = expect.as_ref().map(|expect| {
                            self.wiki.write_page_if(
                                &store,
                                title,
                                content,
                                log_note,
                                expect.as_ref(),
                            )
                        });
                        match written {
                            Err(e) => contract_error(
                                "invalid_input",
                                &e.to_string(),
                                "pass the version remind_me_wiki_read returned, or \"absent\" to create only",
                                json!({}),
                            ),
                            Ok(written) => match written {
                            Ok(Ok(outcome)) => {
                                json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&outcome).unwrap() }] })
                            }
                            Ok(Err(_)) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("'{}' is a reserved system page and cannot be written directly", title) }] })
                            }
                            Err(remind_me_core::db::StoreError::Conflict { current_version }) => {
                                let updated_at = remind_me_core::wiki::get_wiki_page(
                                    &store,
                                    &remind_me_core::wiki_import::slugify(title),
                                )
                                .ok()
                                .flatten()
                                .map(|p| p.updated_at);
                                version_conflict(&current_version, updated_at.as_deref(), "remind_me_wiki_read")
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Wiki write error: {}", e) }] })
                            }
                            },
                        }
                    }
                    "remind_me_wiki_read" => {
                        let slug = args.get("slug").and_then(|v| v.as_str()).unwrap_or("");
                        match self.wiki.read_page(&store, slug) {
                            Ok(Some(page)) => {
                                // A failed check reads as unchecked rather than
                                // failing the read: the page itself is fine.
                                let staleness =
                                    remind_me_core::staleness::wiki_page_staleness(&store, &page)
                                        .unwrap_or_else(|e| {
                                            eprintln!("wiki stale check failed for {slug}: {e}");
                                            remind_me_core::staleness::Staleness::unchecked()
                                        });
                                let mut body = json!(page);
                                body["version"] =
                                    json!(remind_me_core::version::of_text(&page.content));
                                body["stale"] = json!(staleness.stale);
                                body["new_evidence"] = json!(staleness.new_evidence);
                                json!({ "content": [{ "type": "text", "text": match format {
    ResponseFormat::Json => serde_json::to_string_pretty(&body).unwrap(),
    ResponseFormat::Markdown => format!(
        "{}\n\nversion: `{}`",
        render::wiki_page(&page, &staleness),
        body["version"].as_str().unwrap_or_default()
    ),
} }] })
                            }
                            Ok(None) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": "Wiki page not found" }] })
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Wiki read error: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_wiki_import" => {
                        let dir = args.get("dir").and_then(|v| v.as_str()).unwrap_or("");
                        let recursive = args
                            .get("recursive")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(true);
                        match wiki_import::import_wiki_dir(
                            &store,
                            std::path::Path::new(dir),
                            recursive,
                        ) {
                            Ok(report) => {
                                let imported: Vec<_> = report.imported.iter().map(|p| json!({
                                    "slug": p.slug, "title": p.title, "topic": p.topic, "path": p.path
                                })).collect();
                                let skipped: Vec<_> = report
                                    .skipped
                                    .iter()
                                    .map(|(path, reason)| {
                                        json!({
                                            "path": path, "reason": reason
                                        })
                                    })
                                    .collect();
                                json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&json!({
                                    "imported_count": imported.len(),
                                    "skipped_count": skipped.len(),
                                    "imported": imported,
                                    "skipped": skipped
                                })).unwrap() }] })
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Wiki import error: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_reclassify" => {
                        let input: Result<ReclassifyInput, _> = serde_json::from_value(args);
                        match input {
                            Ok(rc) => {
                                let count = rc.classifications.len();
                                if !(RECLASSIFY_BATCH_MIN..=RECLASSIFY_BATCH_MAX).contains(&count) {
                                    json!({ "isError": true, "content": [{ "type": "text", "text": format!("`classifications` must hold {}..={} items, got {}", RECLASSIFY_BATCH_MIN, RECLASSIFY_BATCH_MAX, count) }] })
                                } else if let Err(e) = remind_me_core::resolve::validate_reclassify(
                                    &store,
                                    &rc.classifications,
                                ) {
                                    json!({ "isError": true, "content": [{ "type": "text", "text": store_error_text("Reclassify error", &e) }] })
                                } else {
                                    match queries::reclassify_memories(&store, &rc) {
                                        Ok(outcome) => {
                                            json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&outcome).unwrap() }] })
                                        }
                                        Err(e) => {
                                            json!({ "isError": true, "content": [{ "type": "text", "text": format!("Reclassify error: {}", e) }] })
                                        }
                                    }
                                }
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid reclassify input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_reclassify_batch" => {
                        let input: Result<ReclassifyBatchInput, _> = serde_json::from_value(args);
                        match input {
                            Ok(batch) => match queries::unclassified_batch(&store, &batch) {
                                Ok(result) => {
                                    json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&result).unwrap() }] })
                                }
                                Err(e) => {
                                    json!({ "isError": true, "content": [{ "type": "text", "text": format!("Reclassify batch error: {}", e) }] })
                                }
                            },
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid batch input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_feedback" => {
                        let input: Result<FeedbackInput, _> = serde_json::from_value(args);
                        match input {
                            Ok(fb) => match vitality::record_feedback(
                                &store,
                                &fb.memory_id,
                                fb.signal,
                                fb.query.as_deref(),
                            ) {
                                Ok(Some(v)) => {
                                    let body = json!({
                                        "memory_id": fb.memory_id,
                                        "signal": fb.signal,
                                        "vitality": v
                                    });
                                    json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&body).unwrap() }] })
                                }
                                Ok(None) => {
                                    json!({ "isError": true, "content": [{ "type": "text", "text": format!("Memory `{}` not found", fb.memory_id) }] })
                                }
                                Err(e) => {
                                    json!({ "isError": true, "content": [{ "type": "text", "text": format!("Feedback error: {}", e) }] })
                                }
                            },
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid feedback input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_backup" => match backup::create_backup(&store, "manual") {
                        Ok(outcome) => {
                            json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&outcome).unwrap() }] })
                        }
                        Err(e) => {
                            json!({ "isError": true, "content": [{ "type": "text", "text": format!("Backup error: {}", e) }] })
                        }
                    },
                    "remind_me_annotate" => {
                        let input: Result<AnnotateInput, _> = serde_json::from_value(args);
                        match input {
                            Ok(annotate_input) => {
                                let count = annotate_input.annotations.len();
                                if !(ANNOTATE_BATCH_MIN..=ANNOTATE_BATCH_MAX).contains(&count) {
                                    json!({ "isError": true, "content": [{ "type": "text", "text": format!("`annotations` must hold {}..={} items, got {}", ANNOTATE_BATCH_MIN, ANNOTATE_BATCH_MAX, count) }] })
                                } else {
                                    match queries::annotate_memories(&store, &annotate_input) {
                                        Ok(outcome) => {
                                            json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&outcome).unwrap() }] })
                                        }
                                        Err(e) => {
                                            json!({ "isError": true, "content": [{ "type": "text", "text": format!("Annotate error: {}", e) }] })
                                        }
                                    }
                                }
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid annotate input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_vitality_report" => match vitality::build_vitality_report(&store) {
                        Ok(report) => {
                            // The one reference model that defaults to JSON
                            // (`VitalityReportInput`, models.py:1653), so the
                            // default here was already right -- by absence
                            // rather than intent. Markdown was simply
                            // unreachable; now it is opt-in, matching.
                            let text = match format_or(&args, ResponseFormat::Json) {
                                ResponseFormat::Json => {
                                    serde_json::to_string_pretty(&report).unwrap()
                                }
                                ResponseFormat::Markdown => render::vitality_report(&report),
                            };
                            json!({ "content": [{ "type": "text", "text": text }] })
                        }
                        Err(e) => {
                            json!({ "isError": true, "content": [{ "type": "text", "text": format!("Vitality report error: {}", e) }] })
                        }
                    },
                    "remind_me_wiki_load" => {
                        let token_budget = args
                            .get("token_budget")
                            .and_then(|v| v.as_u64())
                            .map(|v| v as usize)
                            .unwrap_or(0);
                        let include_index = args
                            .get("include_index")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(true);
                        match self.wiki.load(&store, token_budget, include_index) {
                            Ok(loaded) if loaded.pages_included == 0 => {
                                json!({ "content": [{ "type": "text", "text": "_The wiki is empty._ Synthesise pages from raw memories with `remind_me_wiki_compile`." }] })
                            }
                            Ok(loaded) => {
                                json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&loaded).unwrap() }] })
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Wiki load error: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_wiki_compile" if args.get("since").is_some_and(|v| !v.is_null()) => {
                        wiki_since(&store, &args)
                    }
                    "remind_me_wiki_compile" => {
                        let limit = args
                            .get("limit")
                            .and_then(|v| v.as_u64())
                            .map(|v| v as usize)
                            .unwrap_or(20)
                            .clamp(1, 100);
                        let mark_integrated = args
                            .get("mark_integrated")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let through = match args.get("through") {
                            None | Some(Value::Null) => Ok(None),
                            Some(value) => value.as_str().map(Some).ok_or(()),
                        };
                        match through {
                            Err(()) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": "Wiki compile error: `through` must be the string a brief returned" }] })
                            }
                            Ok(through) => {
                                match self.wiki.compile(&store, limit, mark_integrated, through) {
                                    Ok(outcome) => {
                                        json!({ "content": [{ "type": "text", "text": match format {
    ResponseFormat::Json => serde_json::to_string_pretty(&outcome).unwrap(),
    ResponseFormat::Markdown => render::wiki_compile(&outcome),
} }] })
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("Wiki compile error: {}", e) }] })
                                    }
                                }
                            }
                        }
                    }
                    "remind_me_wiki_search" => {
                        let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                        let limit = args
                            .get("limit")
                            .and_then(|v| v.as_u64())
                            .map(|v| v as usize)
                            .unwrap_or(wiki::WIKI_SEARCH_LIMIT_DEFAULT);
                        if query.is_empty() {
                            json!({ "isError": true, "content": [{ "type": "text", "text": "`query` is required" }] })
                        } else {
                            match self.wiki.search_pages(&store, query, limit) {
                                Ok(hits) => {
                                    let body = json!({ "count": hits.len(), "results": hits });
                                    json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&body).unwrap() }] })
                                }
                                Err(e) => {
                                    json!({ "isError": true, "content": [{ "type": "text", "text": format!("Wiki search error: {}", e) }] })
                                }
                            }
                        }
                    }
                    "remind_me_wiki_list" => match self.wiki.list_pages(&store) {
                        Ok(pages) => {
                            // The reference's `WikiListInput` defaults to
                            // MARKDOWN (models.py:1547); this had no field at
                            // all and always returned JSON. Read from raw args
                            // rather than adding an input model, because that is
                            // all this arm has ever taken.
                            let text = match format_or(&args, ResponseFormat::Markdown) {
                                ResponseFormat::Json => {
                                    let body = json!({ "count": pages.len(), "pages": pages });
                                    serde_json::to_string_pretty(&body).unwrap()
                                }
                                ResponseFormat::Markdown => render::wiki_page_list(&pages),
                            };
                            json!({ "content": [{ "type": "text", "text": text }] })
                        }
                        Err(e) => {
                            json!({ "isError": true, "content": [{ "type": "text", "text": format!("Wiki list error: {}", e) }] })
                        }
                    },
                    "remind_me_wiki_delete" => {
                        let title = args.get("title").and_then(|v| v.as_str()).unwrap_or("");
                        if title.is_empty() {
                            json!({ "isError": true, "content": [{ "type": "text", "text": "`title` is required" }] })
                        } else {
                            match self.wiki.delete_page(&store, title) {
                                Ok(WikiDeleteOutcome::Deleted) => {
                                    json!({ "content": [{ "type": "text", "text": format!("Wiki page '{}' deleted", title) }] })
                                }
                                Ok(WikiDeleteOutcome::NotFound) => {
                                    json!({ "isError": true, "content": [{ "type": "text", "text": format!("Wiki page '{}' not found", title) }] })
                                }
                                Ok(WikiDeleteOutcome::Reserved) => {
                                    json!({ "isError": true, "content": [{ "type": "text", "text": format!("'{}' is a reserved system page and cannot be deleted", title) }] })
                                }
                                Err(e) => {
                                    json!({ "isError": true, "content": [{ "type": "text", "text": format!("Wiki delete error: {}", e) }] })
                                }
                            }
                        }
                    }
                    "remind_me_stats" => {
                        // `unwrap_or_default` rather than erroring on a bad
                        // payload: the only field is optional, so an absent or
                        // malformed body still has one sensible reading.
                        let input: MemoryStatsInput =
                            serde_json::from_value(args).unwrap_or_default();
                        match stats::collect(&store) {
                            Ok(s) => {
                                let text = match input.response_format {
                                    ResponseFormat::Json => {
                                        serde_json::to_string_pretty(&s).unwrap()
                                    }
                                    ResponseFormat::Markdown => stats::render_markdown(&s),
                                };
                                json!({ "content": [{ "type": "text", "text": text }] })
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Stats error: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_consolidate" => {
                        let input: Result<ConsolidateInput, _> = serde_json::from_value(args);
                        match input {
                            Ok(consolidate_input) => {
                                match consolidate(&store, &consolidate_input) {
                                    Ok(report) => {
                                        json!({ "content": [{ "type": "text", "text": serde_json::to_string_pretty(&report).unwrap() }] })
                                    }
                                    Err(e) => {
                                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("Consolidate error: {}", e) }] })
                                    }
                                }
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Invalid consolidate input: {}", e) }] })
                            }
                        }
                    }
                    "remind_me_resolve" => {
                        let memory_id = args.get("memory_id").and_then(Value::as_str).unwrap_or("");
                        let outcome = args.get("outcome").and_then(Value::as_str);
                        let review = args.get("review").and_then(Value::as_str);
                        let note = args.get("note").and_then(Value::as_str);
                        // Present means "link": a blank, null or non-string id
                        // is refused rather than read as an unlinked resolve.
                        let superseded_by = match args.get("superseded_by") {
                            None => Ok(None),
                            Some(Value::String(id)) => Ok(Some(id.as_str())),
                            Some(_) => Err(remind_me_core::db::StoreError::Invalid(
                                "`superseded_by` must be a memory id string".to_string(),
                            )),
                        };
                        let resolved = match (outcome, review, superseded_by) {
                            (_, _, Err(e)) => Err(e),
                            (Some(outcome), None, Ok(None)) => {
                                remind_me_core::resolve::resolve_memory(
                                    &store, memory_id, outcome, note,
                                )
                                .map(|m| m.map(|m| (m, format!("resolved as {outcome}"))))
                            }
                            (Some(outcome), None, Ok(Some(replacement))) => {
                                remind_me_core::resolve::resolve_memory_superseded_by(
                                    &store,
                                    memory_id,
                                    outcome,
                                    note,
                                    replacement,
                                )
                                .map(|m| m.map(|m| (m, format!("resolved as {outcome}"))))
                            }
                            (None, Some(_), Ok(Some(_))) => {
                                Err(remind_me_core::db::StoreError::Invalid(
                                    "`superseded_by` goes only with outcome `superseded`"
                                        .to_string(),
                                ))
                            }
                            (None, Some(review), Ok(None)) => {
                                remind_me_core::review::record_review(
                                    &store, memory_id, review, note,
                                )
                                .map(|m| m.map(|m| (m, format!("reviewed: {review}"))))
                            }
                            _ => Err(remind_me_core::db::StoreError::Invalid(
                                "pass exactly one of `outcome` and `review`".to_string(),
                            )),
                        };
                        match resolved {
                            Ok(Some((mem, done))) => {
                                let hint = outcome.and_then(|o| {
                                    remind_me_core::resolve::dead_end_hint(o, &mem.id)
                                });
                                let text = match format {
                                    ResponseFormat::Json => {
                                        let mut body = json!(mem);
                                        if let Some(hint) = &hint {
                                            body["dead_end_hint"] = json!(hint);
                                        }
                                        serde_json::to_string_pretty(&body).unwrap_or_default()
                                    }
                                    ResponseFormat::Markdown => {
                                        let tail =
                                            hint.map(|h| format!("\n\n{h}")).unwrap_or_default();
                                        format!("✓ Memory `{}` {}.{tail}", mem.id, done)
                                    }
                                };
                                json!({ "content": [{ "type": "text", "text": text }] })
                            }
                            Ok(None) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": format!("Memory `{}` not found", memory_id) }] })
                            }
                            Err(e) => {
                                json!({ "isError": true, "content": [{ "type": "text", "text": store_error_text("Resolve error", &e) }] })
                            }
                        }
                    }
                    _ => {
                        json!({ "isError": true, "content": [{ "type": "text", "text": format!("Unknown tool: {}", tool_name) }] })
                    }
                };
                if result
                    .get("isError")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    span.mark_error();
                }
                // Recorded for failed calls too. A tool that errors still
                // consumed time and still says something about how the
                // server is being used; counting only successes would make a
                // wholly broken tool look like an unused one.
                remind_me_core::metrics::record_tool_call(
                    tool_name,
                    started.elapsed().as_secs_f64(),
                );

                let mut result = result;
                // Surfaces once, on whatever tool call happens to be first
                // after startup, then clears — matching the reference's own
                // one-shot startup notice, attached centrally here rather
                // than duplicated per handler since this dispatch has a
                // single point every tool call already passes through.
                if let Some(notice) = updater::pop_update_notice() {
                    if let Some(content) = result.get_mut("content").and_then(|c| c.as_array_mut())
                    {
                        content.push(json!({ "type": "text", "text": notice }));
                    }
                }

                Some(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "result": result
                }))
            }
            _ => {
                let req_id = id.unwrap_or(json!(1));
                Some(json!({
                    "jsonrpc": "2.0",
                    "id": req_id,
                    "error": {
                        "code": -32601,
                        "message": "Method not found"
                    }
                }))
            }
        }
    }

    pub fn run_stdio_loop(&self) -> io::Result<()> {
        run_stdio(self)
    }
}

/// The tool profile a request runs under.
///
/// In this crate's own unit tests an unset profile means the whole surface:
/// they exercise tools from every group and are not about profiles. The
/// default, and each narrowed profile, are tested through the public API in
/// `tests/tool_profiles_test.rs`, a separate binary built without this.
fn request_profile() -> String {
    #[cfg(test)]
    if remind_me_core::daemon::session::var(remind_me_core::tool_profiles::TOOL_PROFILE_ENV)
        .is_none()
    {
        return "full".to_string();
    }
    remind_me_core::tool_profiles::configured_profile()
}

/// Why `tool` is refused under `profile`, naming the group it is in and the
/// setting that turns it on: the client's `profile` in `clients.json` when
/// the profile came from there, else the environment variable (D127).
fn profile_refusal(tool: &str, profile: &str) -> String {
    let env = remind_me_core::tool_profiles::TOOL_PROFILE_ENV;
    let from_registry =
        remind_me_core::clients::current_entry().is_some_and(|e| e.profile.is_some());
    let set = |value: &str| {
        if from_registry {
            format!("this client's \"profile\" in clients.json to \"{value}\"")
        } else {
            format!("{env}={value}")
        }
    };
    let head = format!("Tool '{tool}' is not available under the '{profile}' tool profile.");
    match remind_me_core::tool_profiles::group_of(tool) {
        Some(group) => format!(
            "{head} It is in the '{group}' group: set {}, or {} for the whole surface.",
            set(&format!("{profile},{group}")),
            set("full")
        ),
        None => format!("{head} Set {} to expose the whole surface.", set("full")),
    }
}

/// Give a call that sends no `response_format` its client's registry
/// `format` (ADR-0028 §2, D126), on every tool whose schema takes one. An
/// explicit value wins; with no registry format nothing changes.
fn apply_client_format(tool: &str, args: &mut Value) {
    let Some(map) = args.as_object_mut() else {
        return;
    };
    if map.contains_key("response_format") || !takes_response_format(tool) {
        return;
    }
    let Some(format) = remind_me_core::clients::current_entry().and_then(|e| e.format) else {
        return;
    };
    let value = match format {
        ResponseFormat::Json => "json",
        ResponseFormat::Markdown => "markdown",
    };
    map.insert("response_format".to_string(), json!(value));
}

/// Whether `tool` (a routed handler name) declares a
/// `response_format` input. Read once from [`handler_table`].
fn takes_response_format(tool: &str) -> bool {
    static NAMES: std::sync::OnceLock<std::collections::BTreeSet<String>> =
        std::sync::OnceLock::new();
    let names = NAMES.get_or_init(|| {
        let table = handler_table(json!(1));
        table["result"]["tools"]
            .as_array()
            .map(|tools| {
                tools
                    .iter()
                    .filter(|t| !t["inputSchema"]["properties"]["response_format"].is_null())
                    .filter_map(|t| t["name"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    });
    names.contains(tool)
}

/// Every tool handler under its own name, with its schema: the literal
/// `tools/list` builds the public surface from (ADR-0030).
fn handler_table(req_id: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": req_id,
        "result": {
            "tools": [
                {
                    "name": "remind_me_add",
                    "description": "Save a fact, decision, preference or note to remind-me memory; call this whenever the user states something durable. A decision needs metadata.rationale. Saving a decision checks it against the standing, non-sensitive decisions in the same project on the same claim or a shared entity and returns likely conflicts as contradiction_candidates. Any memory returns likely near-duplicates in its project as duplicate_candidates. Nothing is blocked or superseded automatically. Pass supersedes to retire the old decision in the same call. When the event happened at another time than now, set metadata.occurred_at (RFC 3339, or {from, to}), resolving relative dates to absolute ones.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "response_format": { "type": "string", "enum": ["markdown", "json"], "default": "json", "description": "json (default) returns the structured record; markdown returns a human-readable summary." },
                            "content": { "type": "string" },
                            "category": { "type": "string", "default": "general" },
                            "tags": { "type": "array", "items": { "type": "string" } },
                            "source": { "type": "string", "default": "manual" },
                            "sensitive": { "type": "boolean", "default": false, "description": "Mark this memory sensitive: kept out of ordinary search and list results unless include_sensitive is set. A convenience flag, NOT access control — this is a single-user store and anyone with the database reads everything regardless." },
                            "extract": { "type": "boolean", "default": true, "description": "Extract references (issues, commits, URLs, paths, handles) and entities from the content. REMIND_ME_EXTRACT=0 disables it globally." },
                            "attachments": {
                                "type": "array",
                                "description": "Files or URLs this memory points at. A path is hashed (sha256) and only the fingerprint, size and mime type are stored, never the bytes.",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "path": { "type": "string" },
                                        "url": { "type": "string" },
                                        "label": { "type": "string" }
                                    }
                                }
                            },
                            "project": { "type": "string", "maxLength": 200, "description": "The project this memory belongs to, e.g. a registered project name. Replaces the project detected from the writer's directory; blank is unset." },
                            "metadata": { "type": "object", "description": "Free-form JSON stored with the memory; a decision requires a `rationale` string here, an action_item may hold due, owner and status. occurred_at: when the event happened, RFC 3339 or {from, to}. A decision's decision_ref \"next\" takes the next global number (D1001 up, one sequence for every project; the project must be registered, tag stated/default/agreed and source set); only \"next\" issues a number of 1001 or above. A lower D-number another decision in the project holds is refused." },
                            "subject": { "type": "string", "description": "Subject of a subject-predicate-object fact. remind_me_add does not supersede a live triple with the same subject and predicate; name it in supersedes to do so." },
                            "predicate": { "type": "string", "description": "Predicate of the fact triple." },
                            "object": { "type": "string", "description": "Object of the fact triple." },
                            "entities": {
                                "type": "array",
                                "description": "Entities this memory mentions, linked into the knowledge graph.",
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "name": { "type": "string" },
                                        "kind": { "type": "string" },
                                        "aliases": { "type": "array", "items": { "type": "string" } }
                                    },
                                    "required": ["name"]
                                }
                            },
                            "memory_type": { "type": "string", "enum": ["decision", "action_item", "preference", "fact", "reference", "insight", "learning", "blocker", "work_log", "dead_end", "question", "unclassified"], "description": "What kind of memory this is; a decision requires metadata.rationale, a dead_end metadata.tried and metadata.why_failed, a question metadata.blocking (y or n) and a project (metadata.question_ref \"next\" numbers it Q1001 up; a decision answering it lists it in metadata.answers)." },
                            "confidence": { "type": "number", "minimum": 0, "maximum": 1, "default": 1, "description": "How far to trust this memory; scales its search ranking." },
                            "valid_from": { "type": "string", "description": "RFC 3339 time the memory starts to hold; omit for always." },
                            "valid_until": { "type": "string", "description": "RFC 3339 time it stops holding; after it the memory ranks last and is marked expired." },
                            "outcome": { "type": "string", "enum": ["done", "abandoned", "reverted", "superseded", "carded"], "description": "Only for decision and action_item memories; prefer remind_me_resolve for an existing one." },
                            "links": { "type": "array", "items": { "type": "object", "properties": { "rel": { "type": "string", "enum": ["from_dialog", "answers", "supersedes", "derived_from", "relates_to"] }, "to": { "type": "string", "description": "A record id, or a global D/Q number." } }, "required": ["rel", "to"] }, "description": "Typed links from this memory to other live records. A number that names no live record, or several, refuses the whole call." },
                            "answers": { "type": "array", "items": { "type": "string" }, "description": "Global question numbers (Q1048) this decision answers; also written into metadata.answers." },
                            "source_dialog": { "type": "string", "description": "The id of the dialog record this memory came from." },
                            "supersedes": { "type": "array", "items": { "type": "string" }, "description": "IDs of live memories this one replaces, e.g. a contradiction_candidates id. Each is marked superseded by the new memory, in one transaction with the add; an id that is missing, deleted, already superseded or a project claim refuses the whole add." }
                        },
                        "required": ["content"]
                    }
                },
                {
                    "name": "remind_me_get",
                    "description": "Get memories by ID: one with memory_id, or several with memory_ids (e.g. the ids a compact remind_me_search returned or trimmed). memory_ids returns {memories, missing}.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "memory_id": { "type": "string" },
                            "memory_ids": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": GET_IDS_MAX, "description": "Fetch several memories in one call. Use instead of memory_id, not with it." },
                            "id": { "type": "string", "description": "Deprecated alias for memory_id. Prefer memory_id; kept for backward compatibility." }
                        }
                    }
                },
                {
                    "name": "remind_me_list",
                    "description": "List memories with optional filtering by category, tags, or source. Results are paginated, newest first.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "response_format": { "type": "string", "enum": ["markdown", "json"], "default": "markdown", "description": "markdown (default, as the reference) renders the memories; json returns the structured page." },
                            "category": { "type": "string" },
                            "tags": {
                                "type": "array",
                                "items": { "type": "string" },
                                "description": "Memory must have ALL of these tags"
                            },
                            "source": { "type": "string" },
                            "project": { "type": "string", "description": "Only memories written in this project (case-insensitive)" },
                            "project_status": { "type": "string", "enum": ["active", "dormant", "abandoned"], "description": "Only memories whose project is a registered project (remind_me_project, by name or alias) with this status" },
                            "branch": { "type": "string", "description": "Only memories written on this git branch" },
                            "session_id": { "type": "string", "description": "Only memories written in this client session" },
                            "written_by": { "type": "string", "description": "Only memories by this writer: human, hook, model, model:<id> or importer:<name>" },
                            "limit": { "type": "integer", "default": 20, "minimum": 1, "maximum": 100 },
                            "offset": { "type": "integer", "default": 0, "minimum": 0 },
                            "include_sensitive": { "type": "boolean", "default": false, "description": "Include memories marked sensitive. Off by default, so sensitive content never surfaces in an ordinary request." }
                        }
                    }
                },
                {
                    "name": "remind_me_update",
                    "description": "Update an existing memory's content, category, tags, or metadata. A content or type change that leaves a decision returns likely conflicting standing decisions as contradiction_candidates.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "response_format": { "type": "string", "enum": ["markdown", "json"], "default": "json", "description": "json (default) returns the structured record; markdown returns a human-readable summary." },
                            "memory_id": { "type": "string" },
                            "content": { "type": "string" },
                            "category": { "type": "string" },
                            "tags": { "type": "array", "items": { "type": "string" } },
                            "metadata": { "type": "object" },
                            "sensitive": { "type": "boolean", "description": "Set or clear the sensitive flag. Omit to leave it unchanged." },
                            "links": { "type": "array", "items": { "type": "object", "properties": { "rel": { "type": "string", "enum": ["from_dialog", "answers", "supersedes", "derived_from", "relates_to"] }, "to": { "type": "string", "description": "A record id, or a global D/Q number." } }, "required": ["rel", "to"] }, "description": "Replaces this memory's links of each relation named here, and leaves the other relations alone. A supersedes link is only ever added." },
                            "answers": { "type": "array", "items": { "type": "string" }, "description": "Global question numbers (Q1048) this decision answers; replaces its answers links and its metadata.answers." },
                            "source_dialog": { "type": "string", "description": "The id of the dialog record this memory came from; replaces its from_dialog link." },
                            "clear_superseded": { "type": "boolean", "default": false, "description": "Clear this memory's superseded_by flag, un-hiding it from search, entity, and subject/predicate lookups. Recovery path for a false-positive contradiction-supersession. Does not affect the memory that did the superseding." },
                            "memory_type": { "type": "string", "enum": ["decision", "action_item", "preference", "fact", "reference", "insight", "learning", "blocker", "work_log", "dead_end", "question", "unclassified"], "description": "Reclassify; a decision requires metadata.rationale (in this call or already stored)." },
                            "confidence": { "type": "number", "minimum": 0, "maximum": 1, "description": "How far to trust this memory; scales its search ranking." },
                            "valid_from": { "type": "string", "description": "RFC 3339 time the memory starts to hold." },
                            "valid_until": { "type": "string", "description": "RFC 3339 time it stops holding; after it the memory ranks last and is marked expired." },
                            "outcome": { "type": "string", "enum": ["done", "abandoned", "reverted", "superseded", "carded"], "description": "Only for decision and action_item memories." },
                            "project": { "type": "string", "description": "Set the memory's project (trimmed, one line, at most 200 bytes). Omit or leave blank to keep it; it cannot be cleared." },
                            "if_version": { "type": "string", "description": "Write only if the memory is unchanged since you read it: the version remind_me_get returned. On a mismatch nothing is written and the error carries current_version. Omit for last-write-wins." }
                        },
                        "required": ["memory_id"]
                    }
                },
                {
                    "name": "remind_me_delete",
                    "description": "Delete one remind-me memory by id, when the user asks to forget it or it is wrong.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "memory_id": { "type": "string" }
                        },
                        "required": ["memory_id"]
                    }
                },
                {
                    "name": "remind_me_search",
                    "description": "Search memories using FTS5 keyword & hybrid ranking. tags, entity, topic, repo and the project/branch/session/writer filters narrow the ranked results before the limit applies. Returns compact hits by default (id, category, date, tags, score, snippet); fetch full text with remind_me_get memory_ids, or pass detail=full. Hits cut by token_budget are listed by id. The three expansion flags surface adjacent memories in their own sections, outside the ranked results, so they never consume `limit`.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "response_format": { "type": "string", "enum": ["markdown", "json"], "default": "markdown", "description": "markdown (default, as the reference) renders the results; json returns the full envelope including scores." },
                            "query": { "type": "string", "description": "Search text. May be empty when since or until is set, to list that window newest-first. When the server sets REMIND_ME_DATE_PHRASES=on and no since/until is given, a relative date phrase in it (yesterday, last week, past 3 days, since monday) becomes the window and leaves the text; the response's inferred_window says so." },
                            "limit": { "type": "integer", "default": 20 },
                            "detail": { "type": "string", "enum": ["compact", "full"], "default": "compact", "description": "compact (default): one short line per hit, so more hits fit the budget. full: whole memories with metadata and references." },
                            "token_budget": { "type": "integer", "default": 800, "minimum": 0, "description": "Estimated tokens the hits may use; 0 is unlimited. Hits that do not fit are listed by id." },
                            "category": { "type": "string" },
                            "tags": { "type": "array", "items": { "type": "string" }, "description": "Only memories carrying these tags (see tag_mode)" },
                            "tag_mode": { "type": "string", "enum": ["all", "any"], "default": "all", "description": "all: every tag must be present; any: at least one" },
                            "entity": { "type": "string", "description": "Only memories about this entity, by name or alias: linked to it, or naming it as subject or object. An unknown entity matches nothing." },
                            "topic": { "type": "string", "description": "Only memories in this topic or any topic below it, e.g. Systems Engineering. An unknown topic matches nothing." },
                            "repo": { "type": "string", "description": "Only memories written in this git repository (origin remote, any URL form, e.g. github.com/owner/repo)" },
                            "memory_type": { "type": "string", "enum": ["decision", "action_item", "preference", "fact", "reference", "insight", "learning", "blocker", "work_log", "dead_end", "question", "unclassified"], "description": "Only memories of this type, e.g. decision: the live decisions (superseded ones stay hidden)" },
                            "project": { "type": "string", "description": "Only memories written in this project (case-insensitive)" },
                            "project_status": { "type": "string", "enum": ["active", "dormant", "abandoned"], "description": "Only memories whose project is a registered project (remind_me_project, by name or alias) with this status" },
                            "branch": { "type": "string", "description": "Only memories written on this git branch" },
                            "session_id": { "type": "string", "description": "Only memories written in this client session" },
                            "written_by": { "type": "string", "description": "Only memories by this writer: human, hook, model, model:<id> or importer:<name>" },
                            "include_dormant": { "type": "boolean", "default": false, "description": "Include memories that have decayed below the vitality floor" },
                            "min_vitality": { "type": "number", "default": 0, "description": "Only return memories at or above this current vitality" },
                            "expand_entities": { "type": "boolean", "default": false, "description": "Also surface memories mentioning the same entities" },
                            "include_neighbors": { "type": "boolean", "default": false, "description": "Also surface adjacent chunks of the same source document" },
                            "expand_co_retrieval": { "type": "boolean", "default": false, "description": "Also surface memories frequently retrieved alongside these" },
                            "include_sensitive": { "type": "boolean", "default": false, "description": "Include memories marked sensitive. Off by default, so sensitive content never surfaces in an ordinary request." },
                            "linked_to": { "type": "string", "description": "Only memories the named record links to (an id or a global D/Q number). A hidden or unknown record matches nothing. Reads the current links: refused with as_of or valid_at." },
                            "linked_from": { "type": "string", "description": "Only memories that link to this record (an id or a global D/Q number). A hidden or unknown record matches nothing. Reads the current links: refused with as_of or valid_at." },
                            "link_rel": { "type": "string", "enum": ["from_dialog", "answers", "supersedes", "derived_from", "relates_to"], "description": "With linked_to or linked_from: only links of this relation." },
                            "include_quarantined": { "type": "boolean", "default": false, "description": "Include quarantined memories (metadata.quarantined), held back as untrusted until a person releases them. Off by default." },
                            "bootstrap": { "type": "boolean", "default": false, "description": "Prepend the durable persona (L3) as context, whether or not it matches the query. Spends up to a quarter of token_budget; the rest still goes to the ranked results." },
                            "include_expired": { "type": "boolean", "default": true, "description": "Include memories whose valid_until has passed. They always rank after in-window ones; set false to drop them." },
                            "min_confidence": { "type": "number", "default": 0, "description": "Only return memories at or above this confidence (0 to 1)." },
                            "include_raw": { "type": "boolean", "default": false, "description": "Rank raw session dialogs and skeletons too. Off by default: facts and summaries rank, and each carries the capture_id of its dialog. A dialog category or a session_id filter turns it on, and when nothing refined matches the best dialogs come back marked as raw." },
                            "since": { "type": "string", "description": "Only memories at or after this time (inclusive): RFC 3339, an age back from now like 30m, 12h, 2d, 1w, or a date phrase like yesterday, last week, past 3 days, since monday, in march, Q3, 2026-10 or 2026-01 to 2026-03. A phrase naming a whole period (yesterday, last week, Q3) also ends the window at that period's end unless until is given. Phrases use the server's REMIND_ME_TZ calendar (UTC if unset)." },
                            "until": { "type": "string", "description": "Only memories before this time (exclusive): RFC 3339, an age back from now like 30m, 12h, 2d, 1w, or a date phrase naming a period, which ends the window at that period's end (today, last month, Q3). Must be after since." },
                            "time_field": { "type": "string", "enum": ["created", "updated", "occurred"], "default": "created", "description": "Which timestamp since/until apply to. occurred: metadata.occurred_at, else created; a {from, to} span counts when it overlaps the window." },
                            "as_of": { "type": "string", "description": "Record time: what the store held at this instant (RFC 3339, an age, or a date phrase). Returns memories created by then and not yet superseded, including ones superseded since, each pointing to its current replacement. Scans by query-term overlap instead of ranking. Not the since/until window, and not the as_of of remind_me_saved_searches." },
                            "valid_at": { "type": "string", "description": "World time: memories whose valid_from/valid_until or occurred_at covers this instant, superseded ones included and pointing to their replacement (current_id). Memories with neither fall back to record time and are marked approximate. Combines with as_of." },
                            "strategy": { "type": "string", "enum": ["auto", "balanced", "keyword_favored", "semantic_favored"], "default": "auto", "description": "RRF weight profile. Leave at auto (routes by query shape: quoted phrases, prefix* wildcards and very short queries favour keyword relevance; long or question-shaped queries favour semantic similarity) unless deliberately A/B testing a pinned preset." }
                        },
                        "required": ["query"]
                    }
                },
                {
                    "name": "remind_me_brief",
                    "description": "Get a remind-me brief: one project's state, open items and recent activity, or with prompt the memories most relevant to that text. Ids for remind_me_get.",
                    "inputSchema": {
                        "type": "object",
                        "additionalProperties": false,
                        "properties": {
                            "project": { "type": "string", "description": "Project or entity name, or an alias. Send this or prompt" },
                            "prompt": { "type": "string", "description": "Text to find relevant memories for, such as the user's message. Send this or project" },
                            "since": { "type": "string", "default": context_brief::DEFAULT_SINCE, "description": "Activity window start: 7d, 12h, an RFC 3339 time or a date phrase such as yesterday or last week (its start), at most 365 days back" },
                            "token_budget": { "type": "integer", "default": context_brief::DEFAULT_TOKEN_BUDGET, "minimum": context_brief::MIN_TOKEN_BUDGET, "maximum": context_brief::MAX_TOKEN_BUDGET },
                            "response_format": { "type": "string", "enum": ["json", "markdown"] }
                        }
                    }
                },
                {
                    "name": "remind_me_entity",
                    "description": "Look up everything remind-me knows about ONE named thing: a person, project, tool, org or place. Read-only: returns the entity record, its facts, the memories mentioning it and any possible_duplicates (likely the same thing under another spelling; never merged), or found=false for an unknown name. Use remind_me_search for topic questions or anything you cannot name exactly.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string", "description": "Entity name or alias, resolved case- and whitespace-insensitively" },
                            "limit": { "type": "integer", "default": 20, "minimum": ENTITY_LOOKUP_LIMIT_MIN, "maximum": ENTITY_LOOKUP_LIMIT_MAX, "description": "Maximum facts and maximum linked memories to return" }
                        },
                        "required": ["name"]
                    }
                },
                {
                    "name": "remind_me_project",
                    "description": remind_me_core::project_tool::DESCRIPTION,
                    "inputSchema": remind_me_core::project_tool::input_schema()
                },
                {
                    "name": "remind_me_entity_upsert",
                    "description": "remind-me pipeline: create a knowledge-graph entity, or update its kind. remind_me_entity is read-only, so writing is a separate, explicit call. The answer lists possible_duplicates when the name likely matches an existing entity (rusty_mux vs rusty-mux). To merge a duplicate, pass merge_into: the answer previews what moves; only confirm: true merges (links, relations and names move to merge_into, the entity named is deleted, and a merge record is kept). revert_merge with that record id undoes it. Merge only when a person has confirmed it.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string", "description": "The entity; with merge_into or revert_merge, the one absorbed" },
                            "kind": { "type": "string" },
                            "aliases": { "type": "array", "items": { "type": "string" } },
                            "merge_into": { "type": "string", "description": "Merge name into this entity. A preview unless confirm is true" },
                            "confirm": { "type": "boolean", "default": false, "description": "Apply the merge merge_into previews" },
                            "revert_merge": { "type": "string", "description": "Undo the merge this record id names" }
                        },
                        "required": ["name"]
                    }
                },
                {
                    "name": "remind_me_import_chat",
                    "description": "Import a chat export or document file into memory. .json/.jsonl are chat exports; .md/.markdown/.txt are content-sniffed in auto mode — chat role markers import as chat, everything else as a document chunked per section. Deduplicates by file content hash. The path must be inside the allowed import roots.",
                    "inputSchema": import_input_schema(false)
                },
                {
                    "name": "remind_me_import_directory",
                    "description": "Import every supported file in a directory. Same parsing and per-file dedup as remind_me_import_chat.",
                    "inputSchema": import_input_schema(true)
                },
                {
                    "name": "remind_me_import_dbs",
                    "description": "Bulk-import a daily-backup-system (dbs) archive. Reads its items/sources tables directly, read-only, and turns each live item into a memory with dbs's source and tags preserved as knowledge-graph entities rather than flattened into prose. Reruns are safe: unchanged items are skipped, and an item edited since its last import gets a fresh memory that supersedes the old one. Page a large archive with offset until has_more is false.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "db_path": { "type": "string", "description": "Path to the dbs SQLite archive, inside the allowed import roots" },
                            "source": { "type": "string", "description": "Restrict to one dbs source name (e.g. 'raindrop'). Omit for all." },
                            "item_type": { "type": "string", "description": "Restrict to one dbs item_kind (e.g. 'link'). Omit for all." },
                            "limit": {
                                "type": "integer",
                                "minimum": DBS_IMPORT_LIMIT_MIN,
                                "maximum": DBS_IMPORT_LIMIT_MAX,
                                "default": 500
                            },
                            "offset": { "type": "integer", "minimum": 0, "default": 0 },
                            "tags": { "type": "array", "items": { "type": "string" }, "description": "Extra tags added to every imported memory" },
                            "dry_run": { "type": "boolean", "default": false, "description": "Report what would be imported without writing" }
                        },
                        "required": ["db_path"]
                    }
                },
                {
                    "name": "remind_me_import_mempalace",
                    "description": "Bulk-import memories from a MemPalace ChromaDB store, one page at a time. Reads its metadata segment directly, read-only, rather than one drawer at a time via MemPalace's own tools. A drawer carrying remind_me's own memory frontmatter has its category/tags/created restored; everything else is stored as one opaque memory per drawer, tagged with its wing and room. Already-imported drawers are skipped (tracked by drawer id), so reruns are safe. Reads REMIND_ME_MEMPALACE_PATH for the store location.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "wing": { "type": "string", "description": "Restrict to one wing (project). Omit for all." },
                            "room": { "type": "string", "description": "Restrict to one room within the wing. Omit for all." },
                            "limit": {
                                "type": "integer",
                                "minimum": MEMPALACE_IMPORT_LIMIT_MIN,
                                "maximum": MEMPALACE_IMPORT_LIMIT_MAX,
                                "default": 500
                            },
                            "offset": { "type": "integer", "minimum": 0, "default": 0 },
                            "category": { "type": "string", "description": "Category for a drawer with no restorable frontmatter category (default: mempalace_import)" },
                            "tags": { "type": "array", "items": { "type": "string" }, "description": "Extra tags added to every imported memory" },
                            "dry_run": { "type": "boolean", "default": false, "description": "Report what would be imported without writing" }
                        }
                    }
                },
                {
                    "name": "remind_me_watch_status",
                    "description": "Report the folder watcher: which directories are watched, which were refused for sitting outside the import roots, scan counts, and recent errors. Says what to configure when nothing is.",
                    "inputSchema": { "type": "object", "properties": {} }
                },
                {
                    "name": "remind_me_check_update",
                    "description": "Check whether this checkout is behind origin/main. Read-only: fetches from the remote and compares commits, never modifies anything.",
                    "inputSchema": { "type": "object", "properties": { "response_format": { "type": "string", "enum": ["markdown", "json"], "default": "json", "description": "json (default) returns the structured record; markdown returns a human-readable summary." } } }
                },
                {
                    "name": "remind_me_revoke_clients",
                    "description": "remind-me admin: list OAuth clients registered with the remote connector's authorization server (FT-07), or revoke one by client_id. Without client_id, lists every registered client with its live access/refresh token counts -- this is the read path, not a bulk-revoke shorthand: there is no 'revoke all' operation, only 'list' (empty client_id) and 'revoke this one client' (client_id set). With client_id, deletes that client's registration and every token it holds; the live remote server re-reads the state file on each token check, so the client is locked out immediately and must re-register and re-obtain the owner's consent to reconnect.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "client_id": { "type": "string", "default": "", "description": "The client to revoke. Empty (default) lists clients instead of revoking anything." }
                        }
                    }
                },
                {
                    "name": "remind_me_reindex",
                    "description": "remind-me admin: rebuild vector embeddings for every memory that doesn't have one yet. Existing embeddings are preserved; only missing ones are generated. Run this after configuring REMIND_ME_EMBEDDING_BACKEND, or after a bulk import that ran before an embedder was available. Reports 'degraded' when no embedder is configured or reachable, rather than silently doing nothing.",
                    "inputSchema": { "type": "object", "properties": { "response_format": { "type": "string", "enum": ["markdown", "json"], "default": "json", "description": "json (default) returns the structured record; markdown returns a human-readable summary." } } }
                },
                {
                    "name": "remind_me_webhook_status",
                    "description": "Report the push ingestion endpoint: whether a secret is configured, whether it is listening, where, and how many pushes it has ingested, skipped or refused. Distinguishes 'nobody configured one' from 'configured but the port could not be bound'.",
                    "inputSchema": { "type": "object", "properties": {} }
                },
                {
                    "name": "remind_me_list_connectors",
                    "description": "List every registered import connector — the pluggable parsers behind remind_me_import_chat's `kind` parameter.",
                    "inputSchema": { "type": "object", "properties": {} }
                },
                {
                    "name": "remind_me_server_status",
                    "description": "Report where the data lives and what is running: database path and size, schema version against what this build expects, memory count, backup inventory, and which subsystems are active. Subsystems this crate does not implement are named with a reason rather than reported as stopped.",
                    "inputSchema": { "type": "object", "properties": { "response_format": { "type": "string", "enum": ["markdown", "json"], "default": "json", "description": "json (default) returns the structured record; markdown returns a human-readable summary." } } }
                },
                {
                    "name": "remind_me_export_memories",
                    "description": "remind-me admin: export live memories to JSON or JSONL — every column, plus the entity graph. Deleted and superseded memories are excluded unless include_deleted is set, so an export is safe to re-import. Embedding vectors are excluded as derived data. Writes to file_path when given (must be inside the allowed export roots), otherwise returns the payload inline. With template \"decisions\" and a project it instead renders that project's decision memories as a deterministic markdown decisions log (superseded ones only with include_deleted).",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "format": { "type": "string", "enum": ["json", "jsonl"], "default": "json" },
                            "category": { "type": "string", "description": "Filter: only export memories with this category" },
                            "tags": { "type": "array", "items": { "type": "string" }, "description": "Filter: memory must have ALL of these tags" },
                            "file_path": { "type": "string", "description": "Destination file, inside the allowed export roots. Omit to return inline." },
                            "include_graph": { "type": "boolean", "default": true, "description": "Append entities, links and relations as record_type-tagged records" },
                            "include_deleted": { "type": "boolean", "default": false, "description": "Include soft-deleted and superseded memories. Off by default: exported records are read back as live content, so re-importing an export that carried them would resurrect deleted and stale memories. Set only for a genuine full-backup or audit export, not for moving memories between machines." },
                            "template": { "type": "string", "enum": ["decisions", "questions", "decisions_jsonl"], "description": "Render through a template instead of exporting records. decisions: the project's decision memories as a markdown log. questions: its questions as an OPEN_QUESTIONS.md list (open, answered, abandoned). decisions_jsonl: one JSON object per decision, non-live ones included with live false. format, category, tags and include_graph do not apply; include_deleted (superseded rows) only to decisions." },
                            "project": { "type": "string", "description": "Project the template covers; required with template." }
                        }
                    }
                },
                {
                    "name": "remind_me_decompose",
                    "description": "remind-me pipeline: break a captured conversation into individually searchable atomic facts, each linked to the capture. Write 2-5 per conversation, each self-contained for a reader with no other context: who, what, when and why, with relative dates resolved to absolute ones (2026-10-03, not 'last Friday'). Set metadata.basis: stated if someone said it, inferred if you concluded it (list the memory ids it rests on in metadata.premises). Set metadata.occurred_at (RFC 3339, or {from, to}) when the fact's event happened at another time than now. A fact whose subject/predicate match an existing fact but whose object differs supersedes it.",
                    "inputSchema": decompose_input_schema()
                },
                {
                    "name": "remind_me_decompose_batch",
                    "description": "Fetch captures that have not been decomposed into atomic facts yet.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "batch_size": { "type": "integer", "default": 20, "minimum": DECOMPOSE_BATCH_MIN, "maximum": DECOMPOSE_BATCH_MAX },
                            "idle_minutes": { "type": "integer", "default": 0, "minimum": 0, "maximum": u32::MAX, "description": "Only captures unchanged for at least this many minutes, so a scheduled pass leaves a live session until it settles" }
                        }
                    }
                },
                {
                    "name": "remind_me_extract_batch",
                    "description": "Fetch memories that have no structured triple and no entity mentions yet, so they can be annotated with remind_me_annotate. Raw captured dialogs are excluded — their facts come out through remind_me_decompose instead.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "batch_size": { "type": "integer", "default": 20, "minimum": EXTRACT_BATCH_MIN, "maximum": EXTRACT_BATCH_MAX }
                        }
                    }
                },
                {
                    "name": "remind_me_auto_capture",
                    "description": "Save a whole conversation to remind-me as two linked memories, the verbatim dialog and a concise summary; call this at the end of any substantive conversation. Write the summary to stand alone: who decided or learned what, when (absolute dates, never 'today' or 'yesterday') and why. They share a capture_id, which remind_me_get retrieves both by and remind_me_decompose breaks into atomic facts. When the conversation is about an event at another time than now, set metadata.occurred_at (RFC 3339, or {from, to}), resolving relative dates to absolute ones.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "response_format": { "type": "string", "enum": ["markdown", "json"], "default": "json", "description": "json (default) returns the structured record; markdown returns a human-readable summary." },
                            "conversation": { "type": "string", "minLength": 1, "maxLength": 500000, "description": "The verbatim exchange" },
                            "summary": { "type": "string", "minLength": 1, "maxLength": 50000, "description": "A concise, self-contained distillation: decisions, facts and action items with absolute dates" },
                            "title": { "type": "string", "maxLength": 200, "description": "Defaults to the summary's first line" },
                            "tags": { "type": "array", "items": { "type": "string" }, "maxItems": 20 },
                            "category": { "type": "string", "default": "conversation", "maxLength": 100, "description": "Category for the SUMMARY; the dialog is always stored as 'dialog'" },
                            "metadata": { "type": "object" },
                            "project": { "type": "string", "maxLength": 200, "description": "The project both memories belong to, e.g. a registered project name. Replaces the project detected from the writer's directory; blank is unset." }
                        },
                        "required": ["conversation", "summary"]
                    }
                },
                {
                    "name": "remind_me_capture_transcript",
                    "description": "remind-me import: store or refresh a Claude Code session's capture from its raw JSONL transcript: one dialog and summary pair per session_id, replaced in place on every call. For hooks on machines without the CLI (cloud sessions); a model should use remind_me_auto_capture. The raw transcript is also archived when REMIND_ME_ARCHIVE_DIR is set.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "session_id": { "type": "string", "minLength": 1, "maxLength": 200 },
                            "transcript": { "type": "string", "minLength": 1, "description": "The session's JSONL transcript so far, at most 3145728 bytes once JSON-escaped (each quote, backslash and newline counts twice); a caller over the limit sends its tail, cut at a line" },
                            "reason": { "type": "string", "enum": ["stop", "precompact", "end"] },
                            "project": { "type": "string", "maxLength": 200 },
                            "git_remote": { "type": "string", "maxLength": 500 },
                            "git_branch": { "type": "string", "maxLength": 200 },
                            "git_sha": { "type": "string", "maxLength": 64 },
                            "cwd": { "type": "string", "maxLength": 1000, "description": "Recorded as given; never read on this machine" }
                        },
                        "required": ["session_id", "transcript"]
                    }
                },
                {
                    "name": "remind_me_get_capture",
                    "description": "Retrieve a linked dialog and summary pair by their shared capture_id.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "capture_id": { "type": "string" }
                        },
                        "required": ["capture_id"]
                    }
                },
                {
                    "name": "remind_me_archive_prune",
                    "description": "remind-me admin: enforce the raw-transcript archive's retention limits (REMIND_ME_ARCHIVE_MAX_AGE_DAYS, REMIND_ME_ARCHIVE_MAX_BYTES), removing oldest-first. Runs automatically after each archived import; call it directly to reclaim space now or, with dry_run, to see what would go. Removes archives only — the memories derived from them are untouched.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "dry_run": { "type": "boolean", "default": true, "description": "Report what would be removed without removing it. Defaults to true — deletion is opt-in." }
                        }
                    }
                },
                {
                    "name": "remind_me_promotion_candidates",
                    "description": "List what is ready to move up a rung of the refinement ladder (capture -> fact -> scenario -> persona). Each entry names the source memories, a snippet, and why it qualifies. Already-promoted sources are excluded, so re-running after promoting returns a shorter list rather than the same one. Stale scenarios and persona statements come first as `refresh` candidates with refresh_of and new_evidence.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "rung": { "type": "string", "enum": ["capture_to_fact", "fact_to_scenario", "scenario_to_persona"], "description": "capture_to_fact is reported here but promoted with remind_me_decompose." },
                            "limit": { "type": "integer", "default": PROMOTION_LIMIT_DEFAULT, "minimum": PROMOTION_LIMIT_MIN, "maximum": PROMOTION_LIMIT_MAX }
                        },
                        "required": ["rung"]
                    }
                },
                {
                    "name": "remind_me_promote",
                    "description": "remind-me pipeline: store a distillation of some memories as the rung above them, recording what it was built from. Provenance is mandatory: a promoted artifact with no sources could never be checked or demoted. Refuses capture_to_fact — that is remind_me_decompose — and refuses a sensitive source for a persona.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "rung": { "type": "string", "enum": ["fact_to_scenario", "scenario_to_persona"] },
                            "source_ids": { "type": "array", "items": { "type": "string" }, "minItems": 1, "description": "The memories this was distilled from" },
                            "content": { "type": "string", "minLength": 1, "maxLength": 50000, "description": "The distillation" },
                            "refreshes": { "type": "string", "description": "A refresh candidate's refresh_of: the stale promoted memory this replaces, superseded in the same write" }
                        },
                        "required": ["rung", "source_ids", "content"]
                    }
                },
                {
                    "name": "remind_me_stale_candidates",
                    "description": "List memories worth re-checking: those whose content names a file (inside REMIND_ME_CODE_ROOTS) that has since changed or been deleted, and those whose valid_until has passed (reason `expired`, shown as expired_at). Read-only and never touches the memory it reports: a changed file does not prove the memory wrong, it only means the claim is worth re-checking. The file check is off -- only expired memories are listed -- unless REMIND_ME_CODE_ROOTS is configured.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "limit": { "type": "integer", "default": STALE_CANDIDATES_LIMIT_DEFAULT, "minimum": STALE_CANDIDATES_LIMIT_MIN, "maximum": STALE_CANDIDATES_LIMIT_MAX }
                        }
                    }
                },
                {
                    "name": "remind_me_persona",
                    "description": "remind-me pipeline: the current persona: durable statements about the user whose grounds still hold. A statement whose sources have all been superseded or deleted is withheld automatically, so a contradicted fact demotes what was built on it. Set include_demoted to also see what is currently withheld and why. A statement with newer related memories says stale, with new_evidence. Lines a person pinned (metadata.pinned) come first and are never withheld; at most 40 are listed, total counts all.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "include_demoted": { "type": "boolean", "default": false, "description": "Also list statements currently withheld for lost provenance." }
                        }
                    }
                },
                {
                    "name": "remind_me_provenance",
                    "description": "remind-me pipeline: what a memory was distilled from, and what was distilled from it. Walks the refinement ladder in both directions from one memory id.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "memory_id": { "type": "string" }
                        },
                        "required": ["memory_id"]
                    }
                },
                references::tool_schema(),
                {
                    "name": "remind_me_session_timeline",
                    "description": "remind-me extras: a client session as an episode. With session_id: the session's start and end, branch and shas, then every memory written under it (captures, facts, the work log) oldest first. Without: the most recent sessions, newest first, each with how many memories it wrote.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "session_id": { "type": "string", "description": "One session to read in full. Omit to list recent sessions." },
                            "project": { "type": "string", "description": "When listing, only sessions of this project." },
                            "limit": { "type": "integer", "minimum": 1, "default": 10, "description": "When listing, how many sessions." },
                            "response_format": { "type": "string", "enum": ["markdown", "json"] }
                        }
                    }
                },
                {
                    "name": "remind_me_candidates",
                    "description": "remind-me pipeline: find decisions and questions in saved sessions and hold them back for a person to keep or drop. action=due lists settled dialogs not yet scanned (empty until REMIND_ME_CANDIDATES_SINCE is set; each has est_tokens for your budget). action=add writes one candidate from a verbatim quote of the dialog; it is quarantined, has no D or Q number, and the server, not you, decides whether the words are stated or inferred. A claim already live in the log, or one a person dropped, is skipped. action=scanned records that a dialog revision was read. You cannot keep, drop or number a candidate; a person does that with `rusty-remind-me candidates`.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "action": { "type": "string", "enum": ["due", "add", "scanned"] },
                            "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20, "description": "due: most dialogs to list" },
                            "idle_minutes": { "type": "integer", "minimum": 0, "default": 60, "description": "due: leave dialogs changed more recently than this" },
                            "capture_id": { "type": "string", "description": "add: the dialog's capture" },
                            "dialog_id": { "type": "string", "description": "add (optional), scanned (required): the dialog row due returned as id (a continuation has its own); add defaults to the capture's first row" },
                            "kind": { "type": "string", "enum": ["decision", "question"], "description": "add" },
                            "content": { "type": "string", "description": "add: the decision or question, one self-contained sentence" },
                            "quote": { "type": "string", "description": "add: a verbatim span of the dialog that supports it" },
                            "rationale": { "type": "string", "description": "add: why, required for a decision" },
                            "blocking": { "type": "boolean", "description": "add: whether something waits on it, required for a question" },
                            "revision": { "type": "string", "description": "scanned: the revision due returned" }
                        },
                        "required": ["action"]
                    }
                },
                {
                    "name": "remind_me_skeleton_write",
                    "description": "remind-me pipeline: attach a Mermaid diagram of a capture's structure, so the conversation's shape can be read without reading the transcript. Each node maps to an inclusive, 1-based line range in the capture's dialog; remind_me_skeleton_read then drills into one node at a time. Ranges are validated against the dialog and the write is refused if any is out of bounds.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "capture_id": { "type": "string", "description": "The capture to describe" },
                            "mermaid": { "type": "string", "minLength": 1, "maxLength": 100000, "description": "Mermaid source, e.g. 'graph TD\\n  n1[Ask] --> n2[Investigate]'" },
                            "nodes": { "type": "object", "description": "Node id to [start_line, end_line], inclusive and 1-based, into the dialog. e.g. {\"n1\": [1, 12]}" }
                        },
                        "required": ["capture_id", "mermaid", "nodes"]
                    }
                },
                {
                    "name": "remind_me_skeleton_read",
                    "description": "remind-me pipeline: read a capture's skeleton. Without 'node' this returns the Mermaid diagram and its node map — the cheap view of a long conversation. With 'node' it returns only that node's lines of the dialog, which is how to drill in without pulling the whole transcript.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "capture_id": { "type": "string" },
                            "node": { "type": "string", "description": "A node id from the diagram. Omit for the diagram itself." }
                        },
                        "required": ["capture_id"]
                    }
                },
                {
                    "name": "remind_me_source",
                    "description": "Retrieve the raw imported bytes a memory was derived from — the original transcript envelope, including the tool calls, reasoning blocks and session metadata that importing deliberately strips out. Only available for memories imported while REMIND_ME_ARCHIVE_DIR was set; returns nothing otherwise.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "memory_id": { "type": "string", "description": "The memory whose source to fetch" },
                            "include_sensitive": { "type": "boolean", "default": false, "description": "Return the source even when the memory is marked sensitive. The raw source discloses more than the memory does, so this is off by default." }
                        },
                        "required": ["memory_id"]
                    }
                },
                {
                    "name": "remind_me_normalize_batch",
                    "description": "Fetch raw imported memories (document/chat imports) that have not been normalized yet, so they can be distilled into a {question, summary, resolution?} shape. The raw memory is kept, not replaced.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "batch_size": { "type": "integer", "default": 20, "minimum": NORMALIZE_BATCH_MIN, "maximum": NORMALIZE_BATCH_MAX }
                        }
                    }
                },
                {
                    "name": "remind_me_api_key",
                    "description": "remind-me admin: issue, list, or revoke named dashboard API keys with a read or read-write scope. A read-scoped key is refused on every mutating HTTP route. The plaintext key is shown exactly once, at issuance — only its hash is stored, so it can be revoked and replaced but never recovered. Not multi-tenancy: every key reads and writes the same vault, only the permitted methods differ.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "action": { "type": "string", "enum": ["issue", "list", "revoke"], "default": "list" },
                            "name": { "type": "string", "description": "Key name; required for issue and revoke" },
                            "scope": { "type": "string", "enum": ["read", "read-write"], "default": "read", "description": "issue only" }
                        }
                    }
                },
                {
                    "name": "remind_me_reminders_ics_url",
                    "description": "Return the subscribable ICS calendar feed URL for reminders. Paste it into a calendar app's \"subscribe by URL\" feature to see every upcoming and overdue-undelivered reminder as an event. WARNING: the URL embeds a secret token and whoever holds it can read every reminder's content — treat it exactly like a password. Rotate by deleting the token file.",
                    "inputSchema": { "type": "object", "properties": {} }
                },
                {
                    "name": "remind_me_set_reminder",
                    "description": "Set a future reminder on an existing memory, or clear one already set. Pass an ISO-8601 timestamp for remind_at; omit it or pass null to clear. Naive timestamps are read as UTC. A timestamp already in the past is rejected rather than stored, because it could never fire.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "response_format": { "type": "string", "enum": ["markdown", "json"], "default": "json", "description": "json (default) returns the structured record; markdown returns a human-readable summary." },
                            "memory_id": { "type": "string", "description": "The memory to set or clear a reminder on" },
                            "remind_at": { "type": ["string", "null"], "description": "ISO-8601 timestamp for when to surface this memory. Must be in the future. Omit or null to clear." }
                        },
                        "required": ["memory_id"]
                    }
                },
                {
                    "name": "remind_me_list_reminders",
                    "description": "List memories with a reminder set, soonest first. 'upcoming' is still in the future; 'overdue' came due but has not been delivered — typically because nothing was running when it fired; 'all' is both. A delivered reminder drops out of every window.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "when": { "type": "string", "enum": ["upcoming", "overdue", "all"], "default": "upcoming" },
                            "limit": { "type": "integer", "default": 20, "minimum": REMINDER_LIMIT_MIN, "maximum": REMINDER_LIMIT_MAX },
                            "response_format": { "type": "string", "enum": ["markdown", "json"], "default": "markdown" }
                        }
                    }
                },
                {
                    "name": "remind_me_digest",
                    "description": "A vault digest: memories added recently, and current vitality. Sensitive memories are always excluded, with no override — a digest is the ambient surface that flag exists to protect. Sections whose subsystem is not built yet are omitted rather than shown empty.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "since_days": { "type": "integer", "default": 7, "minimum": digest::DIGEST_SINCE_DAYS_MIN, "maximum": digest::DIGEST_SINCE_DAYS_MAX, "description": "How many days back counts as recent" },
                            "response_format": { "type": "string", "enum": ["markdown", "json"], "default": "markdown" }
                        }
                    }
                },
                {
                    "name": "remind_me_contradiction_candidates",
                    "description": "Surface pairs of memories that might assert incompatible things but were never caught by exact-triple supersession — two pieces of prose that conflict without either carrying a formal subject/predicate/object. Read-only: these are pairs that MIGHT conflict, and most turn out merely topically similar. Read both before acting; fix a real one with remind_me_update, remind_me_delete, or remind_me_add carrying an explicit triple. When both sides state the same subject and predicate with different objects, recommended_keep names the one to keep (higher confidence, then newer verified_at, then newer updated_at) and it is listed as memory_a. Paginate by passing the next_after_a/next_after_b from one response as after_a/after_b on the next call, and stop when has_more is false — without a cursor every call returns the same first page, so a large queue has only `limit` reachable rows.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "limit": { "type": "integer", "default": 20, "minimum": CONTRADICTION_LIMIT_MIN, "maximum": CONTRADICTION_LIMIT_MAX },
                            "after_a": { "type": "string", "description": "Keyset cursor: next_after_a from the previous response. Must be passed together with after_b." },
                            "after_b": { "type": "string", "description": "Keyset cursor: next_after_b from the previous response. Must be passed together with after_a." }
                        }
                    }
                },
                {
                    "name": "remind_me_history",
                    "description": "List a memory's edit history — snapshots of its content, category, tags, metadata and sensitive flag taken before each edit replaced them. Newest first. Revision ids from here are what remind_me_revert takes.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "memory_id": { "type": "string" },
                            "limit": { "type": "integer", "default": 10, "minimum": HISTORY_LIMIT_MIN, "maximum": HISTORY_LIMIT_MAX },
                            "response_format": { "type": "string", "enum": ["markdown", "json"], "default": "markdown" }
                        },
                        "required": ["memory_id"]
                    }
                },
                {
                    "name": "remind_me_revert",
                    "description": "remind-me pipeline: restore a memory's content, category, tags, metadata and sensitive flag to a prior revision. Reverting is itself an edit: it records a new revision of the state just before the revert, so a revert can be undone.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "response_format": { "type": "string", "enum": ["markdown", "json"], "default": "json", "description": "json (default) returns the structured record; markdown returns a human-readable summary." },
                            "memory_id": { "type": "string" },
                            "revision_id": { "type": "integer", "description": "A revision id from remind_me_history for this same memory" },
                            "reason": { "type": "string", "description": "Optional note recorded on the revision this revert creates" }
                        },
                        "required": ["memory_id", "revision_id"]
                    }
                },
                {
                    "name": "remind_me_save_search",
                    "description": "Save a query and its filters under a unique name, so a recurring question does not have to be retyped. Re-saving the same name updates it in place. Set watch=true to have polling report matches that have not been seen before.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "response_format": { "type": "string", "enum": ["markdown", "json"], "default": "json", "description": "json (default) returns the structured record; markdown returns a human-readable summary." },
                            "name": { "type": "string", "description": "Unique name for this saved search" },
                            "query": { "type": "string", "description": "The search query to store and later re-run" },
                            "category": { "type": "string", "description": "Optional category filter" },
                            "tags": { "type": "array", "items": { "type": "string" }, "description": "Optional tag filter; a memory must have ALL of these" },
                            "include_sensitive": { "type": "boolean", "default": false, "description": "Whether re-running this search includes memories marked sensitive" },
                            "watch": { "type": "boolean", "default": false, "description": "Poll this search and report matches not seen before. Does not narrow what running it returns." }
                        },
                        "required": ["name", "query"]
                    }
                },
                {
                    "name": "remind_me_list_saved_searches",
                    "description": "List every saved search, alphabetical by name, with its stored query, filters and watch flag.",
                    "inputSchema": { "type": "object", "properties": { "response_format": { "type": "string", "enum": ["markdown", "json"], "default": "json", "description": "json (default) returns the structured record; markdown returns a human-readable summary." } } }
                },
                {
                    "name": "remind_me_run_saved_search",
                    "description": "Re-run a saved search's stored query and filters. Returns all current matches — watching does not narrow this; the unseen-only diff belongs to polling.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string", "description": "Name of the saved search to run" }
                        },
                        "required": ["name"]
                    }
                },
                {
                    "name": "remind_me_pin_saved_search",
                    "description": "Make a saved search a pinned question: a standing answer that is flagged when it goes out of date.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string", "description": "Name of the saved search to pin" }
                        },
                        "required": ["name"]
                    }
                },
                {
                    "name": "remind_me_answer_pinned",
                    "description": "Record a pinned question's answer: an existing wiki page and the live memory ids it was written from. Pins the search if needed.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string", "description": "Name of the saved search" },
                            "answer_slug": { "type": "string", "description": "Slug of the wiki page holding the answer" },
                            "evidence_ids": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": PIN_EVIDENCE_MAX, "description": "The memories the answer was written from" },
                            "as_of": { "type": "string", "description": "RFC 3339 time the evidence was read: checked_at from list_stale, or when you ran the search. Stamped as answered_at, capped at now; refused if the saved search changed after it; omitted means now" }
                        },
                        "required": ["name", "answer_slug", "evidence_ids"]
                    }
                },
                {
                    "name": "remind_me_list_stale_pinned",
                    "description": "List pinned questions whose answer is out of date, with checked_at (pass it to answer as as_of), each with its reasons, up to 5 new memory ids to read before answering again, and any evidence ids now deleted or superseded.",
                    "inputSchema": { "type": "object", "properties": {} }
                },
                {
                    "name": "remind_me_delete_saved_search",
                    "description": "Delete a saved search by name, along with the seen-memory rows its watch tracking accumulated.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string", "description": "Name of the saved search to delete" }
                        },
                        "required": ["name"]
                    }
                },
                {
                    "name": "remind_me_undo_import",
                    "description": "remind-me import: roll back a previous import, removing its memories and its tracking rows. Defaults to a dry run — pass dry_run=false to actually delete. On a sync-enabled node this soft-deletes: a tombstone without the memory's text stays, so the removal propagates to every other node. Resumable: call again until 'remaining' is 0.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "import_kind": { "type": "string", "enum": ["chat", "dbs", "mempalace"], "description": "Which import to undo" },
                            "import_id": { "type": "string", "description": "Scope to one import run. For 'chat' the chat_imports import_id; for 'dbs' the dbs_source; for 'mempalace' a drawer_id prefix. Omit to target every record of that kind." },
                            "dry_run": { "type": "boolean", "default": true, "description": "When true (the default), report what would be removed and change nothing." },
                            "limit": { "type": "integer", "default": 500, "minimum": UNDO_IMPORT_LIMIT_MIN, "maximum": UNDO_IMPORT_LIMIT_MAX, "description": "Maximum memories to remove per call. Work is resumable." }
                        },
                        "required": ["import_kind"]
                    }
                },
                {
                    "name": "remind_me_recalibrate_candidates",
                    "description": "Fetch memories whose importance classification may be stale: they look important (high base_weight, or a durable memory_type like decision/fact) yet have gone untouched for 90+ days and have never received feedback. Read-only — review each and apply changes with remind_me_reclassify (a type change) or remind_me_feedback (a pure importance nudge). Most candidates will look fine; this only narrows an unbounded set to a reviewable batch.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "limit": { "type": "integer", "default": 20, "minimum": RECALIBRATE_LIMIT_MIN, "maximum": RECALIBRATE_LIMIT_MAX, "description": "Number of importance-review candidates to return" }
                        }
                    }
                },
                {
                    "name": "remind_me_normalize_apply",
                    "description": "remind-me pipeline: write distilled normalizations back as new memories, each linked to the raw import it came from via a normalized_from metadata pointer. The raw memory is left untouched.",
                    "inputSchema": normalize_apply_input_schema()
                },
                {
                    "name": "remind_me_entity_traverse",
                    "description": "remind-me pipeline: multi-hop traversal of the typed entity-relation graph from a starting entity. Unlike remind_me_entity (one entity's direct facts) this follows entity_relations edges in both directions, so it answers questions that chain relations rather than co-mention.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string", "description": "Entity name or alias to start from (case/whitespace-insensitive)", "minLength": 1, "maxLength": 200 },
                            "hops": { "type": "integer", "default": 1, "minimum": 1, "maximum": 3, "description": "Maximum traversal depth. 1 = direct relations only." },
                            "relation": { "type": "string", "maxLength": 200, "description": "Optional: only follow edges whose relation label matches exactly" },
                            "cap": { "type": "integer", "default": 20, "minimum": 1, "maximum": 100, "description": "Max number of relation edges to return" }
                        },
                        "required": ["name"]
                    }
                },
                {
                    "name": "remind_me_wiki_write",
                    "description": "remind-me wiki: write or update a markdown wiki page.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "title": { "type": "string", "minLength": 1, "maxLength": 200, "description": "The title's slug is the page's identity — keep titles stable so [[wikilinks]] resolve" },
                            "content": { "type": "string", "minLength": 1, "maxLength": 100000, "description": "Full markdown body, REPLACING any existing content. Open with a one-sentence summary; it becomes the index entry. A leading '# Title' is added if absent." },
                            "log_note": { "type": "string", "maxLength": 500, "description": "Optional note recorded in log.md alongside the change" },
                            "if_version": { "type": "string", "description": "Write only if the page is unchanged since you read it: the version remind_me_wiki_read returned, or \"absent\" to create only. On a mismatch nothing is written. Omit to overwrite." }
                        },
                        "required": ["title", "content"]
                    }
                },
                {
                    "name": "remind_me_wiki_read",
                    "description": "Read a wiki page by slug. stale and new_evidence say whether newer memories share an entity with the ids it cites (null: it cites none).",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "response_format": { "type": "string", "enum": ["markdown", "json"], "default": "json", "description": "json (default) returns the structured record; markdown returns a human-readable summary." },
                            "slug": { "type": "string" }
                        },
                        "required": ["slug"]
                    }
                },
                {
                    "name": "remind_me_wiki_import",
                    "description": "Import a directory of Markdown files into the wiki. Each file's slug/title/topic come from its YAML front matter, falling back to its first '# ' heading then its filename. Idempotent - pages upsert on slug. Pairs with `dbs export-wiki --out-dir` from daily-backup-system.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "dir": { "type": "string" },
                            "recursive": { "type": "boolean", "default": true }
                        },
                        "required": ["dir"]
                    }
                },
                {
                    "name": "remind_me_reclassify",
                    "description": "remind-me pipeline: apply memory_type classifications. Updates each memory's decay rate to match its new type. A memory holding a global decision or question number (1001 up) keeps its type and is listed as refused.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "classifications": {
                                "type": "array",
                                "minItems": 1,
                                "maxItems": 100,
                                "items": {
                                    "type": "object",
                                    "properties": {
                                        "memory_id": { "type": "string" },
                                        "memory_type": { "type": "string" }
                                    },
                                    "required": ["memory_id", "memory_type"]
                                }
                            }
                        },
                        "required": ["classifications"]
                    }
                },
                {
                    "name": "remind_me_reclassify_batch",
                    "description": "Fetch a batch of still-unclassified memories, with content snippets, to classify and feed back through remind_me_reclassify.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "batch_size": { "type": "integer", "default": 20, "minimum": 1, "maximum": 100 }
                        }
                    }
                },
                {
                    "name": "remind_me_feedback",
                    "description": "remind-me pipeline: mark a memory helpful or unhelpful. Without `query` this is a global judgement that adjusts the memory's weight; with `query` it is recorded as feedback for similar future searches only.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "memory_id": { "type": "string" },
                            "signal": { "type": "string", "enum": ["helpful", "unhelpful"] },
                            "query": { "type": "string", "maxLength": 500 }
                        },
                        "required": ["memory_id", "signal"]
                    }
                },
                {
                    "name": "remind_me_backup",
                    "description": "remind-me admin: create a WAL-safe online backup of the memory database, beside the database file. Older backups beyond the retention count are pruned.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {}
                    }
                },
                {
                    "name": "remind_me_annotate",
                    "description": "remind-me pipeline: apply subject/predicate/object triples and entity mentions to existing memories, in batches of up to 100.",
                    "inputSchema": annotate_input_schema()
                },
                {
                    "name": "remind_me_vitality_report",
                    "description": "Vault health report: active/dormant counts, average vitality, distribution buckets, and a breakdown by category.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "response_format": { "type": "string", "enum": ["markdown", "json"], "default": "json", "description": "json (default, as the reference) returns the structured report; markdown renders it for reading." }
                        }
                    }
                },
                {
                    "name": "remind_me_wiki_load",
                    "description": "Load the whole wiki into context as one markdown document, newest-revised first up to a token budget. Overflow is listed by title so it can be read individually.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "token_budget": { "type": "integer", "default": 0, "minimum": 0, "maximum": 200000, "description": "0 means unlimited" },
                            "include_index": { "type": "boolean", "default": true }
                        }
                    }
                },
                {
                    "name": "remind_me_wiki_compile",
                    "description": "remind-me wiki: drive wiki synthesis over raw memories. With mark_integrated=false (the default) returns a brief of pending sources and never advances the watermark, so it is safe to call repeatedly. Call again with mark_integrated=true and the brief's `through` after writing the pages, so exactly that brief's sources are marked. With auto=true the server's own local model (REMIND_ME_WIKI_LLM_URL and _MODEL) writes the pages and marks each batch itself; this can take minutes per batch.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "response_format": { "type": "string", "enum": ["markdown", "json"], "default": "json", "description": "json (default) returns the structured record; markdown returns a human-readable summary." },
                            "limit": { "type": "integer", "default": 20, "minimum": 1, "maximum": 100 },
                            "mark_integrated": { "type": "boolean", "default": false },
                            "since": { "type": "string", "description": "Start a recent lane at this day (YYYY-MM-DD): later briefs and auto runs take it first and the older backlog waits. `none` drops the lane. Returns the pending counts and compiles nothing." },
                            "dry_run": { "type": "boolean", "default": false, "description": "With since: return the counts without changing anything." },
                            "through": { "type": "string", "description": "With mark_integrated=true: the `through` a brief returned. Marks exactly that brief's sources. Without it the batch is recomputed, which an edit in between can change." },
                            "auto": { "type": "boolean", "default": false, "description": "Have the configured local model write the pages. Ignores limit, mark_integrated and through." },
                            "max_batches": { "type": "integer", "default": 1, "minimum": 1, "maximum": 20, "description": "With auto=true: batches to compile before returning." },
                            "allow_shrink": { "type": "boolean", "default": false, "description": "With auto=true: accept a rewrite that shortens a page below 95% or drops one of its [[links]], headings or `backticked` details." }
                        }
                    }
                },
                {
                    "name": "remind_me_wiki_search",
                    "description": "Full-text search wiki page titles and content, ranked by BM25.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "query": { "type": "string", "minLength": 1, "maxLength": 500 },
                            "limit": { "type": "integer", "default": 10, "minimum": 1, "maximum": 50 }
                        },
                        "required": ["query"]
                    }
                },
                {
                    "name": "remind_me_wiki_list",
                    "description": "List every wiki page, most recently updated first.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "response_format": { "type": "string", "enum": ["markdown", "json"], "default": "markdown", "description": "markdown (default, as the reference) renders the wiki index; json returns count and pages." },}
                    }
                },
                {
                    "name": "remind_me_wiki_delete",
                    "description": "remind-me wiki: delete a wiki page by title or slug.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "title": {
                                "type": "string",
                                "description": "Page title or slug",
                                "minLength": 1,
                                "maxLength": 200
                            }
                        },
                        "required": ["title"]
                    }
                },
                {
                    "name": "remind_me_consolidate",
                    "description": "remind-me pipeline: find clusters of near-duplicate memories by embedding similarity and optionally merge them into one canonical representative. dry_run (default true) reports clusters — canonical, members, and each member's similarity to the canonical — without changing anything. To actually merge, review the report, write a short summary per cluster you want consolidated, then call again with dry_run=false and summaries={canonical_id: summary}; a cluster with no matching summary is skipped, not merged with a raw concatenation.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "similarity_threshold": { "type": "number", "default": 0.85, "minimum": CONSOLIDATE_SIMILARITY_MIN, "maximum": CONSOLIDATE_SIMILARITY_MAX, "description": "Minimum cosine similarity to cluster memories together. Higher = stricter." },
                            "dry_run": { "type": "boolean", "default": true, "description": "If true, report clusters without modifying data. Set false to auto-merge." },
                            "category": { "type": "string", "description": "Limit consolidation to this category" },
                            "limit": { "type": "integer", "default": 500, "minimum": CONSOLIDATE_LIMIT_MIN, "maximum": CONSOLIDATE_LIMIT_MAX, "description": "Maximum memories to consider (prevents runaway on large vaults)" },
                            "summaries": { "type": "object", "additionalProperties": { "type": "string" }, "description": "{canonical_id: summary}, one entry per cluster (from a prior dry_run=true call) you want consolidated. Required to actually merge a cluster when dry_run=false." }
                        }
                    }
                },
                {
                    "name": "remind_me_resolve",
                    "description": "Close a remind-me decision or action item with `outcome`: done, abandoned, reverted, superseded, or carded (moved to a board card, so no longer open but not done). Or record a decision's follow-up review with `review`: whether it held up, which is separate from whether it was carried out. Pass exactly one. A reverted or abandoned one loses half its weight so it stops outranking what replaced it; the prior state is kept in history.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "memory_id": { "type": "string" },
                            "outcome": { "type": "string", "enum": ["done", "abandoned", "reverted", "superseded", "carded"] },
                            "review": { "type": "string", "enum": ["held", "revised", "reverted"], "description": "Decisions only. `reverted` also sets outcome to reverted." },
                            "note": { "type": "string", "description": "Why; stored as metadata.outcome_note, or metadata.review.note for a review." },
                            "superseded_by": { "type": "string", "description": "With outcome superseded only: id of the live memory in the same project that replaces this one; sets superseded_by." }
                        },
                        "required": ["memory_id"]
                    }
                },
                {
                    "name": "remind_me_stats",
                    "description": "Get database stats and memory counts.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "response_format": { "type": "string", "enum": ["markdown", "json"], "default": "markdown" }
                        }
                    }
                }
            ]
        }
    })
}

/// Something that answers MCP JSON-RPC lines: this process's own
/// [`McpServer`], or [`daemon_proxy::DaemonProxy`] relaying to the daemon's.
pub trait Handler: Send + Sync {
    /// Answer one request line, or `None` for a notification. Never panics:
    /// a failure is a JSON-RPC error reply.
    fn handle_line(&self, line: &str) -> Option<Value>;
}

impl Handler for McpServer {
    fn handle_line(&self, line: &str) -> Option<Value> {
        dispatch_line_catching_panics(line, |l| self.handle_request(l))
    }
}

/// Serve MCP over stdin and stdout with `handler`.
pub fn run_stdio(handler: &dyn Handler) -> io::Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    let handle = stdin.lock();

    for line in handle.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(resp) = handler.handle_line(&line) {
            let resp_str = serde_json::to_string(&resp)?;
            writeln!(stdout, "{}", resp_str)?;
            stdout.flush()?;
        }
    }
    Ok(())
}

/// Runs `handler` against one line of input, converting a panic inside it
/// into the same shape of JSON-RPC error every other failure path in
/// `handle_request` returns, instead of letting it unwind out of the stdio
/// loop and take every other in-flight and future request down with it. A
/// panic inside a single tool call (an unwrap on unexpected input, an
/// out-of-bounds index) used to do exactly that, since `handle_request` ran
/// on the loop's own unguarded call stack. `db.store()`'s lock is a
/// `parking_lot::Mutex`, which does not poison on an unwind through a held
/// guard, so a caught panic mid-call leaves the database perfectly usable
/// for the next request.
///
/// Factored out from [`McpServer::run_stdio_loop`] so a test can supply a
/// deliberately-panicking `handler` and observe the wrapping behavior
/// directly, without needing a real bug in `handle_request` to trigger one.
fn dispatch_line_catching_panics(
    line: &str,
    handler: impl FnOnce(&str) -> Option<Value>,
) -> Option<Value> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler(line))) {
        Ok(resp) => resp,
        Err(_) => Some(panicked_response(line)),
    }
}

/// Add `"resultType": "complete"` to a reply's `result` object when it
/// carries none.
///
/// The `2026-07-28` MCP revision made `resultType` a required member of
/// every result — `"complete"` for an ordinary reply, `"input_required"`
/// for a multi-round-trip interim one — and a client at that revision
/// rejects a result without it; only a server negotiated at an *earlier*
/// revision gets the absent-means-complete reading. This server answers
/// `initialize` with the client's own requested version, so a client that
/// asks for `2026-07-28` is told it got it, and every subsequent reply
/// then failed that client's validation: no tool could be called at all.
///
/// Stamped unconditionally rather than per negotiated version: the
/// handler keeps no per-connection state (the streamable-HTTP transport
/// in `remind_me_remote` is stateless by design), and a pre-`2026-07-28`
/// client ignores a member it does not know, as every revision's
/// forward-compatibility rule requires. A reply that already names its
/// `resultType` — a future `input_required` — is left alone, as is a
/// JSON-RPC `error` reply, which has no `result` to stamp.
fn stamp_result_type(response: &mut Value) {
    let Some(result) = response.get_mut("result").and_then(Value::as_object_mut) else {
        return;
    };
    result
        .entry("resultType")
        .or_insert_with(|| json!("complete"));
}

/// The JSON-RPC error reply for a request whose handler panicked.
///
/// Echoes back whatever `id` the request carried (re-parsed independently
/// of `handle_request`, since that call is the one that just panicked and
/// its own parse of `id` never returned) so the client can still match this
/// error to the call it made, the same as every other error reply in
/// `handle_request` does.
/// A tool error in the shape every client can act on (ADR-0028 §3):
/// `{"error": {"code", "message", "fix"}}`, plus any `extra` fields.
fn contract_error(code: &str, message: &str, fix: &str, extra: Value) -> Value {
    let mut body = json!({ "error": { "code": code, "message": message, "fix": fix } });
    if let (Some(body), Some(extra)) = (body.as_object_mut(), extra.as_object()) {
        body.extend(extra.clone());
    }
    json!({ "isError": true, "content": [{ "type": "text", "text": body.to_string() }] })
}

/// A write refused by its `if_version` (#1487, pack D121): nothing was
/// written. Carries the current version, and when the target has one, when
/// it last changed, so the client can re-read with `read_with` and retry.
fn version_conflict(current_version: &str, updated_at: Option<&str>, read_with: &str) -> Value {
    let body = remind_me_core::version::conflict_body(current_version, updated_at, read_with);
    json!({ "isError": true, "content": [{ "type": "text", "text": body.to_string() }] })
}

/// `remind_me_brief`: validate at the boundary, build, render. A caller that
/// sends no `token_budget` gets its registry `brief_budget` (ADR-0028 §2).
fn brief_tool(store: &remind_me_core::db::Store<'_>, mut args: Value) -> Value {
    if let Some(map) = args.as_object_mut() {
        if !map.contains_key("token_budget") {
            if let Some(budget) =
                remind_me_core::clients::current_entry().and_then(|e| e.brief_budget)
            {
                map.insert("token_budget".to_string(), json!(budget));
            }
        }
    }
    let input: BriefInput = match serde_json::from_value(args) {
        Ok(input) => input,
        Err(e) => {
            return contract_error(
                "invalid_input",
                &e.to_string(),
                "send {\"project\": NAME} or {\"prompt\": TEXT}, and optionally since, token_budget, response_format",
                json!({}),
            )
        }
    };
    if let Err(e) = context_brief::check_token_budget(input.token_budget) {
        return contract_error(
            "invalid_input",
            &e.to_string(),
            "send a token_budget in range",
            json!({}),
        );
    }
    let (mode, project, prompt) =
        match brief_target(&input) {
            Ok(target) => target,
            Err(why) => return contract_error(
                "invalid_input",
                why,
                "send project for a project brief, or prompt for the memories relevant to a text",
                json!({}),
            ),
        };
    let request = context_brief::ContextRequest {
        mode,
        project,
        prompt,
        since: input.since.as_deref(),
        budget: input.token_budget,
        ..Default::default()
    };
    match context_brief::build(store, &request) {
        Ok(context_brief::Outcome::Brief(brief)) => {
            let text = match input
                .response_format
                .unwrap_or_else(configured_default_format)
            {
                ResponseFormat::Json => serde_json::to_string(&brief).unwrap_or_default(),
                ResponseFormat::Markdown => context_brief::render_markdown(&brief),
            };
            json!({ "content": [{ "type": "text", "text": text }] })
        }
        Ok(context_brief::Outcome::UnknownProject { name, suggestions }) => contract_error(
            "unknown_project",
            &context_brief::unknown_project_message(&name, &suggestions),
            "send one of the suggestions as project, or find the name with remind_me_search",
            json!({ "suggestions": suggestions }),
        ),
        Err(remind_me_core::db::StoreError::Invalid(message)) => contract_error(
            "invalid_input",
            &message,
            "fix the field named in the message",
            json!({}),
        ),
        Err(e) => contract_error(
            "internal",
            &e.to_string(),
            "retry; report it if it persists",
            json!({}),
        ),
    }
}

/// Which brief `input` asks for: Prompt mode for a non-blank `prompt`,
/// Project mode for a `project`. Both, or neither, is refused: a brief
/// answers one question.
fn brief_target(
    input: &BriefInput,
) -> Result<(context_brief::Mode, Option<&str>, Option<&str>), &'static str> {
    let blank = |v: &Option<String>| {
        v.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_none()
    };
    match (blank(&input.project), blank(&input.prompt)) {
        (false, true) => Ok((context_brief::Mode::Project, input.project.as_deref(), None)),
        (true, false) => Ok((context_brief::Mode::Prompt, None, input.prompt.as_deref())),
        (false, false) => Err("send project or prompt, not both"),
        (true, true) => Err("`project` or `prompt` is required"),
    }
}

fn panicked_response(request_json: &str) -> Value {
    error_response(request_json, "internal error: request handler panicked")
}

/// A JSON-RPC internal error answering `request_json`.
fn error_response(request_json: &str, message: &str) -> Value {
    let req_id = serde_json::from_str::<Value>(request_json)
        .ok()
        .and_then(|v| v.get("id").cloned())
        .unwrap_or(json!(1));
    json!({
        "jsonrpc": "2.0",
        "id": req_id,
        "error": {
            "code": -32603,
            "message": message
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    thread_local! {
        /// Set by [`handler_view`]: `tools/list` returns every handler under
        /// its own name, for the tests that check a handler's declared schema
        /// rather than the public surface built from it.
        pub(super) static HANDLER_VIEW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// Switch this test's thread to the handler view until the guard drops.
    fn handler_view() -> impl Drop {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                HANDLER_VIEW.with(|v| v.set(false));
            }
        }
        HANDLER_VIEW.with(|v| v.set(true));
        Reset
    }

    /// Held by every test that reads or sets `REMIND_ME_EMBEDDING_BACKEND`
    /// (a process-global env var), **and by every test that calls
    /// `remind_me_server_status`**: that tool's `embeddings` override
    /// (`#90`) runs `embedder::embedding_status`, a live probe of whatever
    /// backend the env names, through a process-global availability cache
    /// whose lock is released during the network round trip. A status call
    /// racing a test that has pointed the env at a one-shot fake daemon can
    /// therefore consume that daemon's single connection, or record a
    /// failed probe in the cache under the same fingerprint, and make the
    /// other test's "active" assertion fail. Same convention as
    /// `remind_me_core`'s own `sync_test.rs`/`status_test.rs` `ENV_LOCK`.
    ///
    /// The lock alone cannot isolate a test that *installs* a backend:
    /// `remind_me_add` and `remind_me_search` reach the same probe and are
    /// called by tests that have no reason to take it. The one test that
    /// installs a live configuration therefore runs in a child process
    /// instead (`run_in_child`), and the parent never sets those variables.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    /// A fake Ollama daemon for exactly one embedding probe: accepts one
    /// connection, reads the whole request (head and `Content-Length`
    /// body), answers with a two-dimensional embedding and closes. One
    /// overall `deadline` bounds every step: the accept loop, each read
    /// (its timeout is the time remaining) and the write. A probe that
    /// never arrives or stalls fails with a reason instead of hanging the
    /// thread; the caller's own deadline bounds the `join`.
    fn fake_ollama_once(
        listener: std::net::TcpListener,
        deadline: std::time::Duration,
    ) -> std::thread::JoinHandle<Result<(), String>> {
        use std::io::{Read, Write};
        use std::time::{Duration, Instant};
        std::thread::spawn(move || {
            let started = Instant::now();
            let remaining = |what: &str| -> Result<Duration, String> {
                deadline
                    .checked_sub(started.elapsed())
                    .filter(|d| !d.is_zero())
                    .ok_or_else(|| format!("deadline {deadline:?} passed before {what}"))
            };

            listener
                .set_nonblocking(true)
                .map_err(|e| format!("set_nonblocking: {e}"))?;
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        remaining("a probe connected")?;
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => return Err(format!("accept: {e}")),
                }
            };
            stream
                .set_nonblocking(false)
                .map_err(|e| format!("set_blocking: {e}"))?;

            // Read the head, then exactly the declared body, so the response
            // never races the client's own write. Every read is bounded by
            // the time left on the overall deadline.
            let mut raw = Vec::new();
            let mut chunk = [0u8; 4096];
            let mut read_some = |raw: &mut Vec<u8>, what: &str| -> Result<(), String> {
                stream
                    .set_read_timeout(Some(remaining(what)?))
                    .map_err(|e| format!("set_read_timeout: {e}"))?;
                let n = stream
                    .read(&mut chunk)
                    .map_err(|e| format!("reading {what}: {e}"))?;
                if n == 0 {
                    return Err(format!("client closed before {what} completed"));
                }
                raw.extend_from_slice(&chunk[..n]);
                Ok(())
            };
            let head_end = loop {
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
                read_some(&mut raw, "the request head")?;
            };
            let head = String::from_utf8_lossy(&raw[..head_end]).to_string();
            let content_length: usize = head
                .lines()
                .find_map(|l| {
                    let (name, value) = l.split_once(':')?;
                    name.trim()
                        .eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse().ok())
                        .flatten()
                })
                .unwrap_or(0);
            while raw.len() - head_end < content_length {
                read_some(&mut raw, "the request body")?;
            }

            let body = serde_json::json!({ "embeddings": [[1.0, 0.0]] }).to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream
                .set_write_timeout(Some(remaining("the response write")?))
                .map_err(|e| format!("set_write_timeout: {e}"))?;
            stream
                .write_all(response.as_bytes())
                .map_err(|e| format!("writing response: {e}"))?;
            Ok(())
        })
    }

    /// Selects the one scenario this test binary runs in child mode: the
    /// environment-mutating active-embeddings fixture below.
    const CHILD_SCENARIO_VAR: &str = "REMIND_ME_MCP_TEST_CHILD_SCENARIO";

    /// Attempts to terminate `child` and reap it within `deadline`, polling
    /// rather than blocking so a hung child cannot hang the parent, and
    /// returns a description that says plainly when cleanup did not succeed.
    fn terminate_child(child: &mut std::process::Child, deadline: std::time::Duration) -> String {
        let kill = child.kill();
        let started = std::time::Instant::now();
        let reaped = loop {
            match child.try_wait() {
                Ok(Some(status)) => break Ok(Some(status)),
                Ok(None) if started.elapsed() >= deadline => break Ok(None),
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(10)),
                Err(e) => break Err(e),
            }
        };
        match (kill, reaped) {
            (Ok(()), Ok(Some(status))) => format!("child killed and reaped ({status})"),
            (Ok(()), Ok(None)) => {
                format!("child killed but NOT reaped within {deadline:?}; it may still be running")
            }
            (Ok(()), Err(e)) => {
                format!("child killed but polling failed: {e}; it may still be running")
            }
            (Err(k), Ok(Some(status))) => {
                format!("kill failed ({k}) but the child exited ({status})")
            }
            (Err(k), Ok(None)) => {
                format!("kill FAILED ({k}) and the child is still running after {deadline:?}")
            }
            (Err(k), Err(w)) => {
                format!(
                    "kill FAILED ({k}) and polling failed ({w}); the child may still be running"
                )
            }
        }
    }

    /// Runs `test_name`'s body in a child process (this same test binary,
    /// re-executed with `CHILD_SCENARIO_VAR` set) and asserts it exits
    /// cleanly within `deadline`. The parent process never installs the
    /// scenario's environment, so no other test in this binary, however it
    /// reaches the embedding probe, can observe it or consume its fixture.
    /// Returns `true` in the child, after running `body`.
    fn run_in_child(test_name: &str, deadline: std::time::Duration, body: fn()) -> bool {
        use std::process::{Command, Stdio};
        if std::env::var(CHILD_SCENARIO_VAR).as_deref() == Ok(test_name) {
            body();
            return true;
        }
        let exe = std::env::current_exe().expect("locate the running test binary");
        let mut child = Command::new(exe)
            .args([
                "--exact",
                &format!("tests::{test_name}"),
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_SCENARIO_VAR, test_name)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn child test process");
        let started = std::time::Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    let output = child.wait_with_output().expect("collect child output");
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    assert!(
                        status.success(),
                        "child `{test_name}` failed ({status}):\n{stderr}"
                    );
                    return false;
                }
                Ok(None) => {}
                Err(poll_error) => {
                    let cleanup = terminate_child(&mut child, std::time::Duration::from_secs(5));
                    panic!("polling child `{test_name}` failed: {poll_error}; {cleanup}");
                }
            }
            if started.elapsed() > deadline {
                let cleanup = terminate_child(&mut child, std::time::Duration::from_secs(5));
                panic!("child `{test_name}` exceeded {deadline:?}; {cleanup}");
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[test]
    fn a_panicking_handler_produces_an_internal_error_response_instead_of_unwinding() {
        let resp = dispatch_line_catching_panics(
            r#"{"jsonrpc":"2.0","id":42,"method":"whatever"}"#,
            |_line| panic!("simulated handler panic"),
        )
        .unwrap();
        assert_eq!(resp["jsonrpc"], "2.0");
        assert_eq!(resp["id"], 42);
        assert_eq!(resp["error"]["code"], -32603);
    }

    #[test]
    fn a_panicking_handler_on_unparseable_input_gets_the_fallback_id() {
        let resp =
            dispatch_line_catching_panics("not even json", |_line| panic!("simulated panic"))
                .unwrap();
        assert_eq!(resp["id"], 1);
        assert_eq!(resp["error"]["code"], -32603);
    }

    #[test]
    fn a_non_panicking_handler_passes_its_response_through_unchanged() {
        let resp = dispatch_line_catching_panics(r#"{"id":7}"#, |_line| {
            Some(json!({ "jsonrpc": "2.0", "id": 7, "result": {} }))
        });
        assert_eq!(
            resp,
            Some(json!({ "jsonrpc": "2.0", "id": 7, "result": {} }))
        );
    }

    #[test]
    fn a_non_panicking_handler_that_returns_none_passes_none_through() {
        // Matches notifications, which `handle_request` also answers with
        // `None` -- the stdio loop must not synthesize a response for them.
        let resp =
            dispatch_line_catching_panics(r#"{"method":"notifications/initialized"}"#, |_line| {
                None
            });
        assert_eq!(resp, None);
    }

    #[test]
    fn a_caught_panic_while_holding_the_db_lock_still_leaves_it_usable() {
        // What makes catching the panic here safe rather than merely quiet:
        // unwinding through a held `db.store()` guard runs its destructor the
        // same as any other scope exit, and `parking_lot::Mutex` (unlike
        // `std::sync::Mutex`) never poisons on that unwind -- so the lock is
        // free again by the time `catch_unwind` returns. A synthetic panic
        // stands in for whatever future bug in `handle_request` would
        // trigger this for real, since no request panics through real
        // dispatch today.
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        let resp = dispatch_line_catching_panics(r#"{"id":1}"#, |_line| {
            let _guard = server.db.store();
            panic!("simulated panic while a connection guard is live")
        });
        assert_eq!(resp.unwrap()["error"]["code"], -32603);

        let ping = json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" });
        let resp = server.handle_request(&ping.to_string()).unwrap();
        assert_eq!(resp["result"], json!({ "resultType": "complete" }));
    }

    #[test]
    fn test_mcp_initialize_dynamic_version() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        let req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2026-07-28"
            }
        });
        let resp = server.handle_request(&req.to_string()).unwrap();
        assert_eq!(resp["result"]["protocolVersion"], "2026-07-28");
        assert_eq!(resp["result"]["capabilities"]["tools"]["listChanged"], true);
    }

    /// A `2026-07-28` client requires `resultType` on every result, and a
    /// server that echoes that version in `initialize` has promised it.
    /// Before this stamp every tool call was rejected by such a client as
    /// malformed — the symptom that motivated it. Every method that answers
    /// with a `result` carries the member; a JSON-RPC `error` does not.
    #[test]
    fn every_result_carries_result_type_complete() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        let with_result = [
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
                    "params": { "protocolVersion": "2026-07-28" } }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }),
            json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
            json!({ "jsonrpc": "2.0", "id": 4, "method": "resources/list" }),
            json!({ "jsonrpc": "2.0", "id": 5, "method": "resources/read",
                    "params": { "uri": "memory://stats" } }),
            json!({ "jsonrpc": "2.0", "id": 6, "method": "prompts/list" }),
            json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call",
                    "params": { "name": "remind_me_add",
                                "arguments": { "content": "resultType is required" } } }),
            // A tool execution error is still a result, not a JSON-RPC error.
            json!({ "jsonrpc": "2.0", "id": 8, "method": "tools/call",
                    "params": { "name": "remind_me_get",
                                "arguments": { "memory_id": "mem_missing" } } }),
        ];
        for req in with_result {
            let resp = server.handle_request(&req.to_string()).unwrap();
            assert_eq!(
                resp["result"]["resultType"], "complete",
                "{} must answer with resultType: complete — got {resp}",
                req["method"]
            );
        }
        let error_req = json!({ "jsonrpc": "2.0", "id": 9, "method": "no/such/method" });
        let resp = server.handle_request(&error_req.to_string()).unwrap();
        assert!(resp.get("result").is_none(), "{resp}");
        assert_eq!(resp["error"]["code"], -32601);

        // A result that already names its type is left alone.
        let mut interim = json!({ "jsonrpc": "2.0", "id": 10,
                                  "result": { "resultType": "input_required" } });
        stamp_result_type(&mut interim);
        assert_eq!(interim["result"]["resultType"], "input_required");
    }

    fn call(server: &McpServer, name: &str, args: Value) -> Value {
        let req = json!({
            "jsonrpc": "2.0", "id": 9, "method": "tools/call",
            "params": { "name": name, "arguments": args }
        });
        server.handle_request(&req.to_string()).unwrap()["result"].clone()
    }

    fn text_of(result: &Value) -> String {
        result["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .to_string()
    }

    /// Add `content` and return its id.
    fn add(server: &McpServer, content: &str) -> String {
        let added = call(server, "remind_me_add", json!({ "content": content }));
        serde_json::from_str::<Value>(&text_of(&added)).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    fn long_body(tail: &str) -> String {
        format!("Compactness {} {tail}", "filler ".repeat(60))
    }

    #[test]
    fn search_is_compact_by_default() {
        let server = McpServer::new(Database::open_in_memory().unwrap());
        let id = add(&server, &long_body("ENDMARK"));

        let text = text_of(&call(
            &server,
            "remind_me_search",
            json!({ "query": "Compactness" }),
        ));
        assert!(text.contains(&format!("- `{id}` · ")), "{text}");
        assert!(text.contains('…'), "{text}");
        assert!(!text.contains("ENDMARK"), "compact must not carry the body");

        let full = text_of(&call(
            &server,
            "remind_me_search",
            json!({ "query": "Compactness", "detail": "full" }),
        ));
        assert!(full.contains("ENDMARK"), "{full}");
    }

    #[test]
    fn compact_json_carries_a_snippet_not_the_memory() {
        let server = McpServer::new(Database::open_in_memory().unwrap());
        let id = add(&server, &long_body("ENDMARK"));

        let res = call(
            &server,
            "remind_me_search",
            json!({ "query": "Compactness", "response_format": "json" }),
        );
        let res: Value = serde_json::from_str(&text_of(&res)).unwrap();
        let hit = &res["memories"][0];
        assert_eq!(hit["id"], id.as_str());
        assert!(hit["snippet"].as_str().unwrap().starts_with("Compactness"));
        assert!(hit.get("memory").is_none(), "{hit}");
        assert_eq!(res["trimmed"], 0);
    }

    #[test]
    fn a_blank_query_with_a_window_searches_and_keeps_its_shaping_options() {
        let server = McpServer::new(Database::open_in_memory().unwrap());
        let id = add(&server, &long_body("ENDMARK"));
        let windowed = |extra: Value| {
            let mut args = json!({ "query": "", "since": "1h" });
            args.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            call(&server, "remind_me_search", args)
        };

        let compact = text_of(&windowed(json!({})));
        assert!(compact.contains(&format!("- `{id}` · ")), "{compact}");
        assert!(
            !compact.contains("ENDMARK"),
            "compact must not carry the body"
        );

        let full = windowed(json!({ "detail": "full" }));
        assert!(full.get("isError").is_none(), "{}", text_of(&full));
        assert!(text_of(&full).contains("ENDMARK"), "{}", text_of(&full));

        add(&server, &long_body("second"));
        let tight = text_of(&windowed(json!({ "detail": "full", "token_budget": 100 })));
        assert!(tight.contains("Trimmed:"), "{tight}");

        let future = windowed(json!({ "since": "2999-01-01T00:00:00Z" }));
        assert!(
            text_of(&future).contains("No memories"),
            "{}",
            text_of(&future)
        );

        // No `query` at all: the window alone still lists.
        for bound in [
            json!({ "since": "1h" }),
            json!({ "until": "2999-01-01T00:00:00Z" }),
        ] {
            let listed = call(&server, "remind_me_search", bound.clone());
            assert!(
                listed.get("isError").is_none(),
                "{bound}: {}",
                text_of(&listed)
            );
            assert!(
                text_of(&listed).contains(&id),
                "{bound}: {}",
                text_of(&listed)
            );
        }
    }

    #[test]
    fn a_window_leaves_dialogs_out_unless_asked_and_falls_back_to_them() {
        let server = McpServer::new(Database::open_in_memory().unwrap());
        let add_in = |content: &str, category: &str| {
            call(
                &server,
                "remind_me_add",
                json!({ "content": content, "category": category }),
            );
        };
        let window = |extra: Value| {
            let mut args = json!({ "since": "1h" });
            args.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            text_of(&call(&server, "remind_me_search", args))
        };

        add_in("Gamma dialog turn", "dialog");
        let fallback = window(json!({}));
        assert!(fallback.contains("Gamma dialog turn"), "{fallback}");
        assert!(fallback.contains("Raw sessions"), "{fallback}");

        add_in("Gamma refined fact", "fact");
        let refined = window(json!({}));
        assert!(refined.contains("Gamma refined fact"), "{refined}");
        assert!(!refined.contains("Gamma dialog turn"), "{refined}");

        let raw = window(json!({ "include_raw": true }));
        assert!(raw.contains("Gamma refined fact"), "{raw}");
        assert!(
            raw.contains("Gamma dialog turn"),
            "include_raw was dropped: {raw}"
        );
    }

    #[test]
    fn search_finds_a_task_link_by_kind_or_by_its_uuid_alone() {
        let server = McpServer::new(Database::open_in_memory().unwrap());
        let uuid = "0b9f2c1e-4d3a-4e5f-9a6b-7c8d9e0f1a2b";
        let id = add(&server, &format!("Blocked on tick:{uuid} landing first"));
        add(&server, "No task here");

        for lookup in [
            json!({ "reference_kind": "task" }),
            json!({ "reference": uuid }),
            json!({ "reference": uuid, "reference_kind": "task" }),
        ] {
            let found = call(&server, "remind_me_search", lookup.clone());
            let text = text_of(&found);
            assert!(found.get("isError").is_none(), "{lookup}: {text}");
            assert!(text.contains(&id), "{lookup}: {text}");
            assert!(!text.contains("No task here"), "{lookup}: {text}");
        }
    }

    #[test]
    fn a_window_narrows_by_what_it_applies_and_refuses_what_it_does_not() {
        let server = McpServer::new(Database::open_in_memory().unwrap());
        for (content, category, tag) in [
            ("Alpha window", "fact", "wanted"),
            ("Beta window", "note", "other"),
        ] {
            call(
                &server,
                "remind_me_add",
                json!({ "content": content, "category": category, "tags": [tag] }),
            );
        }

        for narrowing in [
            json!({ "since": "1h", "category": "fact" }),
            json!({ "query": "", "since": "1h", "tags": ["wanted"] }),
        ] {
            let narrowed = call(&server, "remind_me_search", narrowing.clone());
            let text = text_of(&narrowed);
            assert!(narrowed.get("isError").is_none(), "{narrowing}: {text}");
            assert!(text.contains("Alpha window"), "{narrowing}: {text}");
            assert!(
                !text.contains("Beta window"),
                "{narrowing} was dropped: {text}"
            );
        }

        for unapplied in [
            json!({ "since": "1h", "source": "chat" }),
            json!({ "since": "1h", "offset": 1 }),
        ] {
            let refused = call(&server, "remind_me_search", unapplied.clone());
            assert_eq!(refused["isError"], true, "{unapplied} was silently dropped");
            assert!(
                text_of(&refused).contains("list that window"),
                "{unapplied}"
            );
        }
    }

    #[test]
    fn a_search_without_a_query_lists_under_its_filters_and_refuses_ranking_options() {
        let server = McpServer::new(Database::open_in_memory().unwrap());
        for (content, category) in [("Alpha listing", "fact"), ("Beta listing", "note")] {
            call(
                &server,
                "remind_me_add",
                json!({ "content": content, "category": category }),
            );
        }

        let listed = call(
            &server,
            "remind_me_search",
            json!({ "query": "", "category": "fact" }),
        );
        let text = text_of(&listed);
        assert!(listed.get("isError").is_none(), "{text}");
        assert!(text.contains("Alpha listing"), "{text}");
        assert!(
            !text.contains("Beta listing"),
            "category filter was dropped: {text}"
        );

        for shaped in [
            json!({ "detail": "full" }),
            json!({ "token_budget": 10 }),
            json!({ "include_expired": true }),
            json!({ "min_confidence": 0.9 }),
            json!({ "min_vitality": 0.5 }),
        ] {
            let refused = call(&server, "remind_me_search", shaped.clone());
            assert_eq!(refused["isError"], true, "{shaped} was silently dropped");
            assert!(text_of(&refused).contains("without `query`"), "{shaped}");
        }
    }

    #[test]
    fn a_trimmed_search_names_the_dropped_ids_and_get_fetches_them() {
        let server = McpServer::new(Database::open_in_memory().unwrap());
        for i in 0..3 {
            add(&server, &long_body(&i.to_string()));
        }
        let search = |format: &str| {
            text_of(&call(
                &server,
                "remind_me_search",
                json!({ "query": "Compactness", "detail": "full", "token_budget": 100, "response_format": format }),
            ))
        };

        let res: Value = serde_json::from_str(&search("json")).unwrap();
        let dropped = res["trimmed_ids"].as_array().unwrap().clone();
        assert_eq!(dropped.len(), 2, "{res}");

        let text = search("markdown");
        assert!(text.contains("remind_me_get"), "{text}");
        for id in &dropped {
            assert!(
                text.contains(&format!("`{}`", id.as_str().unwrap())),
                "{text}"
            );
        }

        let got = call(
            &server,
            "remind_me_get",
            json!({ "memory_ids": [dropped[0], dropped[1], "mem_missing"] }),
        );
        let got: Value = serde_json::from_str(&text_of(&got)).unwrap();
        assert_eq!(got["memories"].as_array().unwrap().len(), 2, "{got}");
        assert_eq!(got["missing"], json!(["mem_missing"]));
    }

    #[test]
    fn get_rejects_bad_memory_ids() {
        let server = McpServer::new(Database::open_in_memory().unwrap());
        let too_many: Vec<String> = (0..=GET_IDS_MAX).map(|i| format!("m{i}")).collect();
        for args in [
            json!({ "memory_ids": [] }),
            json!({ "memory_ids": too_many }),
            json!({ "memory_ids": [1] }),
            json!({ "memory_ids": "m1" }),
            json!({ "memory_ids": ["m1"], "memory_id": "m1" }),
        ] {
            assert_eq!(
                call(&server, "remind_me_get", args.clone())["isError"],
                true,
                "{args}"
            );
        }
    }

    #[test]
    fn every_handler_is_a_public_tool_or_an_alias_and_every_alias_has_a_handler() {
        use remind_me_core::tool_profiles::{group_of, replacement, ALIASES};
        let _handlers = handler_view();
        let server = McpServer::new(Database::open_in_memory().unwrap());
        let req = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
        let resp = server.handle_request(&req.to_string()).unwrap();
        let handlers: Vec<String> = resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str().map(str::to_string))
            .collect();

        // A handler in neither table would be unreachable under any narrowed
        // profile and missing from the public list: a tool nobody can find.
        for handler in &handlers {
            assert!(
                group_of(handler).is_some(),
                "{handler} is neither a public tool nor an alias"
            );
        }
        for (old, _) in ALIASES {
            assert!(
                handlers.iter().any(|h| h == old),
                "alias {old} has no handler"
            );
            assert!(replacement(old).is_some());
        }
    }

    #[test]
    fn test_crud_tools_are_registered() {
        let _handlers = handler_view();
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        let req = json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/list" });
        let resp = server.handle_request(&req.to_string()).unwrap();
        let names: Vec<&str> = resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();

        for expected in [
            "remind_me_list",
            "remind_me_update",
            "remind_me_delete",
            "remind_me_session_timeline",
        ] {
            assert!(names.contains(&expected), "{} not in tools/list", expected);
        }
    }

    #[test]
    fn a_reference_search_leaves_out_sensitive_memories_unless_asked() {
        let server = McpServer::new(Database::open_in_memory().unwrap());
        call(
            &server,
            "remind_me_add",
            json!({ "content": "Open note on o/r#77" }),
        );
        call(
            &server,
            "remind_me_add",
            json!({ "content": "Private note on o/r#77", "sensitive": true }),
        );
        let found = |args: Value| {
            let result = call(&server, "remind_me_search", args);
            serde_json::from_str::<Value>(&text_of(&result)).unwrap()
        };

        let plain = found(json!({ "reference": "o/r#77" }));
        assert_eq!(plain["count"], 1, "{plain}");
        assert!(!plain.to_string().contains("Private"), "{plain}");
        let all = found(json!({ "reference": "o/r#77", "include_sensitive": true }));
        assert_eq!(all["count"], 2, "{all}");

        let scoped = call(
            &server,
            "remind_me_search",
            json!({ "reference": "o/r#77", "project": "elsewhere" }),
        );
        assert_eq!(
            scoped["isError"], true,
            "a scope it cannot honour is refused"
        );
    }

    #[test]
    fn the_published_get_schema_does_not_require_a_memory_id() {
        // `capture_id` alone is a complete call, so the merged tool cannot
        // require `memory_id`.
        let server = McpServer::new(Database::open_in_memory().unwrap());
        let req = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
        let resp = server.handle_request(&req.to_string()).unwrap();
        let get = resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "remind_me_get")
            .cloned()
            .unwrap();
        assert!(get["inputSchema"].get("required").is_none(), "{get}");
        assert!(get["inputSchema"]["properties"]["capture_id"].is_object());
    }

    #[test]
    fn references_tool_is_registered_and_reverse_lookup_works() {
        let _handlers = handler_view();
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        let req = json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/list" });
        let resp = server.handle_request(&req.to_string()).unwrap();
        let names: Vec<&str> = resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"remind_me_references"));

        let added = call(
            &server,
            "remind_me_add",
            json!({ "content": "Shipped o/r#321 in 3ac9f797" }),
        );
        let id = serde_json::from_str::<Value>(&text_of(&added)).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();

        let by_value = call(
            &server,
            "remind_me_references",
            json!({ "value": "o/r#321" }),
        );
        let found: Value = serde_json::from_str(&text_of(&by_value)).unwrap();
        assert_eq!(found["count"], 1, "{found}");
        assert_eq!(found["references"][0]["memory_id"], id.as_str());
        assert_eq!(found["references"][0]["memory"]["id"], id.as_str());

        let by_memory = call(&server, "remind_me_references", json!({ "memory_id": id }));
        let found: Value = serde_json::from_str(&text_of(&by_memory)).unwrap();
        assert_eq!(found["count"], 2, "{found}");

        let none = call(&server, "remind_me_references", json!({}));
        assert_eq!(none["isError"], true);

        let got = call(&server, "remind_me_get", json!({ "memory_id": id }));
        let got: Value = serde_json::from_str(&text_of(&got)).unwrap();
        assert_eq!(got["references"].as_array().unwrap().len(), 2);

        let searched = call(
            &server,
            "remind_me_search",
            json!({ "query": "Shipped", "response_format": "json", "detail": "full" }),
        );
        let searched: Value = serde_json::from_str(&text_of(&searched)).unwrap();
        assert_eq!(
            searched["memories"][0]["memory"]["references"]
                .as_array()
                .unwrap()
                .len(),
            2,
            "{searched}"
        );
        let md = call(
            &server,
            "remind_me_search",
            json!({ "query": "Shipped", "detail": "full" }),
        );
        assert!(
            text_of(&md).contains("refs: commit:3ac9f797, issue:o/r#321"),
            "{}",
            text_of(&md)
        );
    }

    #[test]
    fn capture_transcript_stores_one_capture_per_session_with_the_callers_context() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        let line = |text: &str| {
            json!({"type": "user", "sessionId": "cloud-1", "cwd": "/nowhere/here",
                   "message": {"role": "user", "content": text}})
            .to_string()
        };
        let args = |transcript: String| {
            json!({ "session_id": "cloud-1", "transcript": transcript, "reason": "stop",
                    "project": "rusty_mill", "git_branch": "main", "cwd": "/home/user/rusty_mill" })
        };

        let first = call(
            &server,
            "remind_me_capture_transcript",
            args(line("ship it")),
        );
        assert!(first.get("isError").is_none(), "{first}");
        let first: Value = serde_json::from_str(&text_of(&first)).unwrap();
        let grown = format!("{}\n{}", line("ship it"), line("and test it"));
        let second = call(&server, "remind_me_capture_transcript", args(grown));
        let second: Value = serde_json::from_str(&text_of(&second)).unwrap();
        assert_eq!(first["capture_id"], second["capture_id"]);
        assert_eq!(second["messages"], 2);

        let got = call(
            &server,
            "remind_me_get",
            json!({ "memory_id": second["dialog_id"], "response_format": "json" }),
        );
        let dialog: Value = serde_json::from_str(&text_of(&got)).unwrap();
        assert_eq!(dialog["project"], "rusty_mill");
        assert_eq!(dialog["git_branch"], "main");
        assert_eq!(dialog["cwd"], "/home/user/rusty_mill");
    }

    #[test]
    fn capture_transcript_refuses_bad_input() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        for args in [
            json!({ "transcript": "{}" }),
            json!({ "session_id": "s", "transcript": "" }),
            json!({ "session_id": "s", "transcript": "{}", "reason": "later" }),
            json!({ "session_id": "s", "transcript": "x".repeat(remind_me_core::transcript::MAX_TRANSCRIPT_BYTES + 1) }),
        ] {
            let result = call(&server, "remind_me_capture_transcript", args);
            assert_eq!(result["isError"], true, "{result}");
        }
    }

    #[test]
    fn capture_transcript_bounds_what_travels_not_what_it_decodes_to() {
        use remind_me_core::transcript::MAX_TRANSCRIPT_BYTES;
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        // Quote-heavy: under the limit decoded, twice it once escaped.
        let heavy = "\"".repeat(MAX_TRANSCRIPT_BYTES / 2 + 1);
        let result = call(
            &server,
            "remind_me_capture_transcript",
            json!({ "session_id": "s", "transcript": heavy }),
        );
        assert_eq!(result["isError"], true, "{result}");
        assert!(text_of(&result).contains("JSON-escaped"), "{result}");

        // The worst transcript the limit admits still fits a 4 MiB body.
        let at_limit = "\"".repeat(MAX_TRANSCRIPT_BYTES / 2);
        let body = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "remind_me_capture_transcript", "arguments": {
                "session_id": "x".repeat(200), "transcript": at_limit, "reason": "precompact",
                "project": "p".repeat(200), "git_remote": "r".repeat(500),
                "git_branch": "b".repeat(250), "git_sha": "0".repeat(40), "cwd": "c".repeat(4096),
            }},
        });
        assert!(serde_json::to_vec(&body).unwrap().len() <= 4 * 1024 * 1024);
    }

    #[test]
    fn test_session_timeline_answers_for_an_empty_store_and_an_unknown_session() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let listed = call(
            &server,
            "remind_me_session_timeline",
            json!({ "response_format": "markdown" }),
        );
        assert!(listed.get("isError").is_none(), "{listed}");
        assert!(text_of(&listed).contains("No sessions recorded"));

        let as_json = call(
            &server,
            "remind_me_session_timeline",
            json!({ "response_format": "json", "limit": 3 }),
        );
        let parsed: Value = serde_json::from_str(&text_of(&as_json)).unwrap();
        assert_eq!(parsed["count"], 0);

        let unknown = call(
            &server,
            "remind_me_session_timeline",
            json!({ "session_id": "nope" }),
        );
        assert!(text_of(&unknown).contains("No session found"));
    }

    #[test]
    fn test_crud_tools_round_trip_over_jsonrpc() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let added = call(
            &server,
            "remind_me_add",
            json!({ "content": "a fact worth keeping" }),
        );
        let id = serde_json::from_str::<Value>(&text_of(&added)).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();

        // `json` is explicit now: `remind_me_list` defaults to Markdown,
        // matching the reference's `MemoryListInput` (#224). This test is
        // about the round trip, not the rendering, so it asks for the
        // structured form rather than parsing prose.
        let listed = call(
            &server,
            "remind_me_list",
            json!({ "response_format": "json" }),
        );
        let page: Value = serde_json::from_str(&text_of(&listed)).unwrap();
        assert_eq!(page["total"], 1);
        assert_eq!(page["memories"][0]["id"], id);

        let updated = call(
            &server,
            "remind_me_update",
            json!({ "memory_id": id, "content": "a revised fact" }),
        );
        assert!(
            updated.get("isError").is_none(),
            "update failed: {:?}",
            updated
        );
        assert!(text_of(&updated).contains("a revised fact"));

        let deleted = call(&server, "remind_me_delete", json!({ "memory_id": id }));
        assert!(
            deleted.get("isError").is_none(),
            "delete failed: {:?}",
            deleted
        );

        let after = call(
            &server,
            "remind_me_list",
            json!({ "response_format": "json" }),
        );
        assert_eq!(
            serde_json::from_str::<Value>(&text_of(&after)).unwrap()["total"],
            0
        );
    }

    #[test]
    fn test_crud_tools_surface_errors() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let missing = call(
            &server,
            "remind_me_delete",
            json!({ "memory_id": "mem_nope" }),
        );
        assert_eq!(missing["isError"], true);

        let no_fields = call(
            &server,
            "remind_me_update",
            json!({ "memory_id": "mem_nope" }),
        );
        assert_eq!(no_fields["isError"], true);

        // `limit` is typed usize; a negative value must be an input error rather
        // than a silent clamp to zero.
        let bad_limit = call(&server, "remind_me_list", json!({ "limit": -3 }));
        assert_eq!(bad_limit["isError"], true);
    }

    #[test]
    fn test_feedback_tool_both_modes() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let added = call(&server, "remind_me_add", json!({ "content": "a fact" }));
        let id = serde_json::from_str::<Value>(&text_of(&added)).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();

        // Global: no query, so the weight moves and the response reports it.
        let global = call(
            &server,
            "remind_me_feedback",
            json!({ "memory_id": id, "signal": "helpful" }),
        );
        assert!(global.get("isError").is_none(), "failed: {:?}", global);
        let body: Value = serde_json::from_str(&text_of(&global)).unwrap();
        assert_eq!(body["signal"], "helpful");
        assert!(body["vitality"].as_f64().unwrap() > 1.0);

        // Contextual: a query is supplied, so vitality is reported unchanged.
        let contextual = call(
            &server,
            "remind_me_feedback",
            json!({ "memory_id": id, "signal": "unhelpful", "query": "some question" }),
        );
        let after: Value = serde_json::from_str(&text_of(&contextual)).unwrap();
        assert_eq!(after["vitality"], body["vitality"]);
    }

    #[test]
    fn test_feedback_rejects_a_bad_signal_and_unknown_memory() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let bad = call(
            &server,
            "remind_me_feedback",
            json!({ "memory_id": "mem_x", "signal": "maybe" }),
        );
        assert_eq!(bad["isError"], true, "signal is a closed set of two values");

        let missing = call(
            &server,
            "remind_me_feedback",
            json!({ "memory_id": "mem_nope", "signal": "helpful" }),
        );
        assert_eq!(missing["isError"], true);
    }

    #[test]
    fn test_backup_tool_is_registered_and_takes_no_parameters() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        let req = json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list" });
        let resp = server.handle_request(&req.to_string()).unwrap();
        let tool = resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "remind_me_backup")
            .expect("remind_me_backup not in tools/list");

        assert!(
            tool["inputSchema"]["properties"]
                .as_object()
                .unwrap()
                .is_empty(),
            "backup takes no caller-supplied destination"
        );
    }

    #[test]
    fn test_backup_of_an_in_memory_database_reports_why() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let result = call(&server, "remind_me_backup", json!({}));
        assert_eq!(result["isError"], true);
        assert!(
            text_of(&result).contains("in memory"),
            "expected an explanation, got: {}",
            text_of(&result)
        );
    }

    #[test]
    fn test_remind_me_get_schema_advertises_memory_id_as_required() {
        // The handler's own schema: the public `get` also takes `capture_id`
        // alone, so it requires nothing.
        let _handlers = handler_view();
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        let listed = server
            .handle_request(
                &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string(),
            )
            .unwrap();
        let tools = listed["result"]["tools"].as_array().unwrap().clone();
        let tool = tools
            .iter()
            .find(|t| t["name"] == "remind_me_get")
            .expect("remind_me_get must still be declared");

        let props = tool["inputSchema"]["properties"].as_object().unwrap();
        assert!(
            props.contains_key("memory_id"),
            "memory_id must be advertised, matching every other single-memory tool"
        );
        assert!(
            props.contains_key("id"),
            "id stays advertised as a deprecated alias so existing schema-reading clients still see it"
        );
        assert!(
            props.contains_key("memory_ids"),
            "memory_ids fetches several at once (card #51)"
        );
        assert!(
            tool["inputSchema"].get("required").is_none(),
            "either memory_id or memory_ids may be given, so neither is required"
        );
    }

    #[test]
    fn test_remind_me_get_accepts_both_memory_id_and_the_deprecated_id_alias() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let added = call(&server, "remind_me_add", json!({ "content": "a fact" }));
        let id = serde_json::from_str::<Value>(&text_of(&added)).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();

        // Canonical: memory_id.
        let via_memory_id = call(&server, "remind_me_get", json!({ "memory_id": id }));
        assert!(via_memory_id.get("isError").is_none());
        assert_eq!(
            serde_json::from_str::<Value>(&text_of(&via_memory_id)).unwrap()["id"],
            id
        );

        // Deprecated alias: id, for backward compatibility (#283).
        let via_id = call(&server, "remind_me_get", json!({ "id": id }));
        assert!(via_id.get("isError").is_none());
        assert_eq!(
            serde_json::from_str::<Value>(&text_of(&via_id)).unwrap()["id"],
            id
        );

        // memory_id wins when both are somehow present.
        let both = call(
            &server,
            "remind_me_get",
            json!({ "memory_id": id, "id": "mem_nope" }),
        );
        assert!(both.get("isError").is_none());
        assert_eq!(
            serde_json::from_str::<Value>(&text_of(&both)).unwrap()["id"],
            id
        );
    }

    #[test]
    fn test_annotate_tool_round_trip_and_partial_failure() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let added = call(&server, "remind_me_add", json!({ "content": "a fact" }));
        let id = serde_json::from_str::<Value>(&text_of(&added)).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();

        let annotated = call(
            &server,
            "remind_me_annotate",
            json!({ "annotations": [
                { "memory_id": id, "predicate": "uses", "entities": [{ "name": "SQLite" }] },
                { "memory_id": "mem_nope", "predicate": "uses" }
            ]}),
        );
        assert!(annotated.get("isError").is_none());

        let body: Value = serde_json::from_str(&text_of(&annotated)).unwrap();
        assert_eq!(body["results"].as_array().unwrap().len(), 1);
        assert_eq!(body["errors"].as_array().unwrap().len(), 1);
        assert_eq!(body["results"][0]["entities_linked"], 1);

        let fetched = call(&server, "remind_me_get", json!({ "id": id }));
        assert_eq!(
            serde_json::from_str::<Value>(&text_of(&fetched)).unwrap()["predicate"],
            "uses"
        );
    }

    #[test]
    fn test_annotate_rejects_an_out_of_range_batch() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let empty = call(&server, "remind_me_annotate", json!({ "annotations": [] }));
        assert_eq!(empty["isError"], true);

        let oversized: Vec<Value> = (0..ANNOTATE_BATCH_MAX + 1)
            .map(|_| json!({ "memory_id": "mem_x" }))
            .collect();
        let too_many = call(
            &server,
            "remind_me_annotate",
            json!({ "annotations": oversized }),
        );
        assert_eq!(too_many["isError"], true);
    }

    #[test]
    fn test_vitality_report_tool() {
        let _handlers = handler_view();
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let req = json!({ "jsonrpc": "2.0", "id": 6, "method": "tools/list" });
        let resp = server.handle_request(&req.to_string()).unwrap();
        let tool = resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "remind_me_vitality_report")
            .expect("remind_me_vitality_report not in tools/list");
        assert_eq!(
            tool["inputSchema"]["properties"]["response_format"]["default"], "json",
            "the reference defaults this tool to JSON, unlike most others"
        );
        // The schema literal used to define `response_format` twice inside
        // the same object -- legal Rust (duplicate keys in a `json!` macro
        // just overwrite each other), but the second copy carried no
        // `description` and a reversed `enum` order. Asserting both here
        // pins the single surviving definition and would catch either kind
        // of regression: a dropped description, or the pre-fix duplicate
        // silently winning again.
        assert_eq!(
            tool["inputSchema"]["properties"]["response_format"]["enum"],
            json!(["markdown", "json"])
        );
        assert!(tool["inputSchema"]["properties"]["response_format"]["description"].is_string());

        call(&server, "remind_me_add", json!({ "content": "a memory" }));
        let report = call(&server, "remind_me_vitality_report", json!({}));
        assert!(
            report.get("isError").is_none(),
            "report failed: {:?}",
            report
        );

        let body: Value = serde_json::from_str(&text_of(&report)).unwrap();
        assert_eq!(body["total_memories"], 1);
        assert_eq!(body["vault_health_score"], "100%");
        assert!(body["vitality_buckets"].is_object());
    }

    #[test]
    fn test_consolidate_tool_is_registered_and_defaults_to_a_safe_dry_run() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let req = json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list" });
        let resp = server.handle_request(&req.to_string()).unwrap();
        let tool = resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "remind_me_consolidate")
            .expect("remind_me_consolidate not in tools/list");
        let schema = &tool["inputSchema"]["properties"];
        assert_eq!(schema["dry_run"]["default"], true);
        assert_eq!(schema["similarity_threshold"]["default"], 0.85);
        assert_eq!(schema["similarity_threshold"]["minimum"], 0.5);
        assert_eq!(schema["similarity_threshold"]["maximum"], 1.0);
        assert_eq!(schema["limit"]["default"], 500);
        assert_eq!(schema["limit"]["minimum"], 10);
        assert_eq!(schema["limit"]["maximum"], 5000);

        // No embedder is configured in this test harness, so nothing has a
        // chunk-0 vector -- the round trip still exercises real dispatch and
        // must report cleanly rather than erroring.
        call(&server, "remind_me_add", json!({ "content": "a memory" }));
        let result = call(&server, "remind_me_consolidate", json!({}));
        assert!(result.get("isError").is_none(), "call failed: {:?}", result);

        let body: Value = serde_json::from_str(&text_of(&result)).unwrap();
        assert_eq!(body["clusters_found"], 0);
        assert_eq!(body["message"], "No eligible memories found");
    }

    /// A server whose wiki lives in its own scratch directory.
    ///
    /// `McpServer::new` reads the configured wiki root, which is a real shared
    /// directory — a test using it would write into the machine user's actual
    /// wiki.
    fn wiki_server(name: &str) -> (McpServer, std::path::PathBuf) {
        let root =
            std::env::temp_dir().join(format!("rrm_mcp_wiki_{}_{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let db = Database::open_in_memory().unwrap();
        (
            McpServer::with_wiki(db, remind_me_core::wiki_fs::Wiki::new(&root)),
            root,
        )
    }

    #[test]
    fn test_wiki_tools_are_registered() {
        let _handlers = handler_view();
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        let req = json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/list" });
        let resp = server.handle_request(&req.to_string()).unwrap();
        let names: Vec<&str> = resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();

        for expected in ["remind_me_wiki_list", "remind_me_wiki_delete"] {
            assert!(names.contains(&expected), "{} not in tools/list", expected);
        }
    }

    #[test]
    fn test_wiki_tools_round_trip_over_jsonrpc() {
        let (server, root) = wiki_server("roundtrip");

        call(
            &server,
            "remind_me_wiki_write",
            json!({ "title": "VLAN Setup", "content": "body" }),
        );

        // Same as the crud round trip above: `remind_me_wiki_list` now
        // defaults to Markdown like the reference's `WikiListInput`.
        let listed = call(
            &server,
            "remind_me_wiki_list",
            json!({ "response_format": "json" }),
        );
        let page: Value = serde_json::from_str(&text_of(&listed)).unwrap();
        assert_eq!(page["count"], 1);
        assert_eq!(page["pages"][0]["slug"], "vlan-setup");

        // Address it by human title rather than slug.
        let deleted = call(
            &server,
            "remind_me_wiki_delete",
            json!({ "title": "VLAN Setup" }),
        );
        assert!(
            deleted.get("isError").is_none(),
            "delete failed: {:?}",
            deleted
        );

        let after = call(
            &server,
            "remind_me_wiki_list",
            json!({ "response_format": "json" }),
        );
        assert_eq!(
            serde_json::from_str::<Value>(&text_of(&after)).unwrap()["count"],
            0
        );

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn test_wiki_search_tool() {
        let _handlers = handler_view();
        let (server, root) = wiki_server("search");

        let req = json!({ "jsonrpc": "2.0", "id": 8, "method": "tools/list" });
        let resp = server.handle_request(&req.to_string()).unwrap();
        assert!(
            resp["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == "remind_me_wiki_search"),
            "remind_me_wiki_search not in tools/list"
        );

        call(
            &server,
            "remind_me_wiki_write",
            json!({ "title": "VLAN Setup", "content": "trunking notes" }),
        );

        let hits = call(
            &server,
            "remind_me_wiki_search",
            json!({ "query": "trunking" }),
        );
        assert!(hits.get("isError").is_none(), "search failed: {:?}", hits);
        let body: Value = serde_json::from_str(&text_of(&hits)).unwrap();
        assert_eq!(body["count"], 1);
        // The slug is derived from the title, and the summary from the first
        // body line — neither is caller-supplied any more, because a file-backed
        // page has to be self-describing.
        assert_eq!(body["results"][0]["slug"], "vlan-setup");
        assert_eq!(body["results"][0]["summary"], "trunking notes");

        let missing = call(&server, "remind_me_wiki_search", json!({}));
        assert_eq!(missing["isError"], true);

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn test_memory_search_survives_punctuation() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        call(
            &server,
            "remind_me_add",
            json!({ "content": "the plan is to ship" }),
        );

        // Unsanitised, this is an FTS5 syntax error rather than a search.
        let found = call(
            &server,
            "remind_me_search",
            json!({ "query": "what's the plan, exactly?" }),
        );
        assert!(
            found.get("isError").is_none(),
            "search errored: {:?}",
            found
        );
        assert!(text_of(&found).contains("the plan is to ship"));
    }

    #[test]
    fn candidates_tool_is_scan_off_until_a_cutoff_and_refuses_bad_calls() {
        let server = McpServer::new(Database::open_in_memory().unwrap());

        let due = call(&server, "remind_me_candidates", json!({"action": "due"}));
        assert_ne!(due["isError"], true, "{due}");
        let body: Value = serde_json::from_str(&text_of(&due)).unwrap();
        assert_eq!(
            body["enabled"], false,
            "scan is off without a cutoff: {body}"
        );
        assert_eq!(body["dialogs"], json!([]));

        let add = call(
            &server,
            "remind_me_candidates",
            json!({"action": "add", "capture_id": "cap_missing", "kind": "decision",
                   "content": "Use SQLite", "quote": "use SQLite", "rationale": "simpler"}),
        );
        assert_eq!(add["isError"], true);
        assert!(
            text_of(&add).contains("scanning is off"),
            "add is refused while the cutoff is unset: {}",
            text_of(&add)
        );

        for bad in [
            json!({"action": "keep"}),
            json!({"action": "add", "capture_id": "c"}),
            json!({"action": "scanned", "dialog_id": "d"}),
        ] {
            let out = call(&server, "remind_me_candidates", bad.clone());
            assert_eq!(out["isError"], true, "{bad}");
        }
    }

    #[test]
    fn test_wiki_delete_surfaces_errors() {
        let (server, root) = wiki_server("deleteerrors");

        let missing = call(&server, "remind_me_wiki_delete", json!({ "title": "nope" }));
        assert_eq!(missing["isError"], true);

        let blank = call(&server, "remind_me_wiki_delete", json!({ "title": "" }));
        assert_eq!(blank["isError"], true);

        // Writing a reserved page is refused too, not just deleting one.
        let written = call(
            &server,
            "remind_me_wiki_write",
            json!({ "title": "Index", "content": "body" }),
        );
        assert_eq!(written["isError"], true);
        assert!(text_of(&written).contains("reserved"));

        let reserved = call(
            &server,
            "remind_me_wiki_delete",
            json!({ "title": "index" }),
        );
        assert_eq!(reserved["isError"], true);
        assert!(text_of(&reserved).contains("reserved"));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn test_import_dbs_is_registered_and_refuses_a_path_outside_the_roots() {
        let _handlers = handler_view();
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let req = json!({ "jsonrpc": "2.0", "id": 12, "method": "tools/list" });
        let resp = server.handle_request(&req.to_string()).unwrap();
        let tool = resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "remind_me_import_dbs")
            .expect("remind_me_import_dbs not in tools/list");
        assert_eq!(tool["inputSchema"]["required"][0], "db_path");
        assert_eq!(tool["inputSchema"]["properties"]["limit"]["maximum"], 2000);

        let result = call(
            &server,
            "remind_me_import_dbs",
            json!({ "db_path": "/etc/hosts" }),
        );

        assert_eq!(result["isError"], true);
        // Refused for containment, not for existence — the message must not
        // reveal whether a path outside the roots is there.
        assert!(
            text_of(&result).contains("not in allowed import roots"),
            "got {}",
            text_of(&result)
        );
    }

    #[test]
    fn test_import_mempalace_is_registered_and_has_no_path_field() {
        let _handlers = handler_view();
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let req = json!({ "jsonrpc": "2.0", "id": 13, "method": "tools/list" });
        let resp = server.handle_request(&req.to_string()).unwrap();
        let tool = resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "remind_me_import_mempalace")
            .expect("remind_me_import_mempalace not in tools/list");
        // Unlike remind_me_import_dbs, the store location is operator
        // configuration (REMIND_ME_MEMPALACE_PATH), not a per-call argument —
        // there is nothing required at all.
        assert!(tool["inputSchema"]["required"]
            .as_array()
            .is_none_or(|r| r.is_empty()));
        assert_eq!(tool["inputSchema"]["properties"]["limit"]["maximum"], 2000);

        // No store configured in the test environment, so this must fail —
        // as "no store found", not silently succeed with zero results, which
        // would be indistinguishable from an empty palace.
        let result = call(&server, "remind_me_import_mempalace", json!({}));
        assert_eq!(result["isError"], true);
        assert!(
            text_of(&result).contains("No MemPalace store found"),
            "got {}",
            text_of(&result)
        );
    }

    #[test]
    fn test_webhook_status_is_registered_and_reports_disabled() {
        let _handlers = handler_view();
        // No `REMIND_ME_WEBHOOK_SECRET` in the test environment, so nothing
        // binds a port — which is the state this asserts.
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let req = json!({ "jsonrpc": "2.0", "id": 11, "method": "tools/list" });
        let resp = server.handle_request(&req.to_string()).unwrap();
        let names: Vec<&str> = resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(
            names.contains(&"remind_me_webhook_status"),
            "remind_me_webhook_status not in tools/list"
        );

        let report: Value = serde_json::from_str(&text_of(&call(
            &server,
            "remind_me_webhook_status",
            json!({}),
        )))
        .unwrap();
        assert_eq!(report["enabled"], false);
        assert_eq!(report["running"], false);
        // Disabled, not broken: no bind failure to report, and a hint saying
        // what would turn it on.
        assert!(report["start_error"].is_null());
        assert!(report["hint"].as_str().unwrap().contains("SECRET"));
    }

    #[test]
    fn test_check_update_is_registered_and_self_update_is_not() {
        let _handlers = handler_view();
        // Not invoked here: it discovers its repository from the process's
        // current working directory (docs/adr/0003-self-update-strategy.md).
        // The update itself is exercised in remind_me_core's updater.rs unit
        // tests, against disposable git repos.
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let req = json!({ "jsonrpc": "2.0", "id": 15, "method": "tools/list" });
        let resp = server.handle_request(&req.to_string()).unwrap();
        let tools = resp["result"]["tools"].as_array().unwrap();

        let check = tools
            .iter()
            .find(|t| t["name"] == "remind_me_check_update")
            .expect("remind_me_check_update not in tools/list");
        // See the note on remind_me_reindex: `response_format` is the only
        // property, and it is presentational (#206).
        let props = check["inputSchema"]["properties"].as_object().unwrap();
        assert_eq!(
            props.keys().collect::<Vec<_>>(),
            vec!["response_format"],
            "remind_me_check_update should take no operational arguments"
        );

        // Self-update is CLI-only (ADR-0030 step 2): not listed, and not a
        // handler either, so no profile can reach it.
        assert!(
            tools.iter().all(|t| t["name"] != "remind_me_self_update"),
            "remind_me_self_update must not be an MCP tool"
        );
    }

    #[test]
    fn test_api_key_refuses_to_mint_an_admin_key() {
        // An admin key is minted on the host only (card #1696). Refused
        // before the key file is read or written, so no scratch store.
        let server = McpServer::new(Database::open_in_memory().unwrap());
        let resp = server
            .handle_request(
                &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
                    "name": "remind_me_api_key",
                    "arguments": { "action": "issue", "name": "ops", "scope": "admin" },
                } })
                .to_string(),
            )
            .unwrap();
        assert_eq!(resp["result"]["isError"], true, "{resp}");
        assert!(resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("only on the host"));
    }

    #[test]
    fn test_revoke_clients_lists_by_default_and_revokes_one_client_by_id() {
        // No other test in this file touches REMIND_ME_REMOTE_OAUTH_STATE_FILE,
        // so (matching this file's existing convention, e.g. the reindex
        // test's EMBEDDING_BACKEND_ENV) this doesn't need a cross-test lock.
        let dir = std::env::temp_dir().join(format!(
            "rrm_mcp_revoke_clients_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let state_file = dir.join("oauth.json");
        crate::test_env::set_var(
            remind_me_core::remote::REMOTE_OAUTH_STATE_FILE_ENV,
            &state_file,
        );

        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let req = json!({ "jsonrpc": "2.0", "id": 16, "method": "tools/list" });
        let resp = server.handle_request(&req.to_string()).unwrap();
        let tools = resp["result"]["tools"].as_array().unwrap();
        let tool = tools
            .iter()
            .find(|t| t["name"] == "remind_me_revoke_clients")
            .expect("remind_me_revoke_clients not in tools/list");
        assert_eq!(
            tool["inputSchema"]["properties"]["client_id"]["default"],
            ""
        );

        // Empty client_id is the *list* path, not "revoke every client" --
        // this is the exact semantics #86 called out as easy to get backwards.
        let empty_state: Value = serde_json::from_str(&text_of(&call(
            &server,
            "remind_me_revoke_clients",
            json!({}),
        )))
        .unwrap();
        assert_eq!(empty_state["clients"], json!([]));
        assert!(empty_state["hint"].as_str().unwrap().contains("client_id"));

        // Register a client with tokens directly against the same state
        // file a live remote server would read, the same cross-process
        // story the reference's tool relies on.
        let store = remind_me_core::remote::OAuthStateStore::new(&state_file);
        store
            .put_client(
                "client-1",
                rusty_json::json!({ "client_name": "claude.ai", "redirect_uris": ["https://claude.ai/cb"] }),
            )
            .expect("write");
        store
            .put_token(
                remind_me_core::remote::TokenKind::Access,
                "access-tok",
                rusty_json::json!({ "client_id": "client-1" }),
            )
            .expect("write");
        store
            .put_token(
                remind_me_core::remote::TokenKind::Refresh,
                "refresh-tok",
                rusty_json::json!({ "client_id": "client-1" }),
            )
            .expect("write");

        let listed: Value = serde_json::from_str(&text_of(&call(
            &server,
            "remind_me_revoke_clients",
            json!({}),
        )))
        .unwrap();
        assert_eq!(listed["clients"][0]["client_id"], "client-1");
        assert_eq!(listed["clients"][0]["access_tokens"], 1);
        assert_eq!(listed["clients"][0]["refresh_tokens"], 1);

        // A non-empty client_id revokes that one client and its tokens.
        let revoked: Value = serde_json::from_str(&text_of(&call(
            &server,
            "remind_me_revoke_clients",
            json!({ "client_id": "client-1" }),
        )))
        .unwrap();
        assert_eq!(revoked["status"], "revoked");
        assert_eq!(revoked["access_tokens"], 1);
        assert_eq!(revoked["refresh_tokens"], 1);

        // The client is gone -- listing is empty again, not "still there".
        let after: Value = serde_json::from_str(&text_of(&call(
            &server,
            "remind_me_revoke_clients",
            json!({}),
        )))
        .unwrap();
        assert_eq!(after["clients"], json!([]));

        // Revoking an unknown client_id is an error, never silently a no-op
        // success and never "revoked everything that happened to exist".
        let unknown: Value = serde_json::from_str(&text_of(&call(
            &server,
            "remind_me_revoke_clients",
            json!({ "client_id": "no-such-client" }),
        )))
        .unwrap();
        assert_eq!(unknown["status"], "error");

        crate::test_env::remove_var(remind_me_core::remote::REMOTE_OAUTH_STATE_FILE_ENV);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_reindex_is_registered_and_reports_degraded_without_an_embedder() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // No REMIND_ME_EMBEDDING_BACKEND in the test environment, so this
        // must report degraded rather than silently doing nothing.
        crate::test_env::remove_var(remind_me_core::embedder::EMBEDDING_BACKEND_ENV);
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let req = json!({ "jsonrpc": "2.0", "id": 14, "method": "tools/list" });
        let resp = server.handle_request(&req.to_string()).unwrap();
        let tool = resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "remind_me_reindex")
            .expect("remind_me_reindex not in tools/list");
        // Exactly one property, and it is presentational. The original
        // assertion was `is_empty()`, meaning "this tool takes no arguments";
        // that intent survives #206, which added `response_format` and nothing
        // else. Naming the key keeps the guard as strict as it was rather than
        // loosening it to "some properties".
        let props = tool["inputSchema"]["properties"].as_object().unwrap();
        assert_eq!(
            props.keys().collect::<Vec<_>>(),
            vec!["response_format"],
            "remind_me_reindex should take no operational arguments"
        );

        let report: Value =
            serde_json::from_str(&text_of(&call(&server, "remind_me_reindex", json!({})))).unwrap();

        assert_eq!(report["degraded"], true);
        assert_eq!(report["embedded"], 0);
    }

    /// The dispatch arm holds a watchdog guard for the life of the call, so a
    /// tool asking for status sees itself in flight. That self-count is the
    /// cheapest available proof that `tools/call` is actually armed — a guard
    /// that was never taken would report zero.
    #[test]
    fn test_a_tool_call_is_watched_while_it_runs() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let report: Value = serde_json::from_str(&text_of(&call(
            &server,
            "remind_me_server_status",
            json!({}),
        )))
        .unwrap();

        assert_eq!(report["watchdog"]["enabled"], true);
        // `>= 1` rather than `== 1`: the suite runs tests in parallel against
        // the one process-wide watchdog, so a sibling test's call may legitimately
        // overlap this one.
        assert!(
            report["watchdog"]["calls_in_flight"].as_u64().unwrap_or(0) >= 1,
            "the in-flight status call should count itself, got: {}",
            report["watchdog"]
        );
    }

    /// The bug this split exists to remove: a lookup with a name that does
    /// not resolve used to *create* that entity. `remind_me` returns
    /// `found=false` and writes nothing, so a mistyped name silently forked
    /// the two vaults.
    #[test]
    fn test_entity_lookup_does_not_create_the_entity_it_failed_to_find() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let lookup = |name: &str| -> Value {
            serde_json::from_str(&text_of(&call(
                &server,
                "remind_me_entity",
                json!({ "name": name }),
            )))
            .unwrap()
        };

        // A typo for an entity that does not exist.
        let first = lookup("Tsamania");
        assert_eq!(first["found"], false);
        assert_eq!(first["query"], "Tsamania");

        // Asserted through the tool rather than by counting rows: if the
        // lookup had created the entity, this second call would find it. That
        // is exactly the symptom a user would hit, and it does not depend on
        // reaching past the server for a connection.
        assert_eq!(
            lookup("Tsamania")["found"],
            false,
            "a lookup must never write -- the second call found what the first created"
        );
    }

    /// A miss is a valid answer, not a tool error -- the reference returns an
    /// ordinary payload for it, and `isError` would make a client retry.
    #[test]
    fn test_an_unknown_entity_is_not_reported_as_a_tool_error() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let result = call(&server, "remind_me_entity", json!({ "name": "nobody" }));
        assert!(
            result.get("isError").is_none(),
            "a miss must not be an error, got: {}",
            result
        );
    }

    #[test]
    fn test_entity_lookup_returns_the_profile_for_a_known_entity() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        call(
            &server,
            "remind_me_add",
            json!({ "content": "Tasmania is an island", "entities": [{ "name": "Tasmania" }] }),
        );

        let report: Value = serde_json::from_str(&text_of(&call(
            &server,
            "remind_me_entity",
            json!({
                "name": "tasmania"  // resolution is case-insensitive
            }),
        )))
        .unwrap();

        assert_eq!(report["found"], true);
        assert_eq!(report["entity"]["name"], "Tasmania");
        // Spread alongside the profile, not nested under it -- a caller
        // written against the reference reads `entity`/`memories` at the top
        // level.
        assert!(report.get("memories").is_some(), "got: {}", report);
        assert!(report.get("total_linked_memories").is_some());
    }

    /// The write survives the split, just under its own name.
    #[test]
    fn test_entity_upsert_still_creates() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        call(
            &server,
            "remind_me_entity_upsert",
            json!({ "name": "Hobart", "kind": "place" }),
        );

        let report: Value = serde_json::from_str(&text_of(&call(
            &server,
            "remind_me_entity",
            json!({
                "name": "Hobart"
            }),
        )))
        .unwrap();
        assert_eq!(report["found"], true, "the upsert should have created it");
        assert_eq!(
            report["entity"]["kind"], "place",
            "and carried the kind through"
        );
    }

    /// `merge_into` previews, `confirm` merges, `revert_merge` undoes, and
    /// arguments that name no single action are refused (card #567).
    #[test]
    fn test_entity_upsert_merges_only_on_confirm_and_reverts() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        call(
            &server,
            "remind_me_entity_upsert",
            json!({ "name": "rusty_mux" }),
        );
        call(
            &server,
            "remind_me_entity_upsert",
            json!({ "name": "rusty-mux" }),
        );
        let reply = |args: Value| -> Value {
            serde_json::from_str(&text_of(&call(&server, "remind_me_entity_upsert", args))).unwrap()
        };

        let preview = reply(json!({ "name": "rusty-mux", "merge_into": "rusty_mux" }));
        assert_eq!(preview["merge"], "preview", "{preview}");
        let merged =
            reply(json!({ "name": "rusty-mux", "merge_into": "rusty_mux", "confirm": true }));
        assert_eq!(merged["merge"], "merged", "{merged}");
        let record = merged["record_id"].as_str().unwrap().to_string();
        let again =
            reply(json!({ "name": "rusty-mux", "merge_into": "rusty_mux", "confirm": true }));
        assert_eq!(again["merge"], "already_merged", "{again}");

        let reverted = reply(json!({ "name": "rusty-mux", "revert_merge": record }));
        assert_eq!(reverted["revert"], "reverted", "{reverted}");

        for bad in [
            json!({ "name": "rusty-mux", "confirm": true }),
            json!({ "name": "rusty-mux", "merge_into": "rusty_mux", "revert_merge": "x" }),
            json!({ "name": "rusty-mux", "merge_into": "rusty_mux", "kind": "crate" }),
            json!({ "name": "rusty-mux", "merge_into": "rusty_mux", "confirm": "yes" }),
        ] {
            let result = call(&server, "remind_me_entity_upsert", bad.clone());
            assert_eq!(result["isError"], true, "{bad} should be refused: {result}");
        }
    }

    /// An upsert names the entities it likely duplicates, a lookup lists them
    /// too, and neither carries the field when there are none (card #65).
    #[test]
    fn test_entity_upsert_and_lookup_report_possible_duplicates() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        let upsert = |name: &str| -> Value {
            serde_json::from_str(&text_of(&call(
                &server,
                "remind_me_entity_upsert",
                json!({ "name": name }),
            )))
            .unwrap()
        };

        let first = upsert("rusty_mux");
        assert!(first.get("possible_duplicates").is_none(), "{first}");
        let second = upsert("Rusty-Mux");
        assert_eq!(
            second["name"], "Rusty-Mux",
            "the entity is still the answer"
        );
        let dupes = second["possible_duplicates"].as_array().unwrap();
        assert_eq!(dupes.len(), 1, "{second}");
        assert_eq!(dupes[0]["name"], "rusty_mux");
        assert_eq!(dupes[0]["reason"], "same_key");

        let lookup: Value = serde_json::from_str(&text_of(&call(
            &server,
            "remind_me_entity",
            json!({ "name": "rusty_mux" }),
        )))
        .unwrap();
        assert_eq!(lookup["possible_duplicates"][0]["name"], "Rusty-Mux");

        // Marking the pair reviewed hides it from both.
        call(
            &server,
            "remind_me_entity_upsert",
            json!({ "name": "rusty_mux", "aliases": ["Rusty-Mux"] }),
        );
        let lookup: Value = serde_json::from_str(&text_of(&call(
            &server,
            "remind_me_entity",
            json!({ "name": "Rusty-Mux" }),
        )))
        .unwrap();
        assert!(lookup.get("possible_duplicates").is_none(), "{lookup}");
    }

    /// Both halves must be declared, or a client cannot discover the write it
    /// used to get from `remind_me_entity`.
    #[test]
    fn test_both_entity_tools_are_declared_and_the_read_one_takes_a_limit() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        let listed = server
            .handle_request(
                &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string(),
            )
            .unwrap();
        let tools = listed["result"]["tools"].as_array().unwrap().clone();

        let read = tools
            .iter()
            .find(|t| t["name"] == "remind_me_entity")
            .expect("remind_me_entity must still be declared");
        let props = read["inputSchema"]["properties"].as_object().unwrap();
        assert!(props.contains_key("limit"), "the reference's field");
        assert!(
            !props.contains_key("kind"),
            "kind belongs to the write tool; `remind_me` rejects it here (extra=forbid)"
        );

        assert!(
            tools.iter().any(|t| t["name"] == "remind_me_entity_upsert"),
            "the write must stay reachable under its own name"
        );
    }

    /// Both tools defaulted to JSON; the reference defaults both to markdown
    /// (`models.py:510`, `models.py:754`). A caller who omits the field must
    /// get the same thing from either implementation.
    #[test]
    fn test_stats_defaults_to_markdown_and_honours_json() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        call(&server, "remind_me_add", json!({ "content": "a note" }));

        let markdown = text_of(&call(&server, "remind_me_stats", json!({})));
        assert!(
            markdown.starts_with("## Memory Store Statistics"),
            "the reference's heading, got: {}",
            markdown
        );
        assert!(markdown.contains("### Categories"), "got: {}", markdown);
        assert!(
            markdown.contains("### Recent Memories"),
            "got: {}",
            markdown
        );

        let raw = text_of(&call(
            &server,
            "remind_me_stats",
            json!({ "response_format": "json" }),
        ));
        let parsed: Value = serde_json::from_str(&raw).expect("json branch must parse");
        assert_eq!(parsed["total_memories"], 1);
    }

    #[test]
    fn test_history_defaults_to_markdown_and_honours_json() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        let added: Value = serde_json::from_str(&text_of(&call(
            &server,
            "remind_me_add",
            json!({
                "content": "the original wording"
            }),
        )))
        .unwrap();
        let id = added["id"].as_str().unwrap().to_string();
        // An update is what writes a revision.
        call(
            &server,
            "remind_me_update",
            json!({ "memory_id": id, "content": "the revised wording" }),
        );

        let markdown = text_of(&call(
            &server,
            "remind_me_history",
            json!({ "memory_id": id }),
        ));
        assert!(
            markdown.contains("revision(s) for memory"),
            "the reference's header, got: {}",
            markdown
        );
        assert!(
            markdown.contains("- **Revision `"),
            "the reference's bullet, got: {}",
            markdown
        );
        // The snapshot holds the *pre-edit* content -- what the edit replaced.
        assert!(
            markdown.contains("the original wording"),
            "got: {}",
            markdown
        );

        let raw = text_of(&call(
            &server,
            "remind_me_history",
            json!({ "memory_id": id, "response_format": "json" }),
        ));
        let parsed: Value = serde_json::from_str(&raw).expect("json branch must parse");
        // An envelope, matching the reference -- not the bare array this
        // used to return.
        assert_eq!(parsed["memory_id"], id);
        assert_eq!(parsed["count"], 1);
        assert!(parsed["revisions"].is_array(), "got: {}", parsed);
    }

    /// The empty case has its own sentence in the reference rather than an
    /// empty list, and a model reads that sentence.
    /// Pins the default so the next drift is caught rather than re-derived.
    /// The bounds already matched the reference; only this number had drifted
    /// (#183), and nothing was asserting it.
    #[test]
    fn test_history_limit_defaults_to_the_references_ten() {
        let _handlers = handler_view();
        let parsed: HistoryInput =
            serde_json::from_value(json!({ "memory_id": "m1" })).expect("parse");
        assert_eq!(parsed.limit, 10);

        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        let listed = server
            .handle_request(
                &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string(),
            )
            .unwrap();
        let declared = listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "remind_me_history")
            .expect("remind_me_history")["inputSchema"]["properties"]["limit"]["default"]
            .clone();
        assert_eq!(
            declared, 10,
            "the declared schema must agree with the struct default"
        );
    }

    #[test]
    fn test_history_with_no_revisions_says_so_in_markdown() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        let added: Value = serde_json::from_str(&text_of(&call(
            &server,
            "remind_me_add",
            json!({
                "content": "never edited"
            }),
        )))
        .unwrap();
        let id = added["id"].as_str().unwrap();

        let markdown = text_of(&call(
            &server,
            "remind_me_history",
            json!({ "memory_id": id }),
        ));
        assert!(
            markdown.contains("_No revision history for memory"),
            "got: {}",
            markdown
        );
    }

    #[test]
    fn test_both_tools_declare_response_format_defaulting_to_markdown() {
        let _handlers = handler_view();
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        let listed = server
            .handle_request(
                &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string(),
            )
            .unwrap();
        let tools = listed["result"]["tools"].as_array().unwrap().clone();

        for name in ["remind_me_stats", "remind_me_history"] {
            let tool = tools
                .iter()
                .find(|t| t["name"] == name)
                .unwrap_or_else(|| panic!("{} must be declared", name));
            let field = &tool["inputSchema"]["properties"]["response_format"];
            assert_eq!(field["default"], "markdown", "{} default", name);
            assert_eq!(field["type"], "string", "{} type", name);
        }
    }

    #[test]
    fn test_server_status_carries_the_webhook() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::test_env::remove_var(remind_me_core::embedder::EMBEDDING_BACKEND_ENV);
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let report: Value = serde_json::from_str(&text_of(&call(
            &server,
            "remind_me_server_status",
            json!({}),
        )))
        .unwrap();

        // Merged in by the MCP layer rather than gathered from the connection,
        // because that is where the endpoint's state lives.
        assert_eq!(report["webhook"]["enabled"], false);
        assert_eq!(report["schema_current"], true);
        // No REMIND_ME_REMOTE_MCP in the test environment, so the remote
        // connector (FT-05, #85) reports disabled the same way the others do.
        assert_eq!(report["remote"]["enabled"], false);
        assert_eq!(report["remote"]["host"], "127.0.0.1");
        // #90: no backend configured, so embeddings is not-implemented --
        // and an in-memory DB has no on-disk location for a dashboard PID
        // file, so dashboard reports not-implemented too (not "not running",
        // which would claim a check happened when none could).
        assert_eq!(report["embeddings"]["state"], "not_implemented");
        assert_eq!(report["dashboard"]["state"], "not_implemented");
    }

    #[test]
    fn test_server_status_reports_embeddings_active_when_the_backend_is_configured_and_reachable() {
        // The only test that installs a live Ollama configuration. It runs
        // in a child process: `remind_me_add`, `remind_me_search` and every
        // status call reach `available_embedder`, so any test in this
        // binary could otherwise probe the fake daemon (or cache a failed
        // verdict) while these variables are set, whether or not it takes
        // `ENV_LOCK`. The parent never installs the variables; the child's
        // whole run, fake daemon join included, is bounded by the deadline.
        run_in_child(
            "test_server_status_reports_embeddings_active_when_the_backend_is_configured_and_reachable",
            std::time::Duration::from_secs(60),
            || {
                use std::net::TcpListener;
                let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

                // A fake Ollama daemon answering the one "ping" probe
                // `available_embedder` makes.
                let listener = TcpListener::bind("127.0.0.1:0").unwrap();
                let port = listener.local_addr().unwrap().port();
                let handle = fake_ollama_once(listener, std::time::Duration::from_secs(20));

                crate::test_env::set_var(remind_me_core::embedder::EMBEDDING_BACKEND_ENV, "ollama");
                crate::test_env::set_var(
                    remind_me_core::embedder::OLLAMA_URL_ENV,
                    format!("http://127.0.0.1:{port}"),
                );
                crate::test_env::set_var(remind_me_core::embedder::EMBEDDING_DIM_ENV, "2");

                let db = Database::open_in_memory().unwrap();
                let server = McpServer::new(db);
                let report: Value = serde_json::from_str(&text_of(&call(
                    &server,
                    "remind_me_server_status",
                    json!({}),
                )))
                .unwrap();

                crate::test_env::remove_var(remind_me_core::embedder::EMBEDDING_BACKEND_ENV);
                crate::test_env::remove_var(remind_me_core::embedder::OLLAMA_URL_ENV);
                crate::test_env::remove_var(remind_me_core::embedder::EMBEDDING_DIM_ENV);
                let served = handle.join().expect("fake daemon thread panicked");

                assert_eq!(
                    report["embeddings"]["state"], "active",
                    "expected active, got {:?}; fake daemon: {served:?}",
                    report["embeddings"]
                );
                assert_eq!(served, Ok(()), "the fake daemon must have served the probe");
            },
        );
    }

    #[test]
    fn test_server_status_reports_dashboard_running_from_a_live_pid_file() {
        // Calls `remind_me_server_status`, which runs the live embedding
        // probe -- see `ENV_LOCK`.
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let dir = std::env::temp_dir().join(format!(
            "rrm_mcp_dashboard_status_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("memories.db");
        let db = Database::open(&db_path).unwrap();

        // A fake dashboard answering GET /health, exactly what
        // `pid::dashboard_status`'s live check probes.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let body = r#"{"status":"ok"}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream
                .write_all(response.as_bytes())
                .expect("write response");
        });

        let pid_path = remind_me_core::pid::pid_file_path(&db.store()).unwrap();
        let record = remind_me_core::pid::write_pid_file(&pid_path, "127.0.0.1", port).unwrap();

        let server = McpServer::new(db);
        let report: Value = serde_json::from_str(&text_of(&call(
            &server,
            "remind_me_server_status",
            json!({}),
        )))
        .unwrap();

        handle.join().unwrap();
        remind_me_core::pid::remove_pid_file(&pid_path);
        std::fs::remove_dir_all(&dir).ok();

        assert_eq!(report["dashboard"]["running"], true);
        assert_eq!(report["dashboard"]["url"], record.url);
        assert_eq!(report["dashboard"]["pid"], record.pid);
    }

    /// The bug this guards: `remind_me_server_status`'s Markdown renderer
    /// looked for a `state` tag on every subsystem, but `dashboard`, `sync`,
    /// `webhook` and `remote` are overwritten at dispatch with their own
    /// untagged structs (see the JSON-mode test above) — so Markdown printed
    /// `?` for all four regardless of their real state, even though the JSON
    /// response for the same call carried the truth.
    #[test]
    fn test_server_status_markdown_reports_dashboard_state_instead_of_a_bare_question_mark() {
        // Calls `remind_me_server_status`, which runs the live embedding
        // probe -- see `ENV_LOCK`.
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let text = text_of(&call(
            &server,
            "remind_me_server_status",
            json!({"response_format": "markdown"}),
        ));

        assert!(
            text.contains("- dashboard: not running"),
            "expected a concrete dashboard line, got: {text}"
        );
        // ADR-0032: no sync, so no sync line at all.
        assert!(!text.contains("sync:"), "unexpected sync line: {text}");
        assert!(
            text.contains("- webhook: disabled"),
            "expected a concrete webhook line, got: {text}"
        );
        assert!(
            text.contains("- remote: disabled"),
            "expected a concrete remote line, got: {text}"
        );
        assert!(
            !text.contains(": ?"),
            "no subsystem line should be a bare '?': {text}"
        );
    }

    #[test]
    fn test_stopping_the_webhook_is_safe_when_none_is_running() {
        let db = Database::open_in_memory().unwrap();
        let mut server = McpServer::new(db);

        server.stop_webhook();
        server.stop_webhook();

        assert!(!server.webhook_status().running);
    }

    #[test]
    fn test_mcp_resources_and_prompts() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        let res_req = json!({ "jsonrpc": "2.0", "id": 2, "method": "resources/list" });
        let res_resp = server.handle_request(&res_req.to_string()).unwrap();
        assert_eq!(res_resp["result"]["resources"][0]["uri"], "memory://stats");

        let prompt_req = json!({ "jsonrpc": "2.0", "id": 3, "method": "prompts/list" });
        let prompt_resp = server.handle_request(&prompt_req.to_string()).unwrap();
        assert_eq!(
            prompt_resp["result"]["prompts"][0]["name"],
            "recall_context"
        );
    }

    /// `REMIND_ME_CODE_ROOTS` is process-global; distinct from `ENV_LOCK`
    /// above, which serializes a different variable
    /// (`REMIND_ME_EMBEDDING_BACKEND`) and would just add unrelated
    /// contention if reused here.
    static CODE_ROOTS_ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn stale_candidates_returns_an_empty_list_when_unconfigured() {
        let _lock = CODE_ROOTS_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::test_env::remove_var(remind_me_core::code_refs::CODE_ROOTS_ENV);

        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        call(
            &server,
            "remind_me_add",
            json!({ "content": "see /tmp/whatever.rs" }),
        );

        let res = call(&server, "remind_me_stale_candidates", json!({}));
        assert!(res.get("isError").is_none());
        assert!(text_of(&res).contains("\"count\": 0"));
    }

    #[test]
    fn stale_candidates_reports_a_deleted_anchor_end_to_end() {
        let _lock = CODE_ROOTS_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!("rrm_mcp_coderefs_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("auth.rs");
        std::fs::write(&file, "fn login() {}\n").unwrap();
        crate::test_env::set_var(
            remind_me_core::code_refs::CODE_ROOTS_ENV,
            root.display().to_string(),
        );

        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        call(
            &server,
            "remind_me_add",
            json!({ "content": format!("don't touch {}", file.display()) }),
        );
        std::fs::remove_file(&file).unwrap();

        let res = call(&server, "remind_me_stale_candidates", json!({}));
        crate::test_env::remove_var(remind_me_core::code_refs::CODE_ROOTS_ENV);
        let _ = std::fs::remove_dir_all(&root);

        assert!(res.get("isError").is_none());
        let text = text_of(&res);
        assert!(text.contains("\"count\": 1"), "{text}");
        assert!(text.contains("\"deleted\""), "{text}");
    }

    #[test]
    fn stale_candidates_response_reports_the_uncapped_total() {
        let _lock = CODE_ROOTS_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let root =
            std::env::temp_dir().join(format!("rrm_mcp_coderefs_total_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("auth.rs");
        std::fs::write(&file, "fn login() {}\n").unwrap();
        crate::test_env::set_var(
            remind_me_core::code_refs::CODE_ROOTS_ENV,
            root.display().to_string(),
        );

        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        for i in 0..5 {
            call(
                &server,
                "remind_me_add",
                json!({ "content": format!("memo {i}: don't touch {}", file.display()) }),
            );
        }
        std::fs::remove_file(&file).unwrap();

        let res = call(&server, "remind_me_stale_candidates", json!({ "limit": 2 }));
        crate::test_env::remove_var(remind_me_core::code_refs::CODE_ROOTS_ENV);
        let _ = std::fs::remove_dir_all(&root);

        assert!(res.get("isError").is_none());
        let body: Value = serde_json::from_str(&text_of(&res)).unwrap();
        assert_eq!(body["count"], 2, "the page stays capped at limit");
        assert_eq!(
            body["total_candidates"], 5,
            "total_candidates must be the real backlog, not just the page"
        );
    }

    #[test]
    fn stale_candidates_schema_bounds_match_the_rust_side_clamp_constants() {
        let _handlers = handler_view();
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        let listed = server
            .handle_request(
                &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string(),
            )
            .unwrap();
        let tools = listed["result"]["tools"].as_array().unwrap().clone();
        let tool = tools
            .iter()
            .find(|t| t["name"] == "remind_me_stale_candidates")
            .expect("remind_me_stale_candidates must still be declared");

        let limit_schema = &tool["inputSchema"]["properties"]["limit"];
        assert_eq!(
            limit_schema["minimum"].as_u64().unwrap() as usize,
            remind_me_core::STALE_CANDIDATES_LIMIT_MIN
        );
        assert_eq!(
            limit_schema["maximum"].as_u64().unwrap() as usize,
            remind_me_core::STALE_CANDIDATES_LIMIT_MAX
        );
    }

    #[test]
    fn promotion_candidates_schema_bounds_match_the_rust_side_clamp_constants() {
        let _handlers = handler_view();
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);
        let listed = server
            .handle_request(
                &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string(),
            )
            .unwrap();
        let tools = listed["result"]["tools"].as_array().unwrap().clone();
        let tool = tools
            .iter()
            .find(|t| t["name"] == "remind_me_promotion_candidates")
            .expect("remind_me_promotion_candidates must still be declared");

        let limit_schema = &tool["inputSchema"]["properties"]["limit"];
        assert_eq!(
            limit_schema["minimum"].as_u64().unwrap() as usize,
            remind_me_core::PROMOTION_LIMIT_MIN
        );
        assert_eq!(
            limit_schema["maximum"].as_u64().unwrap() as usize,
            remind_me_core::PROMOTION_LIMIT_MAX
        );
    }

    #[test]
    fn promotion_candidates_response_reports_an_uncapped_total_candidates_field() {
        let db = Database::open_in_memory().unwrap();
        let server = McpServer::new(db);

        // A capture that has never been decomposed is a capture_to_fact
        // candidate (see promotion::capture_candidates); one is enough to
        // prove the field is present and a real count, without needing to
        // exercise the fact_to_scenario/scenario_to_persona thresholds too.
        call(
            &server,
            "remind_me_auto_capture",
            json!({ "conversation": "raw transcript", "summary": "a summary" }),
        );

        let res = call(
            &server,
            "remind_me_promotion_candidates",
            json!({ "rung": "capture_to_fact" }),
        );
        assert!(res.get("isError").is_none());
        let body: Value = serde_json::from_str(&text_of(&res)).unwrap();
        assert!(
            body.get("total_candidates").is_some(),
            "total_candidates must be present in the response: {body}"
        );
    }

    /// `remind_me_add` of a decision mentioning `Postgres` that claims the
    /// session store uses `object`, with `extra` arguments merged in.
    fn add_decision(server: &McpServer, content: &str, object: &str, extra: Value) -> Value {
        let mut args = json!({
            "content": content,
            "memory_type": "decision",
            "metadata": { "rationale": "r" },
            "subject": "session store",
            "predicate": "uses",
            "object": object,
            "entities": [{ "name": "Postgres" }],
            "extract": false,
        });
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().cloned().unwrap_or_default());
        call(server, "remind_me_add", args)
    }

    #[test]
    fn add_of_a_decision_returns_its_conflicts_in_json_and_markdown() {
        let server = McpServer::new(Database::open_in_memory().unwrap());
        let old: Value = serde_json::from_str(&text_of(&add_decision(
            &server,
            "Use Postgres for the session store",
            "Postgres",
            json!({}),
        )))
        .unwrap();
        assert!(old.get("contradiction_candidates").is_none(), "{old}");

        let json_reply: Value = serde_json::from_str(&text_of(&add_decision(
            &server,
            "Use Redis for the session store",
            "Redis",
            json!({}),
        )))
        .unwrap();
        let found = &json_reply["contradiction_candidates"];
        assert_eq!(found.as_array().map(Vec::len), Some(1), "{json_reply}");
        assert_eq!(found[0]["memory"]["id"], old["id"]);
        assert_eq!(found[0]["reason"], "same_claim");

        let markdown = text_of(&add_decision(
            &server,
            "Use Memcached for the session store",
            "Memcached",
            json!({ "response_format": "markdown" }),
        ));
        assert!(markdown.contains("May contradict"), "{markdown}");
        assert!(markdown.contains(old["id"].as_str().unwrap()), "{markdown}");
    }

    #[test]
    fn sensitive_decisions_never_surface_as_conflicts() {
        let server = McpServer::new(Database::open_in_memory().unwrap());
        // One sensitive decision on the same claim, one sharing the entity
        // and the topic: both would be conflicts if they were not sensitive.
        add_decision(
            &server,
            "Use Postgres for the session store SECRETMARK",
            "Postgres",
            json!({ "sensitive": true }),
        );
        call(
            &server,
            "remind_me_add",
            json!({
                "content": "Use Valkey for the session store SECRETMARK",
                "memory_type": "decision",
                "metadata": { "rationale": "r" },
                "entities": [{ "name": "Postgres" }],
                "extract": false,
                "sensitive": true,
            }),
        );

        let json_text = text_of(&add_decision(
            &server,
            "Use Redis for the session store",
            "Redis",
            json!({}),
        ));
        let markdown = text_of(&add_decision(
            &server,
            "Use Memcached for the session store",
            "Memcached",
            json!({ "response_format": "markdown" }),
        ));

        let reply: Value = serde_json::from_str(&json_text).unwrap();
        // Only the sensitive decisions preceded it, so it has no conflicts;
        // the markdown add then conflicts with this one alone.
        assert!(reply.get("contradiction_candidates").is_none(), "{reply}");
        assert!(!json_text.contains("SECRETMARK"), "{json_text}");
        assert!(!markdown.contains("SECRETMARK"), "{markdown}");
    }
}

#[cfg(test)]
mod handshake_identity {
    use super::{client_identity, forwarded_caller, CALLER_META_KEY};
    use serde_json::{json, Value};

    fn parse(params: serde_json::Value) -> Option<String> {
        client_identity(&json!({ "method": "initialize", "params": params }))
    }

    #[test]
    fn name_and_version_are_joined() {
        // Both, because "which agent" and "which build of it" are different
        // questions and the interesting difference is often between releases.
        assert_eq!(
            parse(json!({ "clientInfo": { "name": "claude-code", "version": "2.1.0" } })),
            Some("claude-code/2.1.0".to_string())
        );
    }

    #[test]
    fn a_missing_version_still_yields_the_name() {
        assert_eq!(
            parse(json!({ "clientInfo": { "name": "claude-code" } })),
            Some("claude-code".to_string())
        );
        assert_eq!(
            parse(json!({ "clientInfo": { "name": "claude-code", "version": "  " } })),
            Some("claude-code".to_string())
        );
    }

    #[test]
    fn nothing_usable_yields_none_rather_than_an_empty_client() {
        // `None` matters: it makes `configured_client` fall through to the
        // configured value. An empty string would be recorded as the client
        // and would outrank a correctly-set REMIND_ME_CLIENT.
        assert_eq!(parse(json!({})), None);
        assert_eq!(parse(json!({ "clientInfo": {} })), None);
        assert_eq!(parse(json!({ "clientInfo": { "name": "" } })), None);
        assert_eq!(parse(json!({ "clientInfo": { "name": "   " } })), None);
        assert_eq!(parse(json!({ "clientInfo": { "name": 42 } })), None);
        // A handshake with no params at all must not panic.
        assert_eq!(client_identity(&json!({ "method": "initialize" })), None);
    }

    #[test]
    fn a_forwarded_caller_is_named_null_or_absent() {
        let line = |meta: Value| {
            json!({ "method": "tools/call", "params": { "name": "x", "_meta": meta } }).to_string()
        };
        assert_eq!(
            forwarded_caller(&line(json!({ CALLER_META_KEY: "claude-ai/1.0" }))),
            Some(Some("claude-ai/1.0".to_string()))
        );
        // Null is a caller that named nobody: still a decision, so the
        // connection's handshake must not stand in for it.
        assert_eq!(
            forwarded_caller(&line(json!({ CALLER_META_KEY: null }))),
            Some(None)
        );
        assert_eq!(forwarded_caller(&line(json!({}))), None);
        assert_eq!(forwarded_caller(r#"{"method":"tools/list"}"#), None);
    }
}

/// Wave 1A: typed kinds, outcomes and the advertised surface, over JSON-RPC.
#[cfg(test)]
mod structure_tests {
    use super::*;

    fn server() -> McpServer {
        McpServer::new(Database::open_in_memory().unwrap())
    }

    fn call(server: &McpServer, name: &str, args: Value) -> Value {
        let req = json!({
            "jsonrpc": "2.0", "id": 9, "method": "tools/call",
            "params": { "name": name, "arguments": args }
        });
        server.handle_request(&req.to_string()).unwrap()["result"].clone()
    }

    fn text(result: &Value) -> String {
        result["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .to_string()
    }

    fn is_error(result: &Value) -> bool {
        result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    fn stored_id(result: &Value) -> String {
        let memory: Value = serde_json::from_str(&text(result)).unwrap();
        memory["id"].as_str().unwrap().to_string()
    }

    fn tool(server: &McpServer, name: &str) -> Value {
        let req = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
        let listed = server.handle_request(&req.to_string()).unwrap();
        listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("{name} not in tools/list"))
            .clone()
    }

    #[test]
    fn initialize_carries_short_instructions() {
        let req = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} });
        let resp = server().handle_request(&req.to_string()).unwrap();
        let text = resp["result"]["instructions"].as_str().unwrap();
        assert!(text.len() < 600, "{} chars", text.len());
        for tool in [
            "remind_me_auto_capture",
            "remind_me_add",
            "remind_me_search",
        ] {
            assert!(text.contains(tool), "instructions should name {tool}");
        }
        assert!(text.contains("memory_type") && text.contains("confidence"));
    }

    #[test]
    fn add_advertises_every_field_the_input_accepts() {
        let s = server();
        let schema = tool(&s, "remind_me_add");
        let props = schema["inputSchema"]["properties"].as_object().unwrap();
        for field in [
            "metadata",
            "subject",
            "predicate",
            "object",
            "entities",
            "memory_type",
            "confidence",
            "valid_from",
            "valid_until",
            "outcome",
        ] {
            assert!(props.contains_key(field), "add should advertise {field}");
        }
        assert!(props["entities"]["items"]["properties"]["name"].is_object());
        let update = tool(&s, "remind_me_update");
        for field in [
            "memory_type",
            "confidence",
            "valid_from",
            "valid_until",
            "outcome",
        ] {
            assert!(
                update["inputSchema"]["properties"][field].is_object(),
                "{field}"
            );
        }
        let search = tool(&s, "remind_me_search");
        assert_eq!(
            search["inputSchema"]["properties"]["include_expired"]["default"],
            true
        );
        assert!(search["inputSchema"]["properties"]["min_confidence"].is_object());
    }

    #[test]
    fn search_narrows_by_tags_and_advertises_its_filters() {
        let s = server();
        let props = &tool(&s, "remind_me_search")["inputSchema"]["properties"];
        for field in ["tags", "tag_mode", "entity", "topic", "repo"] {
            assert!(props[field].is_object(), "search should advertise {field}");
        }
        call(
            &s,
            "remind_me_add",
            json!({ "content": "mux pane layout", "tags": ["mux"] }),
        );
        call(
            &s,
            "remind_me_add",
            json!({ "content": "mux in the terminal", "tags": ["term"] }),
        );

        let found = call(
            &s,
            "remind_me_search",
            json!({ "query": "mux", "tags": ["mux"], "response_format": "json" }),
        );
        let md = text(&found);
        assert!(md.contains("mux pane layout"), "{md}");
        assert!(!md.contains("mux in the terminal"), "{md}");

        let bad = call(
            &s,
            "remind_me_search",
            json!({ "query": "mux", "tag_mode": "some" }),
        );
        assert!(is_error(&bad), "{bad}");
    }

    #[test]
    fn a_decision_without_a_rationale_is_rejected_with_the_field_named() {
        let s = server();
        let bad = call(
            &s,
            "remind_me_add",
            json!({ "content": "use X", "memory_type": "decision" }),
        );
        assert!(is_error(&bad));
        assert!(text(&bad).contains("rationale"), "{}", text(&bad));

        let ok = call(
            &s,
            "remind_me_add",
            json!({ "content": "use X", "memory_type": "decision",
                    "metadata": { "rationale": "cheaper" }, "confidence": 0.8 }),
        );
        assert!(!is_error(&ok), "{}", text(&ok));
        let stored: Value = serde_json::from_str(&text(&ok)).unwrap();
        assert_eq!(stored["memory_type"], "decision");
        assert_eq!(stored["confidence"], 0.8);

        let out_of_range = call(
            &s,
            "remind_me_add",
            json!({ "content": "x", "confidence": 2 }),
        );
        assert!(is_error(&out_of_range) && text(&out_of_range).contains("confidence"));
    }

    #[test]
    fn update_sets_kind_fields_and_refuses_a_bad_outcome() {
        let s = server();
        let id = stored_id(&call(&s, "remind_me_add", json!({ "content": "a note" })));
        let bad = call(
            &s,
            "remind_me_update",
            json!({ "memory_id": id, "outcome": "done" }),
        );
        assert!(is_error(&bad) && text(&bad).contains("outcome"));

        let ok = call(
            &s,
            "remind_me_update",
            json!({ "memory_id": id, "memory_type": "action_item",
                    "metadata": { "due": "2026-10-05T09:00:00Z" }, "outcome": "done" }),
        );
        assert!(!is_error(&ok), "{}", text(&ok));
    }

    #[test]
    fn reclassify_and_decompose_refuse_a_malformed_kind() {
        let s = server();
        let id = stored_id(&call(&s, "remind_me_add", json!({ "content": "a note" })));
        let bad = call(
            &s,
            "remind_me_reclassify",
            json!({ "classifications": [{ "memory_id": id, "memory_type": "decision" }] }),
        );
        assert!(
            is_error(&bad) && text(&bad).contains("rationale"),
            "{}",
            text(&bad)
        );

        let cap = call(
            &s,
            "remind_me_auto_capture",
            json!({ "conversation": "u: hi", "summary": "greeting" }),
        );
        let capture: Value = serde_json::from_str(&text(&cap)).unwrap();
        let bad = call(
            &s,
            "remind_me_decompose",
            json!({ "capture_id": capture["capture_id"],
                    "facts": [{ "content": "use X", "memory_type": "decision" }] }),
        );
        assert!(
            is_error(&bad) && text(&bad).contains("rationale"),
            "{}",
            text(&bad)
        );
        let good = call(
            &s,
            "remind_me_decompose",
            json!({ "capture_id": capture["capture_id"],
                    "facts": [{ "content": "use X", "memory_type": "decision",
                                "metadata": { "rationale": "r" } }] }),
        );
        assert!(!is_error(&good), "{}", text(&good));
    }

    #[test]
    fn resolve_is_listed_and_demotes_a_reverted_decision() {
        let s = server();
        let schema = &tool(&s, "remind_me_resolve")["inputSchema"];
        assert_eq!(schema["required"], json!(["memory_id"]));
        assert_eq!(
            schema["properties"]["review"]["enum"],
            json!(["held", "revised", "reverted"])
        );
        let id = stored_id(&call(
            &s,
            "remind_me_add",
            json!({ "content": "adopt X", "memory_type": "decision",
                    "metadata": { "rationale": "r" } }),
        ));
        let resolved = call(
            &s,
            "remind_me_resolve",
            json!({ "memory_id": id, "outcome": "reverted", "note": "broke CI" }),
        );
        assert!(!is_error(&resolved), "{}", text(&resolved));
        let m: Value = serde_json::from_str(&text(&resolved)).unwrap();
        assert_eq!(m["outcome"], "reverted");
        assert_eq!(m["metadata"]["outcome_note"], "broke CI");

        let missing = call(
            &s,
            "remind_me_resolve",
            json!({ "memory_id": "mem_x", "outcome": "done" }),
        );
        assert!(is_error(&missing));
        let bad = call(
            &s,
            "remind_me_resolve",
            json!({ "memory_id": id, "outcome": "meh" }),
        );
        assert!(is_error(&bad) && text(&bad).contains("outcome"));
    }

    #[test]
    fn resolve_superseded_by_links_a_repeat_to_its_replacement() {
        let s = server();
        let schema = &tool(&s, "remind_me_resolve")["inputSchema"];
        assert_eq!(schema["properties"]["superseded_by"]["type"], "string");
        let add = |content: &str| {
            stored_id(&call(
                &s,
                "remind_me_add",
                json!({ "content": content, "memory_type": "decision",
                        "project": "p", "metadata": { "rationale": "r" } }),
            ))
        };
        let kept = add("adopt X, the numbered row");
        let repeat = add("adopt X, said again");

        let with_review = call(
            &s,
            "remind_me_resolve",
            json!({ "memory_id": repeat, "review": "held", "superseded_by": kept }),
        );
        assert!(is_error(&with_review), "{}", text(&with_review));

        for bad in [
            json!(""),
            json!("  "),
            json!(null),
            json!(7),
            json!([kept.clone()]),
        ] {
            let refused = call(
                &s,
                "remind_me_resolve",
                json!({ "memory_id": repeat, "outcome": "superseded", "superseded_by": bad }),
            );
            assert!(is_error(&refused), "{bad}: {}", text(&refused));
        }
        let untouched = call(
            &s,
            "remind_me_get",
            json!({ "memory_id": repeat, "response_format": "json" }),
        );
        assert!(
            !text(&untouched).contains("\"outcome\": \"superseded\""),
            "{}",
            text(&untouched)
        );

        let resolved = call(
            &s,
            "remind_me_resolve",
            json!({ "memory_id": repeat, "outcome": "superseded", "superseded_by": kept }),
        );
        assert!(!is_error(&resolved), "{}", text(&resolved));
        let m: Value = serde_json::from_str(&text(&resolved)).unwrap();
        assert_eq!(m["outcome"], "superseded");
        assert_eq!(m["superseded_by"], json!(kept));
    }

    #[test]
    fn resolve_records_a_review_separately_from_the_outcome() {
        let s = server();
        let id = stored_id(&call(
            &s,
            "remind_me_add",
            json!({ "content": "adopt Y", "memory_type": "decision",
                    "metadata": { "rationale": "r" } }),
        ));
        call(
            &s,
            "remind_me_resolve",
            json!({ "memory_id": id, "outcome": "done" }),
        );
        let reviewed = call(
            &s,
            "remind_me_resolve",
            json!({ "memory_id": id, "review": "held", "note": "fewer pages" }),
        );
        assert!(!is_error(&reviewed), "{}", text(&reviewed));
        let m: Value = serde_json::from_str(&text(&reviewed)).unwrap();
        assert_eq!(m["outcome"], "done");
        assert_eq!(m["metadata"]["review"]["outcome"], "held");
        assert_eq!(m["metadata"]["review"]["note"], "fewer pages");

        for args in [
            json!({ "memory_id": id }),
            json!({ "memory_id": id, "outcome": "done", "review": "held" }),
        ] {
            let both = call(&s, "remind_me_resolve", args);
            assert!(
                is_error(&both) && text(&both).contains("exactly one"),
                "{}",
                text(&both)
            );
        }
        let bad = call(
            &s,
            "remind_me_resolve",
            json!({ "memory_id": id, "review": "fine" }),
        );
        assert!(
            is_error(&bad) && text(&bad).contains("review"),
            "{}",
            text(&bad)
        );
    }

    #[test]
    fn markdown_shows_kind_extras_and_the_expired_mark() {
        let s = server();
        call(
            &s,
            "remind_me_add",
            json!({ "content": "quokka policy", "memory_type": "decision",
                    "metadata": { "rationale": "one store", "alternatives": ["sqlite"] },
                    "confidence": 0.5, "valid_until": "2020-01-01T00:00:00Z" }),
        );
        let compact = text(&call(
            &s,
            "remind_me_search",
            json!({ "query": "quokka policy" }),
        ));
        assert!(
            compact.contains("expired"),
            "a compact hit keeps its marks: {compact}"
        );
        let json = text(&call(
            &s,
            "remind_me_search",
            json!({ "query": "quokka policy", "response_format": "json" }),
        ));
        let hit = &serde_json::from_str::<Value>(&json).unwrap()["memories"][0];
        assert_eq!(hit["expired"], true, "{hit}");
        assert_eq!(hit["valid_until"], "2020-01-01T00:00:00Z", "{hit}");
        assert_eq!(hit["confidence"], 0.5, "{hit}");
        let found = call(
            &s,
            "remind_me_search",
            json!({ "query": "quokka policy", "detail": "full" }),
        );
        let md = text(&found);
        assert!(md.contains("**Rationale:** one store"), "{md}");
        assert!(md.contains("**Alternatives:** sqlite"), "{md}");
        assert!(
            md.contains("expired") && md.contains("confidence 0.50"),
            "{md}"
        );

        let hidden = call(
            &s,
            "remind_me_search",
            json!({ "query": "quokka policy", "include_expired": false }),
        );
        assert!(text(&hidden).contains("No memories"), "{}", text(&hidden));
    }

    #[test]
    fn a_queryless_window_search_is_narrowed_ranked_by_validity_and_limited() {
        let s = server();
        call(
            &s,
            "remind_me_add",
            json!({ "content": "solid mux note", "tags": ["mux"] }),
        );
        call(
            &s,
            "remind_me_add",
            json!({ "content": "shaky mux note", "tags": ["mux"], "confidence": 0.2 }),
        );
        call(
            &s,
            "remind_me_add",
            json!({ "content": "term pane note", "tags": ["term"] }),
        );

        let search = |args: Value| text(&call(&s, "remind_me_search", args));
        // Newest first would put the shaky note on top; low confidence
        // demotes it, and the limit keeps one.
        let top = search(json!({ "query": "", "since": "1h", "tags": ["mux"], "limit": 1 }));
        assert!(top.contains("solid mux note"), "{top}");
        assert!(
            !top.contains("shaky mux note") && !top.contains("term pane note"),
            "{top}"
        );

        let both = search(json!({ "query": "", "since": "1h", "tags": ["mux"], "limit": 5 }));
        assert!(
            both.contains("shaky mux note") && !both.contains("term pane note"),
            "{both}"
        );

        let none = search(json!({ "query": "", "since": "1h", "repo": "github.com/acme/none" }));
        assert!(none.contains("No memories"), "{none}");
    }

    #[test]
    fn search_takes_a_time_window_and_lists_it_without_a_query() {
        let s = server();
        let search = tool(&s, "remind_me_search");
        for field in ["since", "until", "time_field"] {
            assert!(
                search["inputSchema"]["properties"][field].is_object(),
                "{field}"
            );
        }
        call(
            &s,
            "remind_me_add",
            json!({ "content": "wombat burrow note" }),
        );

        let listed = call(
            &s,
            "remind_me_search",
            json!({ "query": "", "since": "1h", "response_format": "json" }),
        );
        assert!(!is_error(&listed), "{}", text(&listed));
        assert!(
            text(&listed).contains("wombat burrow note"),
            "{}",
            text(&listed)
        );

        let future = call(
            &s,
            "remind_me_search",
            json!({ "query": "wombat", "since": "2999-01-01T00:00:00Z" }),
        );
        assert!(text(&future).contains("No memories"), "{}", text(&future));

        let bad = call(
            &s,
            "remind_me_search",
            json!({ "query": "", "since": "soon" }),
        );
        assert!(
            is_error(&bad) && text(&bad).contains("`since`"),
            "{}",
            text(&bad)
        );
        let backwards = call(
            &s,
            "remind_me_search",
            json!({ "query": "", "since": "1d", "until": "2d" }),
        );
        assert!(is_error(&backwards) && text(&backwards).contains("must be after"));
    }
    #[test]
    fn links_travel_through_add_update_get_and_search() {
        let server = server();
        let fact = stored_id(&call(
            &server,
            "remind_me_add",
            json!({ "content": "zebra base fact" }),
        ));
        let note = call(
            &server,
            "remind_me_add",
            json!({ "content": "zebra note", "links": [{ "rel": "relates_to", "to": fact }] }),
        );
        assert!(!is_error(&note), "{}", text(&note));
        let note = stored_id(&note);

        // get shows both directions, by the name each end reads.
        let got: Value = serde_json::from_str(&text(&call(
            &server,
            "remind_me_get",
            json!({ "memory_id": note }),
        )))
        .unwrap();
        assert_eq!(got["links"][0]["id"], fact.as_str());
        assert_eq!(got["links"][0]["rel"], "relates_to");
        let base: Value = serde_json::from_str(&text(&call(
            &server,
            "remind_me_get",
            json!({ "memory_id": fact }),
        )))
        .unwrap();
        assert_eq!(base["linked_from"][0]["id"], note.as_str());

        // search filters by either end; an unknown record matches nothing.
        let ids = |args: Value| -> Vec<String> {
            let res: Value =
                serde_json::from_str(&text(&call(&server, "remind_me_search", args))).unwrap();
            res["memories"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m["id"].as_str().unwrap().to_string())
                .collect()
        };
        let q = |extra: Value| {
            let mut a = json!({ "query": "zebra", "response_format": "json" });
            a.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            a
        };
        assert_eq!(ids(q(json!({}))).len(), 2);
        assert_eq!(ids(q(json!({ "linked_from": fact }))), vec![note.clone()]);
        assert_eq!(
            ids(q(json!({ "linked_to": note, "link_rel": "relates_to" }))),
            vec![fact.clone()]
        );
        assert!(ids(q(json!({ "linked_to": "nope" }))).is_empty());

        // update replaces only the relation it names.
        let other = stored_id(&call(
            &server,
            "remind_me_add",
            json!({ "content": "zebra other" }),
        ));
        let done = call(
            &server,
            "remind_me_update",
            json!({ "memory_id": note, "links": [{ "rel": "relates_to", "to": other }] }),
        );
        assert!(!is_error(&done), "{}", text(&done));
        let got: Value = serde_json::from_str(&text(&call(
            &server,
            "remind_me_get",
            json!({ "memory_id": note }),
        )))
        .unwrap();
        assert_eq!(got["links"].as_array().unwrap().len(), 1);
        assert_eq!(got["links"][0]["id"], other.as_str());
    }

    #[test]
    fn a_bad_link_refuses_the_add_and_stores_nothing() {
        let server = server();
        for args in [
            json!({ "content": "a", "answers": ["Q1048"], "memory_type": "decision", "metadata": { "rationale": "r" } }),
            json!({ "content": "a", "answers": ["Q1048"] }),
            json!({ "content": "a", "source_dialog": "nope" }),
            json!({ "content": "a", "links": [{ "rel": "likes", "to": "x" }] }),
        ] {
            let r = call(&server, "remind_me_add", args.clone());
            assert!(is_error(&r), "{args}: {}", text(&r));
        }
        let all = call(
            &server,
            "remind_me_search",
            json!({ "query": "", "since": "1d", "response_format": "json" }),
        );
        assert!(text(&all).contains("\"returned\": 0"), "{}", text(&all));
    }
    /// What a caller sees of `id`'s links, and its version.
    fn linked(server: &McpServer, id: &str) -> (Value, String) {
        let got: Value = serde_json::from_str(&text(&call(
            server,
            "remind_me_get",
            json!({ "memory_id": id }),
        )))
        .unwrap();
        (
            got["links"].clone(),
            got["version"].as_str().unwrap().to_string(),
        )
    }

    #[test]
    fn a_link_that_fails_late_leaves_no_memory_edge_or_mirror() {
        let server = server();
        let fact = stored_id(&call(
            &server,
            "remind_me_add",
            json!({ "content": "kiwi base" }),
        ));

        // Add: a valid first link, then a raw id that names nothing.
        let r = call(
            &server,
            "remind_me_add",
            json!({ "content": "kiwi new", "links": [
                { "rel": "relates_to", "to": fact }, { "rel": "relates_to", "to": "ghost" }] }),
        );
        assert!(is_error(&r), "{}", text(&r));
        let found = text(&call(
            &server,
            "remind_me_search",
            json!({ "query": "kiwi", "response_format": "json" }),
        ));
        assert!(found.contains("\"returned\": 1"), "{found}");
        assert_eq!(linked(&server, &fact).0, json!([]));
        let base: Value = serde_json::from_str(&text(&call(
            &server,
            "remind_me_get",
            json!({ "memory_id": fact }),
        )))
        .unwrap();
        assert_eq!(base["linked_from"], json!([]));

        // A link the relation refuses (answers needs a question), after a valid one.
        let r = call(
            &server,
            "remind_me_add",
            json!({ "content": "kiwi decision", "memory_type": "decision",
                    "metadata": { "rationale": "r" },
                    "links": [{ "rel": "relates_to", "to": fact }, { "rel": "answers", "to": fact }] }),
        );
        assert!(is_error(&r), "{}", text(&r));
        assert_eq!(linked(&server, &fact).0, json!([]));
        let found = text(&call(
            &server,
            "remind_me_search",
            json!({ "query": "kiwi", "response_format": "json" }),
        ));
        assert!(found.contains("\"returned\": 1"), "{found}");
    }

    #[test]
    fn a_failed_update_keeps_every_old_edge_and_the_memory() {
        let server = server();
        let a = stored_id(&call(
            &server,
            "remind_me_add",
            json!({ "content": "plum a" }),
        ));
        let b = stored_id(&call(
            &server,
            "remind_me_add",
            json!({ "content": "plum b" }),
        ));
        let note = stored_id(&call(
            &server,
            "remind_me_add",
            json!({ "content": "plum note", "links": [{ "rel": "relates_to", "to": a }] }),
        ));
        let before = linked(&server, &note);
        for bad in [
            // a valid new target, then a ghost: the old edge must survive
            json!({ "links": [{ "rel": "relates_to", "to": b }, { "rel": "relates_to", "to": "ghost" }] }),
            // a self link
            json!({ "links": [{ "rel": "relates_to", "to": note }] }),
            // content changes with a bad link: the content must not land
            json!({ "content": "plum CHANGED", "links": [{ "rel": "relates_to", "to": "ghost" }] }),
        ] {
            let mut args = json!({ "memory_id": note });
            args.as_object_mut()
                .unwrap()
                .extend(bad.as_object().unwrap().clone());
            let r = call(&server, "remind_me_update", args);
            assert!(is_error(&r), "{}", text(&r));
            assert_eq!(linked(&server, &note), before);
        }
        let got = text(&call(
            &server,
            "remind_me_get",
            json!({ "memory_id": note }),
        ));
        assert!(
            got.contains("plum note") && !got.contains("CHANGED"),
            "{got}"
        );
    }

    #[test]
    fn a_stale_version_refuses_a_links_only_update() {
        let server = server();
        let a = stored_id(&call(
            &server,
            "remind_me_add",
            json!({ "content": "fig a" }),
        ));
        let note = stored_id(&call(
            &server,
            "remind_me_add",
            json!({ "content": "fig note" }),
        ));
        let (_, version) = linked(&server, &note);
        let ok = call(
            &server,
            "remind_me_update",
            json!({ "memory_id": note, "if_version": version, "links": [{ "rel": "relates_to", "to": a }] }),
        );
        assert!(!is_error(&ok), "{}", text(&ok));
        // The same, now stale, version.
        let stale = call(
            &server,
            "remind_me_update",
            json!({ "memory_id": note, "if_version": version, "links": [{ "rel": "relates_to", "to": a }] }),
        );
        assert!(is_error(&stale), "{}", text(&stale));
        let (links, _) = linked(&server, &note);
        assert_eq!(links.as_array().unwrap().len(), 1);
    }
    #[test]
    fn two_replacements_from_one_version_conflict_and_keep_the_first() {
        let server = server();
        let a = stored_id(&call(
            &server,
            "remind_me_add",
            json!({ "content": "date a" }),
        ));
        let b = stored_id(&call(
            &server,
            "remind_me_add",
            json!({ "content": "date b" }),
        ));
        let note = stored_id(&call(
            &server,
            "remind_me_add",
            json!({ "content": "date note" }),
        ));
        let (_, read) = linked(&server, &note);
        let set = |to: &str| {
            call(
                &server,
                "remind_me_update",
                json!({ "memory_id": note, "if_version": read, "links": [{ "rel": "relates_to", "to": to }] }),
            )
        };
        let first = set(&a);
        assert!(!is_error(&first), "{}", text(&first));
        let second = set(&b);
        assert!(is_error(&second), "{}", text(&second));
        assert!(
            text(&second).contains("current_version"),
            "{}",
            text(&second)
        );
        let (links, _) = linked(&server, &note);
        assert_eq!(links.as_array().unwrap().len(), 1);
        assert_eq!(links[0]["id"], a.as_str());
    }

    #[test]
    fn an_explicit_from_dialog_must_name_a_dialog() {
        let server = server();
        let fact = stored_id(&call(
            &server,
            "remind_me_add",
            json!({ "content": "pear fact" }),
        ));
        let note = stored_id(&call(
            &server,
            "remind_me_add",
            json!({ "content": "pear note" }),
        ));
        for args in [
            json!({ "content": "x", "links": [{ "rel": "from_dialog", "to": fact }] }),
            json!({ "memory_id": note, "links": [{ "rel": "from_dialog", "to": fact }] }),
        ] {
            let tool = if args.get("memory_id").is_some() {
                "remind_me_update"
            } else {
                "remind_me_add"
            };
            let r = call(&server, tool, args.clone());
            assert!(is_error(&r), "{args}: {}", text(&r));
        }
        assert_eq!(linked(&server, &note).0, json!([]));
    }
    #[test]
    fn the_link_filter_applies_before_the_limit() {
        let server = server();
        let anchor = stored_id(&call(
            &server,
            "remind_me_add",
            json!({ "content": "quince anchor" }),
        ));
        for n in 0..5 {
            call(
                &server,
                "remind_me_add",
                json!({ "content": format!("quince filler {n}") }),
            );
        }
        let linked_one = stored_id(&call(
            &server,
            "remind_me_add",
            json!({ "content": "quince linked", "links": [{ "rel": "relates_to", "to": anchor }] }),
        ));
        let res: Value = serde_json::from_str(&text(&call(
            &server,
            "remind_me_search",
            json!({ "query": "quince", "limit": 1, "linked_to": linked_one, "response_format": "json" }),
        )))
        .unwrap();
        assert_eq!(res["memories"][0]["id"], anchor.as_str(), "{res}");
        let res: Value = serde_json::from_str(&text(&call(
            &server,
            "remind_me_search",
            json!({ "query": "quince", "limit": 1, "linked_from": anchor, "response_format": "json" }),
        )))
        .unwrap();
        assert_eq!(res["memories"][0]["id"], linked_one.as_str(), "{res}");
    }
    /// A server whose store already holds synthetic numbered records.
    fn seeded(rows: &[(&str, &str, &str, bool)]) -> McpServer {
        use remind_me_core::db::memories::{Memories, NewMemory};
        let db = Database::open_in_memory().unwrap();
        {
            let store = db.store();
            for (id, kind, reference, sensitive) in rows {
                let mut row =
                    NewMemory::new(*id, format!("{id} seeded"), "2026-12-28T00:00:00+00:00");
                row.memory_type = (*kind).to_string();
                row.sensitive = *sensitive;
                let key = if *kind == "question" {
                    "question_ref"
                } else {
                    "decision_ref"
                };
                row.metadata = json!({ key: reference });
                Memories::new(&store).insert(&row).unwrap();
            }
        }
        McpServer::new(db)
    }

    #[test]
    fn a_hidden_number_refuses_exactly_like_an_absent_one() {
        let server = seeded(&[
            ("qh", "question", "Q1048", true),
            ("dh", "decision", "D1300", true),
            ("qv", "question", "Q1050", false),
            ("qd1", "question", "Q1060", false),
            ("qd2", "question", "Q1060", true),
        ]);
        let refusal = |args: Value| {
            let r = call(&server, "remind_me_add", args);
            assert!(is_error(&r), "{}", text(&r));
            text(&r)
        };
        let add_links =
            |to: &str| json!({ "content": "probe", "links": [{ "rel": "relates_to", "to": to }] });
        // Hidden and absent numbers read alike, naming only what was written.
        for (hidden, absent) in [("Q1048", "Q1999"), ("D1300", "D1999")] {
            let h = refusal(add_links(hidden));
            let a = refusal(add_links(absent));
            assert_eq!(h.replace(hidden, "X"), a.replace(absent, "X"));
            assert!(!h.contains("qh") && !h.contains("dh"), "{h}");
        }
        let h = refusal(
            json!({ "content": "probe", "memory_type": "decision", "metadata": { "rationale": "r" }, "answers": ["Q1048"] }),
        );
        assert!(h.contains("Q1048") && !h.contains("qh"), "{h}");
        // One readable holder and one hidden holder: the readable one answers.
        let ok = call(&server, "remind_me_add", add_links("Q1060"));
        assert!(!is_error(&ok), "{}", text(&ok));
        // A visible one is fine, and nothing was stored by the refusals.
        let found = text(&call(
            &server,
            "remind_me_search",
            json!({ "query": "probe", "response_format": "json" }),
        ));
        assert!(found.contains("\"returned\": 1"), "{found}");
        // Only the result set is compared: the response also carries timings.
        let search = |to: &str| {
            let res: Value = serde_json::from_str(&text(&call(
                &server,
                "remind_me_search",
                json!({ "query": "seeded", "linked_from": to, "include_sensitive": false, "response_format": "json" }),
            )))
            .unwrap();
            (res["memories"].clone(), res["total_candidates"].clone())
        };
        assert_eq!(search("Q1048"), search("Q1999"));
    }

    #[test]
    fn a_superseded_record_cannot_supersede_back() {
        let server = server();
        let a = stored_id(&call(
            &server,
            "remind_me_add",
            json!({ "content": "cycle a" }),
        ));
        let b = stored_id(&call(
            &server,
            "remind_me_add",
            json!({ "content": "cycle b", "links": [{ "rel": "supersedes", "to": a }] }),
        ));
        let r = call(
            &server,
            "remind_me_update",
            json!({ "memory_id": a, "links": [{ "rel": "supersedes", "to": b }] }),
        );
        assert!(is_error(&r), "{}", text(&r));
        assert_eq!(linked(&server, &a).0, json!([]));
    }
    #[test]
    fn a_link_filter_is_refused_with_a_historical_search() {
        let server = server();
        let a = stored_id(&call(
            &server,
            "remind_me_add",
            json!({ "content": "mango a" }),
        ));
        stored_id(&call(
            &server,
            "remind_me_add",
            json!({ "content": "mango b", "links": [{ "rel": "relates_to", "to": a }] }),
        ));
        for filter in [json!({ "linked_from": a }), json!({ "linked_to": a })] {
            for when in [
                json!({ "as_of": "1h" }),
                json!({ "valid_at": "2026-01-01T00:00:00Z" }),
            ] {
                let mut args = json!({ "query": "mango" });
                let o = args.as_object_mut().unwrap();
                o.extend(filter.as_object().unwrap().clone());
                o.extend(when.as_object().unwrap().clone());
                let r = call(&server, "remind_me_search", args);
                assert!(is_error(&r), "{}", text(&r));
                assert!(text(&r).contains("current links"), "{}", text(&r));
            }
        }
        // Without a time argument the same filter works.
        let ok = call(
            &server,
            "remind_me_search",
            json!({ "query": "mango", "linked_from": a }),
        );
        assert!(!is_error(&ok), "{}", text(&ok));
    }
}
