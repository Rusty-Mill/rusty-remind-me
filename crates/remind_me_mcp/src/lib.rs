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
mod tests;

#[cfg(test)]
mod handshake_identity;

/// Wave 1A: typed kinds, outcomes and the advertised surface, over JSON-RPC.
#[cfg(test)]
mod structure_tests;
