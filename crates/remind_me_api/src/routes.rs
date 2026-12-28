//! Route handlers: one per HTTP endpoint, each a thin wrapper over an
//! existing `remind_me_core` function.
//!
//! Nothing here reimplements query logic that already exists for the MCP
//! tools or another HTTP route — see each handler's doc comment for which
//! core function it defers to. The `bulk/*` routes are the exception: they
//! have no MCP-tool equivalent (a dashboard selects a batch, then acts on
//! exactly that selection), so their logic lives in
//! `remind_me_core::db::queries::{bulk_delete, bulk_tag}` as new, tested core
//! functions rather than inline here.

use crate::http::{Body, Request};
use remind_me_core::context::ScopeFilter;
use remind_me_core::db::queries;
use remind_me_core::db::{Store, StoreError};
use remind_me_core::entity::{entity_profile, list_entities, traverse_from_name};
use remind_me_core::import_paths::{self, ImportPathError};
use remind_me_core::kinds::StructuredFields;
use remind_me_core::status::SubsystemStatus;
use remind_me_core::webhook::constant_time_eq;
use remind_me_core::wiki_fs::Wiki;
use remind_me_core::{
    self as core, context_brief, digest, export, importer, saved_searches, stats, vitality,
    BulkImportDirInput, BulkTagInput, ChatImportInput, EntityTraverseInput, ExportFormat,
    ExportInput, MemoryAddInput, MemoryListInput, MemoryUpdateInput, ReclassifyInput,
    ReminderWindow, SaveSearchInput, SearchChips, SearchPageInput, SetReminderInput,
    SetReminderOutcome, UpdateOutcome, BULK_IDS_MAX, LIST_LIMIT_MAX, LIST_LIMIT_MIN,
    REMINDER_LIMIT_MAX, REMINDER_LIMIT_MIN,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;

pub type Params = HashMap<String, String>;
pub type Handler = fn(&Store<'_>, &Wiki, &Request, &Params) -> (u16, Body);

pub struct Route {
    pub methods: &'static [&'static str],
    pub pattern: &'static str,
    pub handler: Handler,
}

fn ok(value: impl serde::Serialize) -> (u16, Body) {
    (
        200,
        Body::Json(serde_json::to_value(value).unwrap_or(json!({}))),
    )
}

fn err(status: u16, message: impl Into<String>) -> (u16, Body) {
    (status, Body::Json(json!({ "error": message.into() })))
}

fn internal_err(e: impl std::fmt::Display) -> (u16, Body) {
    err(500, e.to_string())
}

/// 409 for a write refused by its `if_version` (#1487): the same body the
/// MCP tools return (pack D121).
fn conflict(current_version: &str, updated_at: Option<&str>, read_with: &str) -> (u16, Body) {
    (
        409,
        Body::Json(remind_me_core::version::conflict_body(
            current_version,
            updated_at,
            read_with,
        )),
    )
}

/// `value` as JSON with a `version` field beside its own (#1487).
fn with_version(value: impl serde::Serialize, version: String) -> (u16, Body) {
    let mut body = serde_json::to_value(value).unwrap_or(json!({}));
    if let Some(object) = body.as_object_mut() {
        object.insert("version".into(), json!(version));
    }
    (200, Body::Json(body))
}

/// The optional `if_version` body field, or the 400 for one that is not a
/// string.
fn if_version(body: &Value) -> Result<Option<&str>, (u16, Body)> {
    remind_me_core::version::field(body).map_err(|e| err(400, e.to_string()))
}

/// Parse the request body as JSON, or `Err` with the 400 response to send.
fn json_body(request: &Request) -> Result<Value, (u16, Body)> {
    serde_json::from_slice(&request.body).map_err(|e| err(400, format!("Invalid JSON body: {}", e)))
}

/// Parse the request body into `T`, or `Err` with the 400 response to send.
fn parsed_body<T: serde::de::DeserializeOwned>(request: &Request) -> Result<T, (u16, Body)> {
    serde_json::from_slice(&request.body).map_err(|e| err(400, format!("Invalid JSON body: {}", e)))
}

fn int_query(request: &Request, name: &str, default: usize) -> Result<usize, (u16, Body)> {
    request.query_usize(name, default).map_err(|e| err(400, e))
}

// ---------------------------------------------------------------------------
// Liveness
// ---------------------------------------------------------------------------

/// Unauthenticated liveness probe. Reveals no data — always public, even when
/// `REMIND_ME_API_KEY` is set, matching the reference's own rationale: a
/// health check has to work whether or not auth is configured.
pub fn health(_conn: &Store<'_>, _wiki: &Wiki, _req: &Request, _params: &Params) -> (u16, Body) {
    // The version rides on `/health` rather than only on `/api/versions`
    // because this route is unauthenticated, and the reference is explicit
    // about why that matters: a wrong or missing API key is exactly the
    // situation where you most want to know which build you are talking to.
    // The dashboard header reads its own node's version from here for that
    // reason, and asks `/api/versions` only for the hub's.
    ok(json!({
        "status": "ok",
        "version": remind_me_core::updater::INSTALLED_VERSION,
        "commit": remind_me_core::updater::BUILD_COMMIT,
    }))
}

/// The recorded history of the vault's shape, oldest first.
///
/// A snapshot is captured at most once per calendar day, so this is the series
/// a chart plots directly. Empty until the first capture — a new install has
/// no history, which is different from a flat one.
pub fn api_analytics_trend(
    store: &Store<'_>,
    _wiki: &Wiki,
    _req: &Request,
    _params: &Params,
) -> (u16, Body) {
    // Captured on read rather than only from a scheduler: this crate has no
    // always-on poll loop yet, and a trend that only fills in while a
    // background task happens to be running would be empty on exactly the
    // installs most likely to look at it. Idempotent per day, so a page
    // refresh costs one indexed lookup.
    let _ = remind_me_core::analytics::capture_snapshot(store);

    match remind_me_core::analytics::trend(store) {
        Ok(snapshots) => ok(json!({ "snapshots": snapshots })),
        Err(e) => err(500, format!("analytics trend failed: {}", e)),
    }
}

/// This node's build and identity. Auth-gated by the `/api/` prefix, unlike
/// `/health`, which publishes only the build.
pub fn api_versions(
    _conn: &Store<'_>,
    _wiki: &Wiki,
    _req: &Request,
    _params: &Params,
) -> (u16, Body) {
    let node_id = remind_me_core::sync::configured_node_id();
    ok(json!({
        "version": remind_me_core::updater::INSTALLED_VERSION,
        // `""` means unconfigured, and an empty string in a UI reads as a
        // rendering bug rather than as an absence.
        "node_id": if node_id.is_empty() { Value::Null } else { Value::String(node_id) },
    }))
}

// ---------------------------------------------------------------------------
// Dashboard (#78)
// ---------------------------------------------------------------------------

/// The dashboard's scripts, in dependency order (ADR-0042).
///
/// Plain JavaScript, no framework, no build step and no CDN (D221): the page
/// is served whole from the binary and works offline. Each entry is emitted
/// as its own classic `<script>` block; those share one global scope and run
/// in document order, so **the order of this array is load-bearing**. A file
/// may use anything declared by a file above it at load time, and anything
/// at all once the last file has run. The standalone StretchText component
/// first (#1688), then pure logic (no DOM, unit-tested under Node), the
/// rendering core, the fetch layer, state, screens, forms, and the shell,
/// which boots the page.
///
/// Separate blocks rather than one concatenation, so a syntax error or a
/// throw names the file it came from.
const DASHBOARD_SOURCES: &[(&str, &str)] = &[
    // Standalone (#1688): reads nothing from the page, so it can go first.
    ("stretchtext.js", include_str!("dashboard/stretchtext.js")),
    ("logic.js", include_str!("dashboard/logic.js")),
    (
        "markdown_logic.js",
        include_str!("dashboard/markdown_logic.js"),
    ),
    (
        "timeline_logic.js",
        include_str!("dashboard/timeline_logic.js"),
    ),
    ("today_logic.js", include_str!("dashboard/today_logic.js")),
    ("search_logic.js", include_str!("dashboard/search_logic.js")),
    ("sky_logic.js", include_str!("dashboard/sky_logic.js")),
    ("dom.js", include_str!("dashboard/dom.js")),
    ("api.js", include_str!("dashboard/api.js")),
    ("panels.js", include_str!("dashboard/panels.js")),
    ("stores.js", include_str!("dashboard/stores.js")),
    ("views.js", include_str!("dashboard/views.js")),
    ("item_logic.js", include_str!("dashboard/item_logic.js")),
    ("item.js", include_str!("dashboard/item.js")),
    ("search.js", include_str!("dashboard/search.js")),
    ("timeline.js", include_str!("dashboard/timeline.js")),
    ("forms.js", include_str!("dashboard/forms.js")),
    ("wiki.js", include_str!("dashboard/wiki.js")),
    ("admin.js", include_str!("dashboard/admin.js")),
    ("palette.js", include_str!("dashboard/palette.js")),
    ("today.js", include_str!("dashboard/today.js")),
    ("decisions.js", include_str!("dashboard/decisions.js")),
    ("questions.js", include_str!("dashboard/questions.js")),
    ("candidates.js", include_str!("dashboard/candidates.js")),
    ("sky.js", include_str!("dashboard/sky.js")),
    ("app.js", include_str!("dashboard/app.js")),
];

/// The tokens and every rule the scripts' class names refer to.
const DASHBOARD_CSS: &str = include_str!("dashboard/dashboard.css");

/// The page's typefaces (SIL OFL 1.1, licences beside them in
/// `dashboard/fonts/`), copied from Mill Board and served from the binary
/// so the page asks no other host for anything.
const DASHBOARD_FONTS: &[(&str, &[u8])] = &[
    (
        "hanken-grotesk.woff2",
        include_bytes!("dashboard/fonts/hanken-grotesk.woff2"),
    ),
    (
        "barlow-condensed-700.woff2",
        include_bytes!("dashboard/fonts/barlow-condensed-700.woff2"),
    ),
];

/// Every source above as its own script block, labelled with the file it
/// came from so a console stack trace points at a real path.
fn dashboard_scripts() -> String {
    DASHBOARD_SOURCES
        .iter()
        .map(|(name, source)| format!("<script data-file=\"{name}\">\n{source}\n</script>"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The whole page: styles, two mount points (the page, and the modal layer
/// above it), then the scripts. Nothing loads from another origin.
fn dashboard_html() -> String {
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="UTF-8">
<meta name="viewport" content="width=device-width, initial-scale=1.0">
<title>Remind Me</title>
<style>
{css}
</style>
</head>
<body>
<div id="app"></div>
<div id="modal"></div>
<noscript>The dashboard needs JavaScript.</noscript>
{scripts}
</body>
</html>"#,
        css = DASHBOARD_CSS,
        scripts = dashboard_scripts()
    )
}

/// Serve the dashboard as a single-page app — the reference's own
/// `Route("/", index)`, part of the same routes/middleware set as `/api/*`
/// (this crate's `ROUTES` table and CORS policy, not a separate server).
pub fn dashboard(_conn: &Store<'_>, _wiki: &Wiki, _req: &Request, _params: &Params) -> (u16, Body) {
    (
        200,
        Body::Raw {
            content_type: "text/html; charset=utf-8",
            payload: dashboard_html(),
        },
    )
}

/// `GET /ui/fonts/{file}`: one of [`DASHBOARD_FONTS`], cacheable for a year
/// because its bytes only change with the binary. Outside `/api/`, so no key.
pub fn dashboard_font(
    _conn: &Store<'_>,
    _wiki: &Wiki,
    _req: &Request,
    params: &Params,
) -> (u16, Body) {
    let name = params.get("file").map(String::as_str).unwrap_or_default();
    match DASHBOARD_FONTS.iter().find(|(file, _)| *file == name) {
        Some((_, bytes)) => (
            200,
            Body::Bytes {
                content_type: "font/woff2",
                payload: bytes,
            },
        ),
        None => (404, Body::Json(json!({ "error": "Not Found" }))),
    }
}

// ---------------------------------------------------------------------------
// Stats / vitality
// ---------------------------------------------------------------------------

/// `stats::collect_dashboard` — the dashboard's own shape (`total`, `imports`,
/// `tags`), not `remind_me_stats`'s. Using the wrong one here previously left
/// the dashboard header, sidebar total, and "Unique Tags" card reading `0`
/// via their JS `||0` fallbacks (`stats.total`/`stats.tags` were absent, not
/// wrong), with nothing erroring to surface it.
pub fn api_stats(store: &Store<'_>, _wiki: &Wiki, _req: &Request, _params: &Params) -> (u16, Body) {
    match stats::collect_dashboard(store) {
        Ok(s) => ok(s),
        Err(e) => internal_err(e),
    }
}

/// `vitality::build_vitality_report`, shared with `remind_me_vitality_report`.
pub fn api_vitality(
    store: &Store<'_>,
    _wiki: &Wiki,
    _req: &Request,
    _params: &Params,
) -> (u16, Body) {
    match vitality::build_vitality_report(store) {
        Ok(report) => ok(report),
        Err(e) => internal_err(e),
    }
}

// ---------------------------------------------------------------------------
// Memory CRUD
// ---------------------------------------------------------------------------

/// `?compact=1` returns slim rows (see [`compact_row`]).
/// `queries::list_memories`, reused verbatim — so this route's `limit` cap is
/// this crate's existing [`LIST_LIMIT_MAX`] (100), not the reference's 200:
/// one core function, one bound, across MCP and HTTP. Filters: `category`,
/// `source`, `tags`, `project`, `memory_type` and `include_sensitive`, and a
/// `since`/`until` window parsed as search parses it (#1690, approved on
/// #764), which lists newest first by instant through
/// `queries::list_memories_in`. A bad bound is a 400.
pub fn api_list(store: &Store<'_>, _wiki: &Wiki, req: &Request, _params: &Params) -> (u16, Body) {
    let limit = match int_query(req, "limit", 20) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let offset = match int_query(req, "offset", 0) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let window = match core::dialog_browse::window(req.query_str("since"), req.query_str("until")) {
        Ok(w) => w,
        Err(why) => return err(400, why),
    };
    // `?content_max=N` clips each row's `content` to N characters: a screen
    // that shows titles or counts need not download whole dialogs (#1727).
    let content_max = match req.query_str("content_max") {
        None => None,
        Some(v) => match v.parse::<usize>() {
            Ok(n) => Some(n),
            Err(_) => {
                return err(
                    400,
                    format!("content_max must be a whole number, got {v:?}"),
                )
            }
        },
    };
    let input = MemoryListInput {
        // `?project=` (D223): the dashboard's project chip. Case-insensitive,
        // blank is no filter, as ScopeFilter matches it everywhere else.
        scope: ScopeFilter {
            project: req.query_str("project").map(str::to_string),
            ..Default::default()
        },
        category: req.query_str("category").map(str::to_string),
        source: req.query_str("source").map(str::to_string),
        tags: req.query_list("tags"),
        // `?memory_type=` (#764 API decision, 2026-12-04): Today's open
        // action items and decisions. Blank is no filter.
        memory_type: req.query_str("memory_type").map(str::to_string),
        // The dashboard is the same single user, but "don't surface by
        // default" means the same thing here as it does over MCP: opt in
        // explicitly with ?include_sensitive=1 or it stays hidden.
        include_sensitive: req
            .query_str("include_sensitive")
            .is_some_and(|v| matches!(v, "1" | "true" | "yes")),
        limit,
        offset,
        response_format: Default::default(),
    };
    match queries::list_memories_in(store, &input, window) {
        Ok(result) => {
            let has_more = result.total > result.offset + result.memories.len();
            let compact = req
                .query_str("compact")
                .is_some_and(|v| matches!(v, "1" | "true" | "yes"));
            let mut memories = json!(result
                .memories
                .iter()
                .map(|m| if compact { compact_row(m) } else { list_row(m) })
                .collect::<Vec<_>>());
            if let Some(max) = content_max {
                clip_content(&mut memories, max);
            }
            ok(json!({
                "total": result.total,
                "count": result.memories.len(),
                "offset": result.offset,
                "limit": result.limit,
                "has_more": has_more,
                "memories": memories,
            }))
        }
        Err(StoreError::Invalid(why)) => err(400, why),
        Err(e) => internal_err(e),
    }
}

/// Cut each row's `content` to `max` characters, in place.
fn clip_content(rows: &mut Value, max: usize) {
    let Some(rows) = rows.as_array_mut() else {
        return;
    };
    for row in rows {
        let Some(text) = row.get("content").and_then(Value::as_str) else {
            continue;
        };
        if let Some((end, _)) = text.char_indices().nth(max) {
            row["content"] = Value::String(text[..end].to_string());
        }
    }
}

/// Characters of `content` a `?compact=1` row keeps.
const COMPACT_CHARS: usize = 200;

/// The fields a `?compact=1` row keeps: what a list or feed shows, with a
/// [`COMPACT_CHARS`] snippet of `content` and `metadata.title` only. The
/// rest (full text, provenance, vitality columns) is on
/// `GET /api/memories/{id}`. `content_truncated` and `content_chars` are
/// set when the snippet is shorter than the text.
fn compact_row(memory: &core::models::Memory) -> serde_json::Value {
    let chars = memory.content.chars().count();
    let mut row = json!({
        "id": memory.id,
        "content": memory.content.chars().take(COMPACT_CHARS).collect::<String>(),
        "category": memory.category,
        "memory_type": memory.memory_type,
        "tags": memory.tags,
        "source": memory.source,
        "project": memory.project,
        "created_at": memory.created_at,
        "updated_at": memory.updated_at,
        "remind_at": memory.remind_at,
        "sensitive": memory.sensitive,
    });
    if let Some(title) = memory.metadata.get("title").filter(|t| t.is_string()) {
        row["metadata"] = json!({ "title": title });
    }
    if chars > COMPACT_CHARS {
        row["content_truncated"] = true.into();
        row["content_chars"] = chars.into();
    }
    row
}

/// The most characters of a raw (dialog or skeleton) memory's text a list row
/// carries; the whole text is on `GET /api/memories/{id}`.
const LIST_RAW_CHARS: usize = 600;

/// `memory` as a list row: a raw memory's `content` cut to [`LIST_RAW_CHARS`],
/// with `content_truncated` and `content_chars` saying so, since one dialog
/// can run to 100 KB and a page holds up to 100 rows. Any other row is whole.
fn list_row(memory: &core::models::Memory) -> serde_json::Value {
    let mut row = json!(memory);
    let chars = memory.content.chars().count();
    if !core::db::memories::is_raw_category(&memory.category) || chars <= LIST_RAW_CHARS {
        return row;
    }
    row["content"] = memory
        .content
        .chars()
        .take(LIST_RAW_CHARS)
        .collect::<String>()
        .into();
    row["content_truncated"] = true.into();
    row["content_chars"] = chars.into();
    row
}

/// `queries::add_memory_with`, reused verbatim. Optional `project` and
/// `memory_type` behave as on MCP `remind_me_add`: a blank project is unset,
/// and the kind is validated by the same core check (card #1632). A refused
/// write is a 400.
pub fn api_add(store: &Store<'_>, _wiki: &Wiki, req: &Request, _params: &Params) -> (u16, Body) {
    let body = match json_body(req) {
        Ok(b) => b,
        Err(e) => return e,
    };
    let Some(content) = body.get("content").and_then(Value::as_str).map(str::trim) else {
        return err(400, "'content' is required");
    };
    if content.is_empty() {
        return err(400, "'content' is required");
    }
    let project = match optional_str(&body, "project") {
        Ok(v) => v,
        Err(e) => return e,
    };
    let fields = match optional_str(&body, "memory_type") {
        Ok(memory_type) => StructuredFields {
            memory_type,
            ..Default::default()
        },
        Err(e) => return e,
    };

    let input = MemoryAddInput {
        sensitive: body
            .get("sensitive")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        content: content.to_string(),
        category: body
            .get("category")
            .and_then(Value::as_str)
            .unwrap_or("general")
            .to_string(),
        tags: body
            .get("tags")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
        source: body
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or("manual")
            .to_string(),
        metadata: body.get("metadata").cloned().unwrap_or(json!({})),
        subject: None,
        predicate: None,
        object: None,
        entities: Vec::new(),
        project,
        ..Default::default()
    };
    match queries::add_memory_with(store, input, &fields) {
        Ok(memory) => (
            201,
            Body::Json(serde_json::to_value(memory).unwrap_or(json!({}))),
        ),
        Err(StoreError::Invalid(why)) => err(400, why),
        Err(e) => internal_err(e),
    }
}

/// An optional string field of a JSON body: absent or `null` is `None`, any
/// other non-string is a 400 naming the field.
fn optional_str(body: &Value, key: &str) -> Result<Option<String>, (u16, Body)> {
    match body.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(err(400, format!("'{key}' must be a string"))),
    }
}

/// Paginated FTS search behind `queries::search_paginated`, with an optional
/// `entity:` token extracted from `q` — `FT-04` parity with the structured
/// query syntax the MCP `remind_me_search` tool does not yet implement (a
/// separate, still-open gap; the extraction itself,
/// [`remind_me_core::fts::extract_entity_token`], is written to be shared
/// once that lands, rather than reimplemented a second time here).
///
/// Filters: `category`, `tags`, and the Search screen's chips (#1689, D237):
/// `project` (any case), `written_by` (exact), `memory_type`, and a
/// `since`/`until` window parsed as MCP search parses it. A blank `q` lists
/// the filtered memories newest first; with no filter either it is a 400,
/// as before. A bad chip is a 400 naming it.
pub fn api_search(store: &Store<'_>, _wiki: &Wiki, req: &Request, _params: &Params) -> (u16, Body) {
    let raw_query = req.query_str("q").unwrap_or("").trim();
    let limit = match int_query(req, "limit", 50) {
        Ok(v) => v.clamp(LIST_LIMIT_MIN, LIST_LIMIT_MAX),
        Err(e) => return e,
    };
    let offset = match int_query(req, "offset", 0) {
        Ok(v) => v,
        Err(e) => return e,
    };

    let param = |name: &str| req.query_str(name).map(str::to_string);
    let chips = SearchChips {
        project: param("project"),
        written_by: param("written_by"),
        memory_type: param("memory_type"),
        since: param("since"),
        until: param("until"),
    };
    let category = param("category").filter(|c| !c.trim().is_empty());
    let tags = req.query_list("tags").filter(|t| !t.is_empty());
    if raw_query.is_empty()
        && category.is_none()
        && tags.is_none()
        && chips == SearchChips::default()
    {
        return err(400, "Missing 'q' parameter");
    }
    let chips = match chips.validated() {
        Ok(chips) => chips,
        Err(why) => return err(400, why),
    };

    let (entity, query) = core::fts::extract_entity_token(raw_query);
    let input = SearchPageInput {
        query,
        category,
        tags,
        entity,
        chips,
        limit,
        offset,
    };
    match queries::search_paginated(store, &input) {
        Ok(result) => ok(result),
        Err(StoreError::Invalid(why)) => err(400, why),
        Err(e) => internal_err(e),
    }
}

// ---------------------------------------------------------------------------
// Dialogs (#1651): read-only browse and reader
// ---------------------------------------------------------------------------

/// Whether `?<name>=1|true|yes` opts in.
fn query_flag(req: &Request, name: &str) -> bool {
    req.query_str(name)
        .is_some_and(|v| matches!(v, "1" | "true" | "yes"))
}

/// `?include_sensitive=1|true|yes` opts in, as on `GET /api/memories`.
fn include_sensitive(req: &Request) -> bool {
    query_flag(req, "include_sensitive")
}

/// `core::dialog_browse::list`: dialog rows latest first, a page at a time
/// (exact time order within a window; see that function for the unbounded
/// order),
/// optionally in a `since`/`until` window parsed as search parses it. A bad
/// bound, or a dated listing the dialog store cannot answer, is a 400.
pub fn api_dialogs(
    store: &Store<'_>,
    _wiki: &Wiki,
    req: &Request,
    _params: &Params,
) -> (u16, Body) {
    let limit = match int_query(req, "limit", 50) {
        Ok(v) => v.clamp(LIST_LIMIT_MIN, LIST_LIMIT_MAX),
        Err(e) => return e,
    };
    let offset = match int_query(req, "offset", 0) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let window = match core::dialog_browse::window(req.query_str("since"), req.query_str("until")) {
        Ok(w) => w,
        Err(why) => return err(400, why),
    };
    let ask = core::dialog_browse::ListAsk {
        window,
        limit,
        offset,
        include_sensitive: include_sensitive(req),
    };
    match core::dialog_browse::list(store, &ask) {
        Ok(page) => ok(page),
        Err(StoreError::Invalid(why)) => err(400, why),
        Err(e) => internal_err(e),
    }
}

/// `core::dialog_browse::read`: one capture's visible dialog rows, whole and
/// in order. Visibility is per row, as in the list: a sensitive row (unless
/// `include_sensitive`) or a quarantined one is left out without a trace;
/// 404 when no dialog row of the capture is visible.
pub fn api_dialog(store: &Store<'_>, _wiki: &Wiki, req: &Request, params: &Params) -> (u16, Body) {
    match core::dialog_browse::read(store, &params["capture_id"], include_sensitive(req)) {
        Ok(Some(dialog)) => ok(dialog),
        Ok(None) => err(404, "Not found"),
        Err(e) => internal_err(e),
    }
}

/// `core::decisions_view::view`, the dashboard's Decisions screen (#1692,
/// approved read-only on #764): decisions grouped open, due, contradicted
/// and resolved, with counts. Live decisions only unless
/// `?include_resolved=1`; `?project=` narrows, case-insensitive. Sensitive
/// and quarantined decisions are never listed.
pub fn api_decisions(
    store: &Store<'_>,
    _wiki: &Wiki,
    req: &Request,
    _params: &Params,
) -> (u16, Body) {
    let query = core::decisions_view::ViewQuery {
        project: req
            .query_str("project")
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_string),
        include_resolved: query_flag(req, "include_resolved"),
    };
    match core::decisions_view::view(store, &query) {
        Ok(view) => ok(view),
        Err(e) => internal_err(e),
    }
}

/// `core::questions_view::view`, the dashboard's Questions screen (#1714,
/// D244): questions grouped blocking, open, answered and abandoned, with
/// the decisions that answered them. `?project=` narrows, case-insensitive;
/// `?blocking=y|n` keeps only blocking or non-blocking questions, anything
/// else is a 400. Sensitive and quarantined questions are never listed.
pub fn api_questions(
    store: &Store<'_>,
    _wiki: &Wiki,
    req: &Request,
    _params: &Params,
) -> (u16, Body) {
    let blocking = match req.query_str("blocking").map(str::trim) {
        None | Some("") => None,
        Some("y") => Some(true),
        Some("n") => Some(false),
        Some(other) => return err(400, format!("blocking must be y or n, not {other:?}")),
    };
    let query = core::questions_view::ViewQuery {
        project: req
            .query_str("project")
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_string),
        blocking,
    };
    match core::questions_view::view(store, &query) {
        Ok(view) => ok(view),
        Err(e) => internal_err(e),
    }
}

/// `core::candidates::list_held`, the dashboard's Candidates screen (card
/// #1878, D1192): the decisions and questions a scheduled run found and held
/// back, stated before inferred. Read-only; keeping or dropping is the
/// human-tier CLI. `?project=` narrows, case-insensitive.
pub fn api_candidates(
    store: &Store<'_>,
    _wiki: &Wiki,
    req: &Request,
    _params: &Params,
) -> (u16, Body) {
    let project = req
        .query_str("project")
        .map(|p| p.trim().to_lowercase())
        .filter(|p| !p.is_empty());
    let held = match core::candidates::list_held(store) {
        Ok(held) => held,
        Err(e) => return internal_err(e),
    };
    let held: Vec<_> = held
        .into_iter()
        .filter(|c| {
            project
                .as_deref()
                .is_none_or(|p| c.project.as_deref().is_some_and(|q| q.to_lowercase() == p))
        })
        .collect();
    let stated = held
        .iter()
        .filter(|c| c.basis.as_deref() == Some("stated"))
        .count();
    ok(serde_json::json!({
        "counts": { "stated": stated, "inferred": held.len() - stated },
        "candidates": held,
    }))
}

/// Body of `POST /api/memories/{id}/resolve`.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolveBody {
    outcome: String,
    note: Option<String>,
    superseded_by: Option<String>,
}

/// Body of `POST /api/memories/{id}/review`.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviewBody {
    review: String,
    note: Option<String>,
}

/// `memory`'s version with its links: what `if_version` is checked against.
fn memory_version(store: &Store<'_>, memory: &remind_me_core::Memory) -> String {
    queries::version_of(store, memory)
        .unwrap_or_else(|_| remind_me_core::version::of_memory(memory))
}

/// A resolve or review's result: the memory as it now stands with its
/// version, 404 when no live memory has the id, 400 for what core refuses.
fn written(
    store: &Store<'_>,
    result: Result<Option<remind_me_core::Memory>, StoreError>,
) -> (u16, Body) {
    match result {
        Ok(Some(memory)) => {
            let version = memory_version(store, &memory);
            with_version(memory, version)
        }
        Ok(None) => err(404, "Not found"),
        Err(StoreError::Invalid(why)) => err(400, why),
        Err(e) => internal_err(e),
    }
}

/// `core::resolve::resolve_memory`, as `remind_me_resolve` with `outcome`
/// calls it: close a decision or action item (Nano, 2026-12-06, #1692).
/// `superseded_by` only with outcome `superseded`.
pub fn api_resolve(store: &Store<'_>, _wiki: &Wiki, req: &Request, params: &Params) -> (u16, Body) {
    let body: ResolveBody = match parsed_body(req) {
        Ok(b) => b,
        Err(e) => return e,
    };
    let id = &params["memory_id"];
    let note = body.note.as_deref();
    written(
        store,
        match body.superseded_by.as_deref() {
            Some(by) => {
                core::resolve::resolve_memory_superseded_by(store, id, &body.outcome, note, by)
            }
            None => core::resolve::resolve_memory(store, id, &body.outcome, note),
        },
    )
}

/// `core::review::record_review`, as `remind_me_resolve` with `review` calls
/// it: whether a decision held up. `reverted` also resolves it as reverted
/// (Nano, 2026-12-06, #1692).
pub fn api_review(store: &Store<'_>, _wiki: &Wiki, req: &Request, params: &Params) -> (u16, Body) {
    let body: ReviewBody = match parsed_body(req) {
        Ok(b) => b,
        Err(e) => return e,
    };
    written(
        store,
        core::review::record_review(
            store,
            &params["memory_id"],
            &body.review,
            body.note.as_deref(),
        ),
    )
}

pub fn api_get(store: &Store<'_>, _wiki: &Wiki, _req: &Request, params: &Params) -> (u16, Body) {
    let id = &params["memory_id"];
    match queries::read_memory_by_id(store, id) {
        Ok(Some(memory)) => {
            let version = memory_version(store, &memory);
            with_version(memory, version)
        }
        Ok(None) => err(404, "Not found"),
        Err(e) => internal_err(e),
    }
}

/// `GET /api/memories/{memory_id}/history`: the memory's revisions, newest
/// first, and its entities, topics and references (Mill Board #1691).
/// Read-only, as Nano approved it on #764 (2026-12-04). `limit` defaults to
/// 20 and is capped at `provenance::REVISIONS_MAX`.
pub fn api_history(store: &Store<'_>, _wiki: &Wiki, req: &Request, params: &Params) -> (u16, Body) {
    let limit = match int_query(req, "limit", 20) {
        Ok(v) => v,
        Err(e) => return e,
    };
    match core::provenance::trail(store, &params["memory_id"], limit) {
        Ok(Some(trail)) => ok(trail),
        Ok(None) => err(404, "Not found"),
        Err(e) => internal_err(e),
    }
}

/// The body of `POST /api/memories/{memory_id}/revert`.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RevertBody {
    revision_id: i64,
    #[serde(default)]
    reason: Option<String>,
}

/// `POST /api/memories/{memory_id}/revert`: restore a revision through
/// `history::revert`, the path `remind_me_revert` takes, so a revert keeps
/// its rules (a new revision first, quarantine, dialog rows refused).
/// Approved by Nano for the Item screen (#1691, 2026-12-06). A missing
/// memory or revision is a 404; a revert that changes nothing is a 200
/// with `status: no_change`.
pub fn api_revert(store: &Store<'_>, _wiki: &Wiki, req: &Request, params: &Params) -> (u16, Body) {
    let body: RevertBody = match parsed_body(req) {
        Ok(b) => b,
        Err(e) => return e,
    };
    let id = &params["memory_id"];
    let reason = body.reason.as_deref().filter(|r| !r.trim().is_empty());
    match core::history::revert(store, id, body.revision_id, reason) {
        Ok(core::RevertOutcome::MemoryNotFound) => err(404, "Not found"),
        Ok(core::RevertOutcome::RevisionNotFound) => err(
            404,
            format!("Memory {id} has no revision {}", body.revision_id),
        ),
        Ok(outcome) => ok(outcome),
        Err(StoreError::Invalid(reason)) => err(400, reason),
        Err(e) => internal_err(e),
    }
}

/// The body of `POST /api/memories/{memory_id}/feedback`.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct FeedbackBody {
    signal: vitality::FeedbackSignal,
    #[serde(default)]
    query: Option<String>,
}

/// `POST /api/memories/{memory_id}/feedback`: helpful or unhelpful through
/// `vitality::record_feedback`, the path `remind_me_feedback` takes. With a
/// `query` it counts for similar searches only. Approved by Nano for the
/// Item screen (#1691, 2026-12-06).
pub fn api_feedback(
    store: &Store<'_>,
    _wiki: &Wiki,
    req: &Request,
    params: &Params,
) -> (u16, Body) {
    let body: FeedbackBody = match parsed_body(req) {
        Ok(b) => b,
        Err(e) => return e,
    };
    let id = &params["memory_id"];
    match vitality::record_feedback(store, id, body.signal, body.query.as_deref()) {
        Ok(Some(v)) => ok(json!({ "memory_id": id, "signal": body.signal, "vitality": v })),
        Ok(None) => err(404, "Not found"),
        Err(e) => internal_err(e),
    }
}

/// `queries::update_memory`, reused verbatim.
pub fn api_update(store: &Store<'_>, _wiki: &Wiki, req: &Request, params: &Params) -> (u16, Body) {
    let id = params["memory_id"].clone();
    let body = match json_body(req) {
        Ok(b) => b,
        Err(e) => return e,
    };
    let raw_version = match if_version(&body) {
        Ok(raw) => raw,
        Err(e) => return e,
    };
    let input = MemoryUpdateInput {
        memory_id: id,
        // Deliberately not read from the body: the reference's own
        // `api_update` (`api.py:1047`) handles content/category/source/tags/
        // metadata/sensitive and nothing else, so `clear_superseded` is an
        // MCP-tool affordance there, not an HTTP one. Exposing it here would
        // be a route this crate has and `remind_me` does not.
        clear_superseded: false,
        // The project is an MCP-tool affordance (#592), like `clear_superseded`.
        project: None,
        // Absent means "leave it alone", so a PATCH that does not mention the
        // flag cannot clear it.
        sensitive: body.get("sensitive").and_then(Value::as_bool),
        content: body
            .get("content")
            .and_then(Value::as_str)
            .map(str::to_string),
        category: body
            .get("category")
            .and_then(Value::as_str)
            .map(str::to_string),
        tags: body.get("tags").and_then(Value::as_array).map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        }),
        metadata: body.get("metadata").cloned(),
        if_version: raw_version.map(str::to_string),
    };
    match queries::update_memory(store, &input) {
        Ok(UpdateOutcome::Updated(memory)) => {
            let version = memory_version(store, &memory);
            with_version(*memory, version)
        }
        Ok(UpdateOutcome::NotFound) => err(404, "Not found"),
        Ok(UpdateOutcome::NoFields) => err(400, "No fields to update"),
        Err(StoreError::Conflict { current_version }) => {
            let updated_at = queries::get_memory_by_id(store, &input.memory_id)
                .ok()
                .flatten()
                .map(|m| m.updated_at);
            conflict(
                &current_version,
                updated_at.as_deref(),
                "GET /api/memories/{id}",
            )
        }
        Err(StoreError::Invalid(why)) => err(400, why),
        Err(e) => internal_err(e),
    }
}

/// `queries::delete_memory`, reused verbatim. A hard delete — this crate has
/// no sync layer to tombstone for, matching how `delete_memory` already
/// behaves for the MCP tool.
pub fn api_delete(store: &Store<'_>, _wiki: &Wiki, _req: &Request, params: &Params) -> (u16, Body) {
    let id = &params["memory_id"];
    match queries::delete_memory(store, id) {
        Ok(true) => ok(json!({ "deleted": id })),
        Ok(false) => err(404, "Not found"),
        Err(e) => internal_err(e),
    }
}

// ---------------------------------------------------------------------------
// Bulk operations — HTTP-only; no MCP-tool equivalent
// ---------------------------------------------------------------------------

/// A caller-supplied id list from a JSON body's `ids` field, validated the
/// same way for every bulk route.
fn bulk_ids(body: &Value) -> Result<Vec<String>, (u16, Body)> {
    let Some(ids) = body.get("ids").and_then(Value::as_array) else {
        return Err(err(400, "'ids' must be a non-empty array of memory ids"));
    };
    if ids.is_empty() {
        return Err(err(400, "'ids' must be a non-empty array of memory ids"));
    }
    if ids.len() > BULK_IDS_MAX {
        return Err(err(
            400,
            format!("'ids' exceeds the {}-id limit per request", BULK_IDS_MAX),
        ));
    }
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        match id.as_str().filter(|s| !s.is_empty()) {
            Some(s) => out.push(s.to_string()),
            None => return Err(err(400, "'ids' must be an array of non-empty strings")),
        }
    }
    Ok(out)
}

pub fn api_bulk_delete(
    store: &Store<'_>,
    _wiki: &Wiki,
    req: &Request,
    _params: &Params,
) -> (u16, Body) {
    let body = match json_body(req) {
        Ok(b) => b,
        Err(e) => return e,
    };
    let ids = match bulk_ids(&body) {
        Ok(ids) => ids,
        Err(e) => return e,
    };
    match queries::bulk_delete(store, &ids) {
        Ok(result) => ok(result),
        Err(e) => internal_err(e),
    }
}

pub fn api_bulk_tag(
    store: &Store<'_>,
    _wiki: &Wiki,
    req: &Request,
    _params: &Params,
) -> (u16, Body) {
    let body = match json_body(req) {
        Ok(b) => b,
        Err(e) => return e,
    };
    let ids = match bulk_ids(&body) {
        Ok(ids) => ids,
        Err(e) => return e,
    };
    let Some(tags) = body.get("tags").and_then(Value::as_array) else {
        return err(400, "'tags' must be a non-empty array of non-empty strings");
    };
    if tags.is_empty() {
        return err(400, "'tags' must be a non-empty array of non-empty strings");
    }
    let mut tag_strings = Vec::with_capacity(tags.len());
    for tag in tags {
        match tag.as_str().filter(|s| !s.is_empty()) {
            Some(s) => tag_strings.push(s.to_string()),
            None => return err(400, "'tags' must be a non-empty array of non-empty strings"),
        }
    }
    let mode = match body.get("mode") {
        None | Some(Value::Null) => Default::default(),
        Some(value) => match serde_json::from_value(value.clone()) {
            Ok(mode) => mode,
            Err(_) => return err(400, "'mode' must be one of: add, remove, set"),
        },
    };

    match queries::bulk_tag(
        store,
        &BulkTagInput {
            ids,
            tags: tag_strings,
            mode,
        },
    ) {
        Ok(result) => ok(result),
        Err(e) => internal_err(e),
    }
}

/// `queries::reclassify_memories`, reused verbatim. Capped at
/// [`BULK_IDS_MAX`] rather than the MCP tool's own `RECLASSIFY_BATCH_MAX`
/// (100) — the reference draws this as a distinct, dashboard-facing bound
/// (`_MAX_BULK_IDS`), and this mirrors that rather than reusing the
/// MCP-specific constant for an unrelated surface.
pub fn api_bulk_reclassify(
    store: &Store<'_>,
    _wiki: &Wiki,
    req: &Request,
    _params: &Params,
) -> (u16, Body) {
    let input: ReclassifyInput = match parsed_body(req) {
        Ok(i) => i,
        Err(e) => return e,
    };
    let count = input.classifications.len();
    if count == 0 {
        return err(400, "'classifications' must be a non-empty array");
    }
    if count > BULK_IDS_MAX {
        return err(
            400,
            format!(
                "'classifications' exceeds the {}-entry limit per request",
                BULK_IDS_MAX
            ),
        );
    }
    for c in &input.classifications {
        if c.memory_id.is_empty() || c.memory_type.is_empty() {
            return err(
                400,
                "each classification must be {'memory_id': str, 'memory_type': str}",
            );
        }
    }
    match queries::reclassify_memories(store, &input) {
        Ok(result) => ok(result),
        Err(e) => internal_err(e),
    }
}

// ---------------------------------------------------------------------------
// Entities
// ---------------------------------------------------------------------------

pub fn api_entity(store: &Store<'_>, _wiki: &Wiki, req: &Request, _params: &Params) -> (u16, Body) {
    let name = req.query_str("name").unwrap_or("").trim();
    if name.is_empty() {
        return err(400, "Missing 'name' parameter");
    }
    let limit = match int_query(req, "limit", 20) {
        Ok(v) => v.min(100),
        Err(e) => return e,
    };
    match entity_profile(store, name, limit) {
        Ok(Some(profile)) => ok(profile),
        Ok(None) => err(404, format!("No entity found matching {:?}", name)),
        Err(e) => internal_err(e),
    }
}

/// Projects (ADR-0027). `GET` reads: the listing by default, or one project,
/// its history or the open proposals via `action`. `POST` writes: `confirm`,
/// `reject`, `set`, `revert` or `backfill`, with the body as the arguments.
///
/// Both call `project_tool::call`, the same entry point the MCP tool uses, so
/// the dashboard and a model cannot see different data or different rules.
pub fn api_projects(
    store: &Store<'_>,
    _wiki: &Wiki,
    req: &Request,
    _params: &Params,
) -> (u16, Body) {
    let args = if req.method == "POST" {
        match json_body(req) {
            Ok(body) => body,
            Err(e) => return e,
        }
    } else {
        let mut args = json!({});
        let object = args.as_object_mut().expect("built as an object");
        for key in ["action", "project", "predicate", "key"] {
            if let Some(value) = req.query_str(key) {
                object.insert(key.to_string(), json!(value));
            }
        }
        args
    };
    // A read-only method must not reach a writing action, whatever it asks
    // for: a GET that writes is a CSRF waiting to happen.
    let action = args.get("action").and_then(Value::as_str).unwrap_or("list");
    match action.parse::<remind_me_core::project_tool::Action>() {
        Ok(action) if action.writes() && req.method != "POST" => {
            return err(405, format!("{} requires POST", action.as_str()))
        }
        Ok(_) => {}
        Err(e) => return err(400, e.to_string()),
    }
    match remind_me_core::project_tool::call(store, &args) {
        Ok(payload) => ok(payload),
        Err(StoreError::Conflict { current_version }) => {
            conflict(&current_version, None, "GET /api/projects?action=get")
        }
        Err(remind_me_core::db::StoreError::Invalid(why)) => err(400, why),
        Err(remind_me_core::db::StoreError::NotFound) => err(404, "Not found"),
        Err(e) => internal_err(e),
    }
}

pub fn api_entities(
    store: &Store<'_>,
    _wiki: &Wiki,
    req: &Request,
    _params: &Params,
) -> (u16, Body) {
    let limit = match int_query(req, "limit", 50) {
        Ok(v) => v.min(200),
        Err(e) => return e,
    };
    let offset = match int_query(req, "offset", 0) {
        Ok(v) => v,
        Err(e) => return e,
    };
    match list_entities(store, limit, offset) {
        Ok(page) => ok(page),
        Err(e) => internal_err(e),
    }
}

/// One zoom step of the topic graph: the topics under `parent` (the top
/// level when absent or `root`), with member counts. `include_retired=true`
/// keeps retired topics. Read-only; the tree changes through the CLI.
pub fn api_topics(store: &Store<'_>, _wiki: &Wiki, req: &Request, _params: &Params) -> (u16, Body) {
    let include_retired = req.query_str("include_retired") == Some("true");
    match remind_me_core::topic_curate::level(store, req.query_str("parent"), include_retired) {
        Ok(level) => ok(level),
        Err(e) if e.contains("is not a valid topic") || e.contains("topic label") => err(404, e),
        Err(e) => internal_err(e),
    }
}

/// `POST /api/admin/{verb}`: one of the MCP admin group's tools (card #1696).
/// The admin key scope is checked before this runs (`check_auth`). Answers
/// `{verb, ok: true, result}`, `result` being the JSON the MCP tool returns.
/// An `api-key` issue's plaintext is in that body and nowhere else.
pub fn api_admin(store: &Store<'_>, _wiki: &Wiki, req: &Request, params: &Params) -> (u16, Body) {
    use core::admin_verbs::{AdminError, AdminVerb, KeyAction};
    let name = params.get("verb").map(String::as_str).unwrap_or_default();
    let args = if req.body.iter().all(u8::is_ascii_whitespace) {
        Value::Null
    } else {
        match json_body(req) {
            Ok(v) => v,
            Err(e) => return e,
        }
    };
    let verb = match AdminVerb::parse(name, &args) {
        Ok(v) => v,
        Err(e) => return admin_err(e),
    };
    // Admin keys are minted on the host only (`rusty-remind-me admin
    // api-key`), never over HTTP.
    if let AdminVerb::ApiKey(KeyAction::Issue { scope, .. }) = &verb {
        if *scope == core::api_keys::Scope::Admin {
            return admin_err(AdminError::Invalid(
                "an admin key is issued only on the host: rusty-remind-me admin api-key".into(),
            ));
        }
    }
    match core::admin_verbs::run(store, &verb) {
        Ok(result) => ok(json!({ "verb": name, "ok": true, "result": result })),
        Err(e) => admin_err(e),
    }
}

fn admin_err(e: core::admin_verbs::AdminError) -> (u16, Body) {
    use core::admin_verbs::AdminError;
    match e {
        AdminError::Invalid(m) => err(400, m),
        AdminError::UnknownVerb(m) | AdminError::NotFound(m) => err(404, m),
        AdminError::Failed(m) => internal_err(m),
    }
}

/// The filters the two Explore reads share: `project`, `category`, `source`,
/// and a `since`/`until` window parsed as search parses it.
fn member_filter(req: &Request) -> Result<core::graph_view::MemberFilter, (u16, Body)> {
    let text = |name: &str| {
        req.query_str(name)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    let window = core::dialog_browse::window(req.query_str("since"), req.query_str("until"))
        .map_err(|why| err(400, why))?;
    Ok(core::graph_view::MemberFilter {
        project: text("project"),
        category: text("category"),
        source: text("source"),
        window,
    })
}

fn graph_err(e: core::graph_view::GraphError) -> (u16, Body) {
    use core::graph_view::GraphError;
    match e {
        GraphError::Invalid(why) => err(400, why),
        GraphError::UnknownFocus(why) => err(404, why),
        GraphError::Store(why) => err(500, why),
    }
}

/// `core::graph_view::topic_members`: one page of a topic's memories, newest
/// first. `topic` is required; `below=true` adds the topics under it;
/// `limit` (default 50, at most 200) and `offset` page; [`member_filter`]
/// narrows. Unknown topic: 404 (#1315, D223).
pub fn api_topic_members(
    store: &Store<'_>,
    _wiki: &Wiki,
    req: &Request,
    _params: &Params,
) -> (u16, Body) {
    let Some(topic) = req.query_str("topic").filter(|t| !t.trim().is_empty()) else {
        return err(400, "Missing 'topic' parameter");
    };
    let limit = match int_query(req, "limit", 50) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let offset = match int_query(req, "offset", 0) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let filter = match member_filter(req) {
        Ok(f) => f,
        Err(e) => return e,
    };
    let below = req.query_str("below") == Some("true");
    match core::graph_view::topic_members(store, topic, below, &filter, limit, offset) {
        Ok(page) => ok(page),
        Err(e) => graph_err(e),
    }
}

/// `core::graph_view::focus_graph`: the capped neighbourhood of one focus
/// node for the Explore view. `kind` is `root` (default), `topic`, `entity`
/// or `memory`, with `id` for all but `root`; `depth` 1-2 (default 1) and
/// `cap` 1-500 nodes (default 100) are clamped; [`member_filter`] narrows the
/// memory nodes. Unknown focus: 404 (#1315, D223).
pub fn api_graph(store: &Store<'_>, _wiki: &Wiki, req: &Request, _params: &Params) -> (u16, Body) {
    let focus = match core::graph_view::Focus::parse(req.query_str("kind"), req.query_str("id")) {
        Ok(f) => f,
        Err(e) => return graph_err(e),
    };
    let depth = match int_query(req, "depth", 1) {
        Ok(v) => u32::try_from(v).unwrap_or(u32::MAX),
        Err(e) => return e,
    };
    let cap = match int_query(req, "cap", core::graph_view::GRAPH_CAP_DEFAULT) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let filter = match member_filter(req) {
        Ok(f) => f,
        Err(e) => return e,
    };
    match core::graph_view::focus_graph(store, &focus, depth, cap, &filter) {
        Ok(graph) => ok(graph),
        Err(e) => graph_err(e),
    }
}

/// `entity::traverse_from_name`, shared with `remind_me_entity_traverse` —
/// the reference explicitly notes its own traversal helper is shared the
/// same way, and this crate has had one function for both since #16.
pub fn api_entity_traverse(
    store: &Store<'_>,
    _wiki: &Wiki,
    req: &Request,
    _params: &Params,
) -> (u16, Body) {
    let name = req.query_str("name").unwrap_or("").trim();
    if name.is_empty() {
        return err(400, "Missing 'name' parameter");
    }
    let hops = match int_query(req, "hops", 1) {
        Ok(v) => v.clamp(1, 3) as u32,
        Err(e) => return e,
    };
    let cap = match int_query(req, "cap", 20) {
        Ok(v) => v.min(100),
        Err(e) => return e,
    };
    let relation = req.query_str("relation").map(str::to_string);

    let input = EntityTraverseInput {
        name: name.to_string(),
        hops,
        relation,
        cap,
    };
    match traverse_from_name(store, &input) {
        Ok(result) if !result.found => err(404, result.message.unwrap_or_default()),
        Ok(result) => ok(result),
        Err(e) => internal_err(e),
    }
}

// ---------------------------------------------------------------------------
// Import / export
// ---------------------------------------------------------------------------

/// Import a file or directory, sharing containment (`SE-02`) and parsing with
/// the MCP import tools rather than duplicating either: this resolves and
/// probes the path only to decide which of [`importer::import_chat`] /
/// [`importer::import_directory`] to call, and both of those run the real,
/// authoritative containment check themselves before touching anything.
pub fn api_import(store: &Store<'_>, _wiki: &Wiki, req: &Request, _params: &Params) -> (u16, Body) {
    let chat_input: ChatImportInput = match parsed_body(req) {
        Ok(i) => i,
        Err(e) => return e,
    };
    let file_path = chat_input.file_path.trim();
    if file_path.is_empty() {
        return err(400, "'file_path' is required");
    }

    let resolved = import_paths::resolve_lexically(Path::new(file_path));
    if !import_paths::is_contained(&resolved, &import_paths::import_roots()) {
        return err(400, ImportPathError::OutsideRoots(resolved).to_string());
    }
    if !resolved.exists() {
        return err(400, ImportPathError::NotFound(resolved).to_string());
    }

    if resolved.is_dir() {
        let dir_input = BulkImportDirInput {
            directory: chat_input.file_path,
            category: chat_input.category,
            tags: chat_input.tags,
            extract_mode: chat_input.extract_mode,
            max_length: chat_input.max_length,
            recursive: true,
            kind: chat_input.kind,
        };
        match importer::import_directory(store, &dir_input) {
            Ok(summary) => ok(summary),
            Err(e) => internal_err(e),
        }
    } else {
        match importer::import_chat(store, &chat_input) {
            Ok(outcome) => ok(outcome),
            Err(e) => internal_err(e),
        }
    }
}

/// Export memories, optionally with the entity graph, inline or to a file.
///
/// Without `file_path`, this bypasses [`export::export_memories`] and calls
/// [`export::collect_export_records`] / [`export::render_export`] directly —
/// matching the reference exactly, which does the same for the same reason:
/// the inline case returns the export's own bytes as the response body, not
/// a JSON-wrapped summary.
pub fn api_export(store: &Store<'_>, _wiki: &Wiki, req: &Request, _params: &Params) -> (u16, Body) {
    let format = match req.query_str("format").unwrap_or("json") {
        "json" => ExportFormat::Json,
        "jsonl" => ExportFormat::Jsonl,
        other => {
            return err(
                400,
                format!("Invalid format {:?}: use 'json' or 'jsonl'", other),
            )
        }
    };
    let category = req.query_str("category").map(str::to_string);
    let tags = req.query_list("tags");
    let file_path = req.query_str("file_path").map(str::to_string);
    let include_graph = req.query_bool_default_true("include_graph");
    // Unlike `clear_superseded` on the update route, the reference *does*
    // expose this one over HTTP (`api.py:1383`, "default false —
    // soft-deleted/superseded"), so it is a query parameter here too.
    let include_deleted = req.query_bool_default_false("include_deleted");

    let input = ExportInput {
        format,
        category,
        tags,
        file_path: file_path.clone(),
        include_graph,
        include_deleted,
        ..Default::default()
    };

    if file_path.is_some() {
        match export::export_memories(store, &input) {
            Ok(result) => ok(result),
            Err(e) => err(400, e.to_string()),
        }
    } else {
        match export::collect_export_records(store, &input) {
            Ok(records) => {
                let payload = export::render_export(&records, format);
                let content_type = match format {
                    ExportFormat::Json => "application/json",
                    ExportFormat::Jsonl => "application/x-ndjson",
                };
                (
                    200,
                    Body::Raw {
                        content_type,
                        payload,
                    },
                )
            }
            Err(e) => internal_err(e),
        }
    }
}

// ---------------------------------------------------------------------------
// Wiki — read paths (FT-08); write paths added below
// ---------------------------------------------------------------------------
//
// The wiki tools are LLM-curated by design (see `wiki_fs::DEFAULT_SCHEMA`,
// seeded as the vault's `schema.md` on first read: "Distil, do not paste",
// "Revise in place"): Claude writes and browses it, and these read routes
// exist so a human owner can *see* it outside the MCP tools.
//
// The write paths that follow are a deliberate reversal of this section's
// original "there is deliberately no POST/PUT/DELETE here", not an oversight
// of it, and the reasoning is worth stating because the old note was right on
// its own terms. "LLM-curated" describes who does the *synthesis*, and that has
// not changed: `Wiki::compile` still returns a brief for a model to act on, and
// nothing here writes a page's prose on its own. What the read-only posture
// also did, though, was leave the owner of the vault unable to fix a typo, kill
// a page a compile pass got wrong, or write a page by hand without opening an
// MCP client — an editorial veto they plainly should have over their own notes.
// So the routes below hand over the mechanical operations (write, delete,
// advance the watermark) and leave the judgment where it was.
//
// Containment is structural rather than checked here: every path is
// `wiki_root/{slug}.md` where the slug comes from `wiki_import::slugify`, which
// keeps ASCII alphanumerics, turns everything else into `-`, and falls back to
// `page` when nothing survives. A title cannot therefore contain a separator, a
// `..`, a leading dot, or an extension, whatever a caller sends. Core refuses
// the reserved `index`/`log`/`schema` slugs on top of that, since those are
// generated and a hand-written `index.md` would put the index permanently at
// odds with the pages it claims to list.

pub fn api_wiki_pages(
    store: &Store<'_>,
    wiki: &Wiki,
    _req: &Request,
    _params: &Params,
) -> (u16, Body) {
    match wiki.list_pages(store) {
        Ok(pages) => ok(json!({ "count": pages.len(), "pages": pages })),
        Err(e) => internal_err(e),
    }
}

/// Start, drop or count the compile's recent lane:
/// `{"since": "YYYY-MM-DD"|"none", "dry_run": bool}`.
pub fn api_wiki_compile_since(
    store: &Store<'_>,
    _wiki: &Wiki,
    req: &Request,
    _params: &Params,
) -> (u16, Body) {
    let body = match json_body(req) {
        Ok(b) => b,
        Err(e) => return e,
    };
    let Some(since) = body.get("since").and_then(Value::as_str) else {
        return err(400, "'since' must be YYYY-MM-DD or none");
    };
    let result = remind_me_core::wiki_lane::dry_run_of(body.get("dry_run"))
        .and_then(|dry_run| remind_me_core::wiki_lane::set_since(store, since, dry_run));
    match result {
        Ok(queue) => ok(json!(queue)),
        Err(e @ StoreError::Invalid(_)) => err(400, e.to_string()),
        Err(e) => internal_err(e),
    }
}

/// Compile log entries `GET /api/wiki/compile/log` returns.
const COMPILE_LOG_LINES: usize = 8;

/// What the latest automatic compiles did, running or not.
pub fn api_wiki_compile_log(
    _store: &Store<'_>,
    wiki: &Wiki,
    _req: &Request,
    _params: &Params,
) -> (u16, Body) {
    match wiki.compile_log(COMPILE_LOG_LINES) {
        Ok(entries) => ok(json!({ "entries": entries })),
        Err(e) => internal_err(e),
    }
}

pub fn api_wiki_status(
    store: &Store<'_>,
    wiki: &Wiki,
    _req: &Request,
    _params: &Params,
) -> (u16, Body) {
    let pages = match wiki.list_pages(store) {
        Ok(pages) => pages.len(),
        Err(e) => return internal_err(e),
    };
    match remind_me_core::wiki_lane::queue(store) {
        Ok(queue) => ok(json!({
            "pages": pages,
            "pending_compile": queue.total(),
            "since": queue.since,
            "recent": queue.recent,
            "backlog": queue.backlog,
        })),
        Err(e) => internal_err(e),
    }
}

pub fn api_wiki_search(
    store: &Store<'_>,
    wiki: &Wiki,
    req: &Request,
    _params: &Params,
) -> (u16, Body) {
    let query = req.query_str("q").unwrap_or("").trim();
    if query.is_empty() {
        return err(400, "Missing 'q' parameter");
    }
    let limit = match int_query(
        req,
        "limit",
        remind_me_core::wiki::WIKI_SEARCH_LIMIT_DEFAULT,
    ) {
        Ok(v) => v.clamp(
            remind_me_core::wiki::WIKI_SEARCH_LIMIT_MIN,
            remind_me_core::wiki::WIKI_SEARCH_LIMIT_MAX,
        ),
        Err(e) => return e,
    };
    match wiki.search_pages(store, query, limit) {
        Ok(results) => ok(json!({ "count": results.len(), "results": results })),
        Err(e) => internal_err(e),
    }
}

pub fn api_wiki_load(
    store: &Store<'_>,
    wiki: &Wiki,
    req: &Request,
    _params: &Params,
) -> (u16, Body) {
    let token_budget = match int_query(req, "token_budget", 0) {
        Ok(v) => v,
        Err(e) => return e,
    };
    let include_index = req.query_bool_default_true("include_index");
    match wiki.load(store, token_budget, include_index) {
        Ok(loaded) => ok(loaded),
        Err(e) => internal_err(e),
    }
}

pub fn api_wiki_page(
    store: &Store<'_>,
    wiki: &Wiki,
    _req: &Request,
    params: &Params,
) -> (u16, Body) {
    let slug = &params["slug"];
    match wiki.read_page(store, slug) {
        Ok(Some(page)) => {
            let version = remind_me_core::version::of_text(&page.content);
            with_version(page, version)
        }
        Ok(None) => err(404, format!("Wiki page not found: {:?}", slug)),
        Err(e) => internal_err(e),
    }
}

// ---------------------------------------------------------------------------
// Wiki — write paths
// ---------------------------------------------------------------------------

/// Longest accepted page title and body.
///
/// Core enforces neither: `Wiki::write_page` will write whatever it is handed.
/// These are `remind_me_wiki_write`'s own JSON-schema bounds (`maxLength` 200
/// and 100000), applied here so the two surfaces accept the same thing. A
/// bound that exists only on the tool would mean the same page could be
/// written over HTTP and then rejected as too long over MCP.
const WIKI_TITLE_MAX: usize = 200;
const WIKI_CONTENT_MAX: usize = 100_000;
/// `remind_me_wiki_write`'s `log_note` bound, applied for the same reason.
const WIKI_LOG_NOTE_MAX: usize = 500;

/// `Wiki::write_page`, shared with `remind_me_wiki_write` — create a page or
/// replace an existing one's body wholesale.
///
/// Title-addressed rather than slug-addressed, mirroring the tool exactly: the
/// slug *is* `slugify(title)`, so a caller-supplied slug disagreeing with the
/// title would name a file the index could not find. That also means retitling
/// a page writes a new one and leaves the old behind, which is core's existing
/// behaviour for the tool and not something this route invents a rename for.
///
/// 200 rather than 201 even when a page is created: the same request updates in
/// place when the slug already exists, so the status cannot promise creation.
/// The `created` flag in the body says which happened.
pub fn api_wiki_write(
    store: &Store<'_>,
    wiki: &Wiki,
    req: &Request,
    _params: &Params,
) -> (u16, Body) {
    let body = match json_body(req) {
        Ok(b) => b,
        Err(e) => return e,
    };
    let title = body
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let content = body.get("content").and_then(Value::as_str).unwrap_or("");
    if title.is_empty() {
        return err(400, "'title' is required");
    }
    if content.trim().is_empty() {
        return err(400, "'content' is required");
    }
    if title.chars().count() > WIKI_TITLE_MAX {
        return err(
            400,
            format!("'title' exceeds the {}-character limit", WIKI_TITLE_MAX),
        );
    }
    if content.chars().count() > WIKI_CONTENT_MAX {
        return err(
            400,
            format!("'content' exceeds the {}-character limit", WIKI_CONTENT_MAX),
        );
    }
    let log_note = body
        .get("log_note")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty());
    if log_note.is_some_and(|n| n.chars().count() > WIKI_LOG_NOTE_MAX) {
        return err(
            400,
            format!(
                "'log_note' exceeds the {}-character limit",
                WIKI_LOG_NOTE_MAX
            ),
        );
    }

    let raw_version = match if_version(&body) {
        Ok(raw) => raw,
        Err(e) => return e,
    };
    let expect = match remind_me_core::version::Expect::parse(raw_version, true) {
        Ok(expect) => expect,
        Err(e) => return err(400, e.to_string()),
    };
    match wiki.write_page_if(store, title, content, log_note, expect.as_ref()) {
        Ok(Ok(outcome)) => ok(outcome),
        Err(StoreError::Conflict { current_version }) => {
            let updated_at = remind_me_core::wiki::get_wiki_page(
                store,
                &remind_me_core::wiki_import::slugify(title),
            )
            .ok()
            .flatten()
            .map(|p| p.updated_at);
            conflict(
                &current_version,
                updated_at.as_deref(),
                "GET /api/wiki/{slug}",
            )
        }
        // 403, not 400: the request is well-formed and the page is real, it is
        // simply not the caller's to write. `index`/`log`/`schema` are
        // regenerated from the pages themselves.
        Ok(Err(_)) => err(
            403,
            format!(
                "{:?} is a reserved system page and cannot be written directly",
                title
            ),
        ),
        Err(e) => internal_err(e),
    }
}

/// `Wiki::delete_page`, shared with `remind_me_wiki_delete` — removes the file,
/// its index rows and its outbound links, then regenerates `index.md`.
///
/// A hard delete of a file on disk with no undo, which is why the dashboard
/// puts a confirmation in front of it. Addressed by title *or* slug, since
/// `slugify` is idempotent over a slug.
pub fn api_wiki_delete(
    store: &Store<'_>,
    wiki: &Wiki,
    _req: &Request,
    params: &Params,
) -> (u16, Body) {
    let slug = &params["slug"];
    match wiki.delete_page(store, slug) {
        Ok(core::WikiDeleteOutcome::Deleted) => ok(json!({ "deleted": slug })),
        Ok(core::WikiDeleteOutcome::NotFound) => {
            err(404, format!("Wiki page not found: {:?}", slug))
        }
        Ok(core::WikiDeleteOutcome::Reserved) => err(
            403,
            format!("{:?} is a reserved system page and cannot be deleted", slug),
        ),
        Err(e) => internal_err(e),
    }
}

/// `Wiki::compile`, shared with `remind_me_wiki_compile` — the two-phase
/// synthesis driver.
///
/// Phase one (`mark_integrated` absent or false) returns a **brief**: the raw
/// memories created since the watermark, the current page index and the
/// maintainer schema, assembled into a prompt. It advances nothing, so it is
/// safe to call repeatedly. Phase two (`mark_integrated: true`) moves the
/// watermark past the batch that was surfaced: exactly to the brief's
/// `through` when given, otherwise past a recomputed batch.
///
/// Worth being plain about what this route can and cannot do: the brief is
/// written for a model to act on, and this server has none. The dashboard
/// therefore shows the pending sources and offers the brief for copying into a
/// Claude session, rather than pretending a browser can synthesise the pages
/// itself. The mechanical half — seeing what is pending, and marking a batch
/// integrated once it has been written up — is genuinely usable from a browser,
/// and that is the half this exposes.
///
/// A `POST` even for phase one, which only reads: phase two mutates, both
/// phases take a JSON body, and splitting one tool across two methods by an
/// argument's value would be a shape a caller has to learn rather than read.
/// The cost is that the brief needs the API key on a server that has one set,
/// which is the correct side to err on for something that quotes raw memory
/// content back.
pub fn api_wiki_compile(
    store: &Store<'_>,
    wiki: &Wiki,
    req: &Request,
    _params: &Params,
) -> (u16, Body) {
    // An absent body means "brief me with the defaults", which is the common
    // call -- so an empty body is not a 400 the way a malformed one is.
    let body = if req.body.is_empty() {
        json!({})
    } else {
        match json_body(req) {
            Ok(b) => b,
            Err(e) => return e,
        }
    };
    let limit = match body.get("limit") {
        None | Some(Value::Null) => 20,
        Some(value) => match value.as_u64() {
            Some(n) => (n as usize).clamp(1, 100),
            None => return err(400, "'limit' must be a number between 1 and 100"),
        },
    };
    let mark_integrated = match body.get("mark_integrated") {
        None | Some(Value::Null) => false,
        Some(value) => match value.as_bool() {
            Some(b) => b,
            None => return err(400, "'mark_integrated' must be a boolean"),
        },
    };

    let through = match body.get("through") {
        None | Some(Value::Null) => None,
        Some(value) => match value.as_str() {
            Some(t) => Some(t),
            None => return err(400, "'through' must be a string"),
        },
    };

    match wiki.compile(store, limit, mark_integrated, through) {
        Ok(outcome) => ok(outcome),
        Err(StoreError::Invalid(why)) => err(400, why),
        Err(e) => internal_err(e),
    }
}

/// `Wiki::read_schema` — the maintainer schema the compile brief embeds.
///
/// Read-only, and its own route rather than a field on `/api/wiki/status`: it
/// is the document that says how pages are supposed to be written, so an
/// editor wants it next to the editor, not buried in a status payload.
pub fn api_wiki_schema(
    _conn: &Store<'_>,
    wiki: &Wiki,
    _req: &Request,
    _params: &Params,
) -> (u16, Body) {
    match wiki.read_schema() {
        Ok(schema) => ok(json!({ "schema": schema })),
        Err(e) => internal_err(e),
    }
}

// ---------------------------------------------------------------------------
// Reminders, digest, status, saved searches — the MCP tools a human can now
// also run from the dashboard
// ---------------------------------------------------------------------------
//
// Every handler below defers to the same `remind_me_core` function its MCP
// tool calls, so a reminder set from the dashboard and one set by Claude go
// through identical validation and write the same row. Nothing here reproduces
// the tools' logic — the only things that differ are how input arrives (query
// string / JSON body instead of a tool-call argument object) and how failure
// is reported (an HTTP status instead of `isError`).
//
// Read routes here sit behind the `/api/` prefix's usual posture: open when
// `REMIND_ME_API_KEY` is unset, gated once it is set. `/api/status` is the one
// worth naming explicitly — it reports the database and backup paths, the
// schema version and subsystem state, which is operational shape rather than
// memory content, and the same class of thing `/api/stats` already publishes
// via `db_path`.

/// `reminders::list_reminders`, shared with `remind_me_list_reminders` and
/// with the ICS feed — one query, so the dashboard, the calendar feed and the
/// tool cannot disagree about what is overdue.
///
/// `when` is `upcoming` (default), `overdue`, or `all`. An unrecognised value
/// is refused rather than silently defaulted: a typo'd window that quietly
/// answered "upcoming" would read as "no overdue reminders".
pub fn api_reminders(
    store: &Store<'_>,
    _wiki: &Wiki,
    req: &Request,
    _params: &Params,
) -> (u16, Body) {
    let when = match req.query_str("when").unwrap_or("upcoming") {
        "upcoming" => ReminderWindow::Upcoming,
        "overdue" => ReminderWindow::Overdue,
        "all" => ReminderWindow::All,
        other => {
            return err(
                400,
                format!(
                    "Invalid window {:?}: use 'upcoming', 'overdue' or 'all'",
                    other
                ),
            )
        }
    };
    let limit = match int_query(req, "limit", 20) {
        Ok(v) => (v as i64).clamp(REMINDER_LIMIT_MIN, REMINDER_LIMIT_MAX),
        Err(e) => return e,
    };
    match remind_me_core::reminders::list_reminders(store, when, limit) {
        Ok(memories) => ok(json!({
            "count": memories.len(),
            "memories": memories,
        })),
        Err(e) => internal_err(e),
    }
}

/// `reminders::set_reminder`, reused verbatim — set a reminder on a memory, or
/// clear one by omitting `remind_at` (or sending it as `null`, or as an empty
/// string, which is what a cleared form field sends).
///
/// The outcomes core reports are mapped onto the statuses that mean the same
/// thing over HTTP, rather than answering 200 with an `outcome` field a caller
/// has to read to notice nothing happened: a missing memory is 404, and a
/// timestamp that is unparseable or already past is 400. The body still
/// carries the full `SetReminderOutcome`, so the reason survives.
pub fn api_set_reminder(
    store: &Store<'_>,
    _wiki: &Wiki,
    req: &Request,
    _params: &Params,
) -> (u16, Body) {
    let input: SetReminderInput = match parsed_body(req) {
        Ok(i) => i,
        Err(_) => return err(400, "'memory_id' is required"),
    };
    if input.memory_id.trim().is_empty() {
        return err(400, "'memory_id' is required");
    }
    match remind_me_core::reminders::set_reminder(
        store,
        &input.memory_id,
        input.remind_at.as_deref(),
    ) {
        Ok(outcome) => {
            let status = match outcome {
                SetReminderOutcome::NotFound { .. } => 404,
                SetReminderOutcome::Rejected { .. } => 400,
                SetReminderOutcome::Set { .. } | SetReminderOutcome::Cleared { .. } => 200,
            };
            (
                status,
                Body::Json(serde_json::to_value(outcome).unwrap_or(json!({}))),
            )
        }
        Err(e) => internal_err(e),
    }
}

/// `digest::build_digest`, shared with `remind_me_digest` — recent memories,
/// vitality, reminders on both sides of now, and decisions due for review in
/// one payload.
///
/// Sensitive memories are excluded by the core function with no override, and
/// this route deliberately adds none: a digest is the ambient surface that
/// flag exists to keep things off, and a dashboard panel is more ambient than
/// a tool call, not less.
pub fn api_digest(store: &Store<'_>, _wiki: &Wiki, req: &Request, _params: &Params) -> (u16, Body) {
    let since_days = match int_query(req, "since_days", digest::DEFAULT_SINCE_DAYS as usize) {
        Ok(v) => (v as i64).clamp(digest::DIGEST_SINCE_DAYS_MIN, digest::DIGEST_SINCE_DAYS_MAX),
        Err(e) => return e,
    };
    match digest::build_digest(store, since_days) {
        Ok(data) => ok(data),
        Err(e) => internal_err(e),
    }
}

/// `context_brief::build` in project mode, shared with `remind_me_brief`.
/// `?project=` (required), `?since=`, `?token_budget=`. An unknown project is
/// a 404 carrying `suggestions`.
pub fn api_brief(store: &Store<'_>, _wiki: &Wiki, req: &Request, _params: &Params) -> (u16, Body) {
    let Some(project) = req
        .query_str("project")
        .map(str::trim)
        .filter(|p| !p.is_empty())
    else {
        return err(400, "Missing 'project' parameter");
    };
    let budget = match int_query(req, "token_budget", context_brief::DEFAULT_TOKEN_BUDGET) {
        Ok(v) => v,
        Err(e) => return e,
    };
    if let Err(e) = context_brief::check_token_budget(budget) {
        return err(400, e.to_string());
    }
    let request = context_brief::ContextRequest {
        mode: context_brief::Mode::Project,
        project: Some(project),
        since: req.query_str("since"),
        budget,
        ..Default::default()
    };
    match context_brief::build(store, &request) {
        Ok(context_brief::Outcome::Brief(brief)) => ok(brief),
        Ok(context_brief::Outcome::UnknownProject { name, suggestions }) => (
            404,
            Body::Json(json!({
                "error": context_brief::unknown_project_message(&name, &suggestions),
                "suggestions": suggestions,
            })),
        ),
        Err(StoreError::Invalid(message)) => err(400, message),
        Err(e) => internal_err(e),
    }
}

/// `status::server_status`, shared with `remind_me_server_status` — the build
/// actually serving the request, where the database lives, schema currency,
/// backup state, and which subsystems are running.
///
/// One field is overridden, the same way the MCP tool overrides several of
/// its own: core reports `dashboard` as not-implemented because *it* has no
/// way to see across processes to the `rusty-remind-me api` daemon. From
/// inside that daemon the question does not arise — the process answering
/// this request is the dashboard — so answering "not implemented" here would
/// be a report contradicted by the fact that it was delivered.
///
/// Deliberately *not* by reusing `pid::dashboard_status`, which the MCP tool
/// uses for the genuinely cross-process case: that probes the recorded URL
/// over HTTP, and this server answers one connection at a time. A request to
/// itself could not be accepted until the request making it had finished, so
/// the probe would block until it timed out. The MCP tool is a different
/// process and has no such problem.
pub fn api_status(
    store: &Store<'_>,
    _wiki: &Wiki,
    _req: &Request,
    _params: &Params,
) -> (u16, Body) {
    match remind_me_core::status::server_status(store) {
        Ok(status) => {
            let mut report = serde_json::to_value(&status).unwrap_or(json!({}));
            report["dashboard"] =
                serde_json::to_value(SubsystemStatus::Active).unwrap_or(json!({}));
            ok(report)
        }
        Err(e) => internal_err(e),
    }
}

/// `saved_searches::list_saved_searches`, reused verbatim.
pub fn api_saved_searches(
    store: &Store<'_>,
    _wiki: &Wiki,
    _req: &Request,
    _params: &Params,
) -> (u16, Body) {
    match saved_searches::list_saved_searches(store) {
        Ok(searches) => ok(json!({ "count": searches.len(), "saved_searches": searches })),
        Err(e) => internal_err(e),
    }
}

/// `saved_searches::save_search`, reused verbatim — create, or update in place
/// when the name already exists, which is how core defines re-saving a name.
///
/// Answers 200 rather than 201 for that reason: this route cannot tell a
/// caller it created something when the same request may well have updated a
/// row that was already there.
pub fn api_save_search(
    store: &Store<'_>,
    _wiki: &Wiki,
    req: &Request,
    _params: &Params,
) -> (u16, Body) {
    let input: SaveSearchInput = match parsed_body(req) {
        Ok(i) => i,
        Err(_) => return err(400, "'name' and 'query' are required"),
    };
    if input.name.trim().is_empty() || input.query.trim().is_empty() {
        return err(400, "'name' and 'query' are required");
    }
    match saved_searches::save_search(store, &input) {
        Ok(saved) => ok(saved),
        Err(StoreError::Invalid(why)) => err(400, why),
        Err(e) => internal_err(e),
    }
}

/// `saved_searches::run_saved_search`, reused verbatim.
///
/// A `GET`: running a saved search only reads, so it stays available on an
/// unauthenticated server exactly as `/api/memories/search` does — the stored
/// query is a shorthand for that same search, and gating one but not the other
/// would be a distinction without a difference.
pub fn api_run_saved_search(
    store: &Store<'_>,
    _wiki: &Wiki,
    _req: &Request,
    params: &Params,
) -> (u16, Body) {
    let name = &params["name"];
    match saved_searches::get_saved_search(store, name) {
        Ok(Some(saved)) => match saved_searches::run_saved_search(store, &saved) {
            Ok(results) => ok(json!({
                "name": saved.name,
                "query": saved.query,
                "count": results.len(),
                "results": results,
            })),
            Err(e) => internal_err(e),
        },
        Ok(None) => err(404, format!("Saved search {:?} not found", name)),
        Err(e) => internal_err(e),
    }
}

/// `saved_searches::delete_saved_search`, reused verbatim — the stored search
/// and the seen-memory rows its watch tracking accumulated.
pub fn api_delete_saved_search(
    store: &Store<'_>,
    _wiki: &Wiki,
    _req: &Request,
    params: &Params,
) -> (u16, Body) {
    let name = &params["name"];
    match saved_searches::delete_saved_search(store, name) {
        Ok(true) => ok(json!({ "deleted": name })),
        Ok(false) => err(404, format!("Saved search {:?} not found", name)),
        Err(e) => internal_err(e),
    }
}

// ---------------------------------------------------------------------------
// The route table
// ---------------------------------------------------------------------------
//
// Order matters: routes are matched top-to-bottom, first-match-wins. Literal
// paths that could otherwise be swallowed by a `{param}` sibling — `/search`,
// `/bulk/*`, `/status`, `/load` — are listed before the templated route they
// would collide with, mirroring the reference's own Starlette registration
// order and for the same reason.
pub const ROUTES: &[Route] = &[
    Route {
        methods: &["GET"],
        pattern: "/health",
        handler: health,
    },
    Route {
        methods: &["GET"],
        pattern: "/",
        handler: dashboard,
    },
    Route {
        methods: &["GET"],
        pattern: "/ui/fonts/{file}",
        handler: dashboard_font,
    },
    Route {
        methods: &["GET"],
        pattern: "/metrics",
        handler: metrics,
    },
    Route {
        methods: &["GET"],
        pattern: "/manifest.json",
        handler: manifest,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/analytics/trend",
        handler: api_analytics_trend,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/versions",
        handler: api_versions,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/stats",
        handler: api_stats,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/vitality",
        handler: api_vitality,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/digest",
        handler: api_digest,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/brief",
        handler: api_brief,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/status",
        handler: api_status,
    },
    // `/api/reminders` is three segments; the ICS feed's
    // `/api/reminders/{token}.ics` is four and is answered before dispatch
    // ever runs, so the two cannot shadow each other.
    Route {
        methods: &["GET"],
        pattern: "/api/reminders",
        handler: api_reminders,
    },
    Route {
        methods: &["POST"],
        pattern: "/api/reminders",
        handler: api_set_reminder,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/dialogs",
        handler: api_dialogs,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/dialogs/{capture_id}",
        handler: api_dialog,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/decisions",
        handler: api_decisions,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/questions",
        handler: api_questions,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/candidates",
        handler: api_candidates,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/saved-searches",
        handler: api_saved_searches,
    },
    Route {
        methods: &["POST"],
        pattern: "/api/saved-searches",
        handler: api_save_search,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/saved-searches/{name}/run",
        handler: api_run_saved_search,
    },
    Route {
        methods: &["DELETE"],
        pattern: "/api/saved-searches/{name}",
        handler: api_delete_saved_search,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/memories/search",
        handler: api_search,
    },
    Route {
        methods: &["POST"],
        pattern: "/api/memories/bulk/delete",
        handler: api_bulk_delete,
    },
    Route {
        methods: &["POST"],
        pattern: "/api/memories/bulk/tag",
        handler: api_bulk_tag,
    },
    Route {
        methods: &["POST"],
        pattern: "/api/memories/bulk/reclassify",
        handler: api_bulk_reclassify,
    },
    Route {
        methods: &["POST"],
        pattern: "/api/memories/{memory_id}/resolve",
        handler: api_resolve,
    },
    Route {
        methods: &["POST"],
        pattern: "/api/memories/{memory_id}/review",
        handler: api_review,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/memories",
        handler: api_list,
    },
    Route {
        methods: &["POST"],
        pattern: "/api/memories",
        handler: api_add,
    },
    // After the bulk routes: `bulk` is not a memory id they would shadow.
    Route {
        methods: &["POST"],
        pattern: "/api/memories/{memory_id}/revert",
        handler: api_revert,
    },
    Route {
        methods: &["POST"],
        pattern: "/api/memories/{memory_id}/feedback",
        handler: api_feedback,
    },
    // Five segments, so it cannot shadow `/api/memories/{memory_id}`.
    Route {
        methods: &["GET"],
        pattern: "/api/memories/{memory_id}/history",
        handler: api_history,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/memories/{memory_id}",
        handler: api_get,
    },
    Route {
        methods: &["PUT", "PATCH"],
        pattern: "/api/memories/{memory_id}",
        handler: api_update,
    },
    Route {
        methods: &["DELETE"],
        pattern: "/api/memories/{memory_id}",
        handler: api_delete,
    },
    Route {
        methods: &["POST"],
        pattern: "/api/import",
        handler: api_import,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/export",
        handler: api_export,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/entity",
        handler: api_entity,
    },
    Route {
        methods: &["GET", "POST"],
        pattern: "/api/projects",
        handler: api_projects,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/entities",
        handler: api_entities,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/topics",
        handler: api_topics,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/topics/members",
        handler: api_topic_members,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/graph",
        handler: api_graph,
    },
    Route {
        methods: &["POST"],
        pattern: "/api/admin/{verb}",
        handler: api_admin,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/entity/traverse",
        handler: api_entity_traverse,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/wiki",
        handler: api_wiki_pages,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/wiki/search",
        handler: api_wiki_search,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/wiki/load",
        handler: api_wiki_load,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/wiki/status",
        handler: api_wiki_status,
    },
    Route {
        methods: &["POST"],
        pattern: "/api/wiki",
        handler: api_wiki_write,
    },
    // Before `/api/wiki/{slug}`, per this table's stated first-match-wins
    // convention. Both are four segments, so a page whose title slugs to
    // `compile` or `schema` shares a path with these -- the same collision
    // `search`, `load` and `status` have had since they were added, and
    // resolved the same way: the literal wins for the method it declares, and
    // `GET /api/wiki/compile` still falls through to the page lookup.
    Route {
        methods: &["POST"],
        pattern: "/api/wiki/compile",
        handler: api_wiki_compile,
    },
    Route {
        methods: &["POST"],
        pattern: "/api/wiki/compile/since",
        handler: api_wiki_compile_since,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/wiki/compile/log",
        handler: api_wiki_compile_log,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/wiki/schema",
        handler: api_wiki_schema,
    },
    Route {
        methods: &["GET"],
        pattern: "/api/wiki/{slug}",
        handler: api_wiki_page,
    },
    Route {
        methods: &["DELETE"],
        pattern: "/api/wiki/{slug}",
        handler: api_wiki_delete,
    },
];

// ---------------------------------------------------------------------------
// The reminders calendar feed (issue #118)
// ---------------------------------------------------------------------------

/// `GET /api/reminders/{token}.ics` — the subscribable iCalendar feed.
///
/// Deliberately outside [`ROUTES`] and outside the `Authorization` gate every
/// other `/api/*` route sits behind. A calendar app's "subscribe by URL"
/// feature polls this from the provider's own servers, on a schedule the user
/// does not control, with no way to attach a custom header — so the credential
/// has to live in the URL. That is the *only* reason for the exemption, and
/// the token in the path is the whole credential.
///
/// A wrong token gets a bare 404, not a 401: a 401 would confirm that the
/// route exists and that a token was checked, which tells a prober they have
/// found the right shape and only need the secret. Matching the reference.
///
/// Compared with [`constant_time_eq`] rather than `==`. The token is long and
/// guessed a byte at a time by a timing oracle otherwise — the same reason
/// this crate already compares the API key that way.
pub fn api_reminders_ics(store: &Store<'_>, token: &str) -> (u16, Body) {
    let expected = remind_me_core::ics::resolve_ics_token();
    if !constant_time_eq(token.as_bytes(), expected.as_bytes()) {
        // Never log the supplied token: a rejected value is still a secret
        // somebody typed, and logs are the one place secrets outlive rotation.
        return (404, Body::Json(json!({ "error": "Not Found" })));
    }

    // Exactly the `all` window `remind_me_list_reminders` returns — upcoming
    // plus overdue-and-undelivered — by calling the same function rather than
    // repeating its SQL, so the feed and the tool cannot disagree about what
    // is on the calendar. Uncapped: a subscriber wants every reminder, not the
    // first page of them.
    match remind_me_core::reminders::list_reminders(
        store,
        remind_me_core::models::ReminderWindow::All,
        i64::MAX,
    ) {
        Ok(reminders) => (
            200,
            Body::Raw {
                content_type: "text/calendar",
                payload: remind_me_core::ics::build_ics_now(&reminders),
            },
        ),
        Err(e) => internal_err(e),
    }
}

// ---------------------------------------------------------------------------
// Metrics and the PWA manifest (issue #119)
// ---------------------------------------------------------------------------

/// `GET /metrics` — Prometheus text exposition.
///
/// **404 while `REMIND_ME_METRICS_ENABLED` is unset**, rather than a 403 or an
/// empty 200. "Off" should be indistinguishable from "this build does not have
/// it", so a scrape configured against a server with metrics disabled fails
/// loudly instead of silently recording nothing.
///
/// **Unauthenticated, gated on the enable flag instead of a bearer token** —
/// the same posture as `/health`, and deliberate rather than an oversight.
/// Prometheus scrape configs typically send no custom headers, so requiring
/// one would mean hand-rolling a static-bearer scrape config for this single
/// target; and exposure is already opt-in at the config level, unlike
/// `/api/*`'s always-on surface.
///
/// The tradeoff is real and worth stating plainly: while enabled, this reveals
/// usage patterns — which tools are called and how often, search volume,
/// memory counts — to anyone who can reach the port. It exposes no
/// memory *content*. An operator who considers the shape sensitive should
/// place the port accordingly, which is how self-hosted exporters are
/// generally run.
pub fn metrics(
    store: &Store<'_>,
    _: &Wiki,
    _: &Request,
    _: &HashMap<String, String>,
) -> (u16, Body) {
    if !remind_me_core::metrics::metrics_enabled() {
        return (404, Body::Json(json!({ "error": "Not Found" })));
    }

    // Computed per scrape rather than shadowed as counters, so they cannot
    // drift from the tables they describe.
    let mut gauges = Vec::new();
    if let Ok(total) = remind_me_core::db::stats::StoreStats::new(store).live_memories() {
        gauges.push(remind_me_core::metrics::GaugeSpec::new(
            "remind_me_memories_total",
            "Total non-deleted memories currently in the store.",
            total as f64,
        ));
    }

    (
        200,
        Body::Raw {
            content_type: "text/plain; version=0.0.4",
            payload: remind_me_core::metrics::render_prometheus_text(&gauges),
        },
    )
}

/// `GET /manifest.json` — the dashboard's Web App Manifest.
///
/// Unauthenticated like `/` and `/health`: a browser fetches a `<link
/// rel="manifest">` with no `Authorization` header, so requiring one would
/// simply mean the manifest never loads. It carries no user data.
pub fn manifest(_: &Store<'_>, _: &Wiki, _: &Request, _: &HashMap<String, String>) -> (u16, Body) {
    (
        200,
        Body::Raw {
            content_type: "application/manifest+json",
            payload: remind_me_core::metrics::manifest_json().to_string(),
        },
    )
}
