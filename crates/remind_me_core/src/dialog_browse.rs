//! Read-only dialog browsing for the dashboard (#1651).
//!
//! Two reads, both on `memories`, which stays the record and the authority
//! on visibility in the D82 shadow phase:
//!
//! - [`list`]: dialog rows, latest first. A bounded `since`/`until` window goes
//!   through the search's dated listing, which the dialog store bounds
//!   (#1650, D172, D175); an unbounded one is the ordinary `memories` list.
//!   Items carry a short preview, never the body.
//! - [`read`]: every visible dialog row of one capture, in order, plus its
//!   summary. Visibility is per row, the same rule as [`list`].
//!
//! Nothing here writes, edits or deletes (D13).

use crate::db::curation::Curation;
use crate::db::queries::{list_memories, search_memories_deadlined};
use crate::db::{Result, Store};
use crate::models::{
    Memory, MemoryListInput, MemorySearchInput, DIALOG_CATEGORY, LIST_LIMIT_MAX, LIST_LIMIT_MIN,
};
use crate::retrieval::Deadline;
use crate::time_window::{RawTimeWindow, TimeWindow};
use serde::Serialize;

/// Characters of a dialog shown in a list item.
pub const PREVIEW_CHARS: usize = 280;

/// What to list: a window, a page, and whether sensitive rows show.
#[derive(Debug, Clone, Copy)]
pub struct ListAsk {
    pub window: TimeWindow,
    pub limit: usize,
    pub offset: usize,
    pub include_sensitive: bool,
}

/// One dialog row in a listing: enough to pick it, never the whole body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DialogItem {
    pub id: String,
    pub capture_id: Option<String>,
    pub source: String,
    pub created_at: String,
    pub title: Option<String>,
    /// Length of the body in characters.
    pub chars: usize,
    /// The first [`PREVIEW_CHARS`] characters.
    pub preview: String,
}

/// A page of [`DialogItem`]s, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DialogPage {
    pub items: Vec<DialogItem>,
    pub offset: usize,
    pub limit: usize,
    pub has_more: bool,
    /// Rows in the whole listing.
    pub total: usize,
}

/// One dialog row of a capture, whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DialogPart {
    pub id: String,
    pub source: String,
    pub created_at: String,
    pub chunk_index: Option<i64>,
    pub content: String,
}

/// The summary a capture's dialog belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SummaryRef {
    pub id: String,
    pub title: Option<String>,
}

/// A capture's dialog: its visible parts, each whole and in order, and its
/// summary when that is visible. Hidden parts are left out without a trace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DialogRead {
    pub capture_id: String,
    pub title: Option<String>,
    pub parts: Vec<DialogPart>,
    pub summary: Option<SummaryRef>,
}

/// The window `since` and `until` name, parsed as search parses them, from
/// now. A blank bound is unset.
///
/// # Errors
///
/// A message naming the bound that is none of the accepted forms, or a
/// window that ends at or before it starts.
pub fn window(since: Option<&str>, until: Option<&str>) -> std::result::Result<TimeWindow, String> {
    let bound = |v: Option<&str>| {
        v.map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    let raw = RawTimeWindow {
        since: bound(since),
        until: bound(until),
        time_field: None,
    };
    TimeWindow::resolve(&raw, chrono::Utc::now())
}

/// Dialog rows, latest first, a page at a time.
///
/// The order differs by path, and that is the contract. A dated window is
/// in true time order: the window is sorted by `created_at` as instants
/// before paging. The unbounded list is the `memories` list order, the same
/// as `GET /api/memories`: `created_at` compared as stored text, which is
/// time order for rows stored in one offset but can misplace rows stored in
/// different offsets (imported timestamps). Sorting it by instant would read
/// every dialog row per page; a date window gives exact order instead.
///
/// # Errors
///
/// [`crate::db::StoreError::Invalid`] for a limit below
/// [`LIST_LIMIT_MIN`], or when the dated listing cannot read the dialog
/// store (missing beside the database, or past the search deadline);
/// any other store error as it comes.
pub fn list(store: &Store<'_>, ask: &ListAsk) -> Result<DialogPage> {
    let limit = ask.limit.clamp(LIST_LIMIT_MIN, LIST_LIMIT_MAX);
    if ask.window.is_unbounded() {
        return list_all(store, ask, limit);
    }
    list_window(store, ask, limit)
}

/// The `memories` list, in its stored-text `created_at` order (see [`list`]).
fn list_all(store: &Store<'_>, ask: &ListAsk, limit: usize) -> Result<DialogPage> {
    let page = list_memories(
        store,
        &MemoryListInput {
            scope: Default::default(),
            category: Some(DIALOG_CATEGORY.to_string()),
            source: None,
            tags: None,
            include_sensitive: ask.include_sensitive,
            limit,
            offset: ask.offset,
            response_format: Default::default(),
            memory_type: None,
        },
    )?;
    Ok(DialogPage {
        has_more: page.total > page.offset + page.memories.len(),
        items: page.memories.iter().map(item).collect(),
        offset: page.offset,
        limit: page.limit,
        total: page.total,
    })
}

/// The dated listing, through search so the dialog store bounds the window
/// and every `memories` visibility filter applies. Search orders its result
/// by validity and writer trust, not time, so take the whole window and sort
/// it newest first here before paging. The search already holds the whole
/// window in memory, so this costs no more than it does.
fn list_window(store: &Store<'_>, ask: &ListAsk, limit: usize) -> Result<DialogPage> {
    let input = MemorySearchInput {
        query: String::new(),
        category: Some(DIALOG_CATEGORY.to_string()),
        limit: usize::MAX,
        token_budget: 0,
        include_sensitive: ask.include_sensitive,
        window: ask.window,
        ..Default::default()
    };
    let hits = search_memories_deadlined(store, &input, None, Deadline::from_env())?.results;
    let mut rows: Vec<Memory> = hits.into_iter().map(|r| r.memory).collect();
    rows.sort_by(newest_first);
    let total = rows.len();
    let items: Vec<DialogItem> = rows.iter().skip(ask.offset).take(limit).map(item).collect();
    Ok(DialogPage {
        has_more: total > ask.offset + items.len(),
        items,
        offset: ask.offset,
        limit,
        total,
    })
}

/// Newest `created_at` first, compared as instants so mixed offsets order
/// correctly; ties (or unparsable stamps, last) fall back to id, descending.
fn newest_first(a: &Memory, b: &Memory) -> std::cmp::Ordering {
    let at = |m: &Memory| crate::time_window::parse_rfc3339(&m.created_at);
    at(b).cmp(&at(a)).then_with(|| b.id.cmp(&a.id))
}

/// A capture's dialog, whole, or `None` when nothing shows for it.
///
/// Dialog rows are ordered by `chunk_index`, then creation, then id, so an
/// imported file split into several rows reads in order. Visibility is per
/// row, as in [`list`] and every other `memories` read: a hidden row
/// (sensitive without `include_sensitive`, or quarantined) is left out
/// without a trace, and a capture with no visible dialog row reads as
/// `None`. A row [`list`] shows can always be opened here, and a row it
/// hides never shows here.
///
/// # Errors
///
/// Any store error, as it comes.
pub fn read(
    store: &Store<'_>,
    capture_id: &str,
    include_sensitive: bool,
) -> Result<Option<DialogRead>> {
    let rows: Vec<Memory> = Curation::new(store)
        .capture_rows(capture_id)?
        .into_iter()
        .filter(|m| m.deleted_at.is_none() && !hidden(m, include_sensitive))
        .collect();
    let (mut dialogs, rest): (Vec<Memory>, Vec<Memory>) = rows
        .into_iter()
        .partition(|m| m.category == DIALOG_CATEGORY);
    if dialogs.is_empty() {
        return Ok(None);
    }
    dialogs.sort_by(|a, b| {
        (a.chunk_index, &a.created_at, &a.id).cmp(&(b.chunk_index, &b.created_at, &b.id))
    });
    crate::dialog_read::bodies_from_store(store, &mut dialogs)?;
    let summary = rest
        .iter()
        .find(|m| meta_str(m, "type") == Some("summary"))
        .map(|m| SummaryRef {
            id: m.id.clone(),
            title: meta_str(m, "title").map(str::to_string),
        });
    let title = summary.as_ref().and_then(|s| s.title.clone()).or_else(|| {
        dialogs
            .iter()
            .find_map(|m| meta_str(m, "title").map(str::to_string))
    });
    Ok(Some(DialogRead {
        capture_id: capture_id.to_string(),
        title,
        parts: dialogs.into_iter().map(part).collect(),
        summary,
    }))
}

fn hidden(m: &Memory, include_sensitive: bool) -> bool {
    (m.sensitive && !include_sensitive) || crate::quarantine::is_quarantined(&m.metadata)
}

fn meta_str<'m>(m: &'m Memory, key: &str) -> Option<&'m str> {
    m.metadata.get(key).and_then(|v| v.as_str())
}

fn item(m: &Memory) -> DialogItem {
    DialogItem {
        id: m.id.clone(),
        capture_id: m.capture_id.clone(),
        source: m.source.clone(),
        created_at: m.created_at.clone(),
        title: meta_str(m, "title").map(str::to_string),
        chars: m.content.chars().count(),
        preview: m.content.chars().take(PREVIEW_CHARS).collect(),
    }
}

fn part(m: Memory) -> DialogPart {
    DialogPart {
        id: m.id,
        source: m.source,
        created_at: m.created_at,
        chunk_index: m.chunk_index,
        content: m.content,
    }
}
