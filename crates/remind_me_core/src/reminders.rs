//! Setting, clearing and listing time-based reminders.
//!
//! Delivery is deliberately not here: this module only decides *what is due*.
//! The background loop that actually fires a due reminder is a separate seam,
//! and keeping the window definition on this side means the scheduler, the
//! listing tool and the digest cannot drift into three different opinions
//! about what "overdue" means — the reference factored its own window SQL out
//! of `tools/reminders.py` for exactly that reason once its digest needed it.
//!
//! # Why a past timestamp is rejected rather than stored
//!
//! A reminder set for a moment that has already passed can never fire in the
//! ordinary sense — it would land straight in the overdue pile, which is the
//! bucket meaning "the scheduler was down when this came due". Storing it
//! would put a user's typo in the same place as a genuine missed delivery, so
//! it fails loudly at the call instead.
//!
//! # Windows
//!
//! - `upcoming` — a set reminder still in the future.
//! - `overdue` — due, and with no matching `reminder_deliveries` row. Delivery
//!   is keyed on `(memory_id, remind_at)`, so *rescheduling* a delivered
//!   reminder makes it pending again rather than staying suppressed by the old
//!   delivery.
//! - `all` — the union.
//!
//! Both exclude tombstones. A deleted memory's reminder firing would surface
//! content the user deleted.

use crate::db::reminders::Reminders;
use crate::db::Result;
use crate::db::Store;
use crate::models::{Memory, ReminderWindow, SetReminderOutcome};
use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};

/// Parse an ISO-8601 timestamp the way the reference's `datetime.fromisoformat`
/// does, and canonicalize it to UTC.
///
/// Naive timestamps are read as UTC rather than as local time. Local would be
/// friendlier to type and worse to store: the same string would mean different
/// instants on two synced machines, and the column is compared against a UTC
/// `now` everywhere it is read.
pub fn parse_remind_at(raw: &str) -> Option<DateTime<Utc>> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }

    if let Ok(dt) = DateTime::parse_from_rfc3339(raw) {
        return Some(dt.with_timezone(&Utc));
    }

    // The naive shapes `fromisoformat` accepts. Date-only lands at midnight,
    // which is what Python does too.
    for format in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
    ] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(raw, format) {
            return Some(Utc.from_utc_datetime(&naive));
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(raw, "%Y-%m-%d") {
        return Some(Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0)?));
    }

    None
}

/// Set a memory's reminder, or clear it when `remind_at` is `None`.
///
/// Bumps `updated_at`, which is what puts the change in the sync outbox and
/// what LWW compares. It deliberately writes **no revision**: the revision log
/// exists to recover a value a human replaced in the memory's content, and a
/// vault whose history is half reminder-scheduling noise is harder to read
/// back than one that only records edits.
pub fn set_reminder(
    store: &Store<'_>,
    memory_id: &str,
    remind_at: Option<&str>,
) -> Result<SetReminderOutcome> {
    let repo = Reminders::new(store);
    if !repo.is_live(memory_id)? {
        return Ok(SetReminderOutcome::NotFound {
            memory_id: memory_id.to_string(),
        });
    }

    let now = Utc::now();

    // An omitted, null, or whitespace-only value all mean "clear", matching
    // the reference: a blank string arriving from a form field is not a
    // timestamp, and rejecting it would make clearing awkward to express.
    let Some(raw) = remind_at.map(str::trim).filter(|r| !r.is_empty()) else {
        repo.set_remind_at(memory_id, None, &now.to_rfc3339())?;
        return Ok(SetReminderOutcome::Cleared {
            memory_id: memory_id.to_string(),
        });
    };

    let Some(when) = parse_remind_at(raw) else {
        return Ok(SetReminderOutcome::Rejected {
            reason: format!("'{}' is not a valid ISO-8601 timestamp", raw),
        });
    };
    if when <= now {
        return Ok(SetReminderOutcome::Rejected {
            reason: format!(
                "remind_at must be in the future, got {} (now: {})",
                when.to_rfc3339(),
                now.to_rfc3339()
            ),
        });
    }

    let stored = when.to_rfc3339();
    repo.set_remind_at(memory_id, Some(&stored), &now.to_rfc3339())?;
    Ok(SetReminderOutcome::Set {
        memory_id: memory_id.to_string(),
        remind_at: stored,
    })
}

/// Memories with a reminder set, filtered to a window, soonest first.
///
/// Shared with the digest rather than re-derived there, so the two can never
/// disagree about what is overdue.
pub fn list_reminders(store: &Store<'_>, when: ReminderWindow, limit: i64) -> Result<Vec<Memory>> {
    Reminders::new(store).in_window(when, &Utc::now().to_rfc3339(), limit)
}

/// [`list_reminders`] restricted to the memories `keep` accepts, checked
/// before `limit` so a rejected memory never takes a slot.
pub fn list_reminders_where(
    store: &Store<'_>,
    when: ReminderWindow,
    limit: i64,
    keep: &dyn Fn(&Memory) -> bool,
) -> Result<Vec<Memory>> {
    Reminders::new(store).in_window_where(when, &Utc::now().to_rfc3339(), limit, keep)
}

/// Render memories the way the reference's `_fmt_memory_md` does.
///
/// Kept byte-compatible with the reference's layout — including the 2000-char
/// content truncation and the lock marker — because this text is what a model
/// reads back, and a different shape is a different prompt.
pub fn render_memories_markdown(memories: &[Memory]) -> String {
    if memories.is_empty() {
        return "_No memories found._".to_string();
    }
    memories
        .iter()
        .map(render_memory_markdown)
        .collect::<Vec<_>>()
        .join("\n---\n")
}

/// ` ⚡` and the like: how a hit was found (#230), or nothing for a hit
/// from a listing that ranked nothing.
fn badge(hit: &crate::models::MemorySearchResult) -> String {
    hit.search_method
        .map(|m| format!(" {}", m.badge()))
        .unwrap_or_default()
}

/// Search hits rendered whole, as [`render_memories_markdown`] renders
/// memories, each header carrying its [`crate::models::SearchMethod`] badge.
pub fn render_hits_markdown(hits: &[crate::models::MemorySearchResult]) -> String {
    if hits.is_empty() {
        return "_No memories found._".to_string();
    }
    hits.iter()
        .map(|hit| {
            let md = render_memory_markdown(&hit.memory);
            match hit.search_method {
                Some(m) => md.replacen("### ", &format!("### {} ", m.badge()), 1),
                None => md,
            }
        })
        .collect::<Vec<_>>()
        .join("\n---\n")
}

/// One line per search hit: id, category, date, tags, score, marks such as
/// `expired`, and a snippet (card #51). The compact counterpart of
/// [`render_memories_markdown`], for a search that fetches bodies by id later.
pub fn render_compact_hits_markdown(hits: &[crate::models::MemorySearchResult]) -> String {
    let now = Utc::now();
    hits.iter()
        .map(|hit| {
            let m = &hit.memory;
            let tags = if m.tags.is_empty() {
                String::new()
            } else {
                format!(" · {}", m.tags.join(", "))
            };
            let marks = crate::kinds::header_marks(m, now);
            let marks = if marks.is_empty() {
                String::new()
            } else {
                format!(" _({})_", marks.join(", "))
            };
            let date: String = m.created_at.chars().take(10).collect();
            format!(
                "- `{}` · {} · {date}{tags} · {:.2}{}{}{marks} — {}",
                m.id,
                m.category,
                hit.score,
                badge(hit),
                if m.sensitive { " 🔒" } else { "" },
                crate::retrieval::compact_snippet(&m.content)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// One search hit's compact JSON: the same fields as its compact line, with
/// the trust fields as values rather than marks. `confidence` is always
/// present; `valid_until`, `expired`, `outcome` and `sensitive` appear only
/// when they say something, so an ordinary hit stays short.
pub fn compact_hit_json(hit: &crate::models::MemorySearchResult) -> serde_json::Value {
    let m = &hit.memory;
    let mut value = serde_json::json!({
        "id": m.id,
        "category": m.category,
        "created_at": m.created_at,
        "tags": m.tags,
        "score": hit.score,
        "confidence": m.confidence,
        "snippet": crate::retrieval::compact_snippet(&m.content),
    });
    if let Some(method) = hit.search_method {
        value["search_method"] = serde_json::to_value(method).unwrap_or_default();
    }
    if let Some(until) = &m.valid_until {
        value["valid_until"] = until.as_str().into();
        value["expired"] = crate::retrieval::is_expired(Utc::now(), Some(until)).into();
    }
    if let Some(outcome) = &m.outcome {
        value["outcome"] = outcome.as_str().into();
    }
    if m.sensitive {
        value["sensitive"] = true.into();
    }
    if crate::contested::is_contested(m) {
        value["contested"] = true.into();
    }
    value
}

/// Render a `remind_me_list` page the way the reference's `_fmt_memories`
/// does when it is given a `total`: a `**Showing N of M memories**` header
/// ahead of the same per-memory rendering, joined by the same `\n---\n`
/// separator. `remind_me_list_reminders` calls `_fmt_memories` *without* a
/// `total` (reminders.py:116), which is why it stays on
/// `render_memories_markdown` alone rather than sharing this wrapper — only
/// `remind_me_list` (crud.py:189-196) passes one.
pub fn render_memory_page_markdown(memories: &[Memory], total: usize) -> String {
    if memories.is_empty() {
        return "_No memories found._".to_string();
    }
    let header = format!("**Showing {} of {} memories**\n", memories.len(), total);
    std::iter::once(header)
        .chain(memories.iter().map(render_memory_markdown))
        .collect::<Vec<_>>()
        .join("\n---\n")
}

/// ` — project@branch` for a memory that knows its project, else nothing.
/// The session id is deliberately left to the JSON form: it is a key for
/// tools, not something for a reader to take in.
fn project_label(m: &Memory) -> String {
    match (&m.project, &m.git_branch) {
        (Some(project), Some(branch)) => format!(" — {project}@{branch}"),
        (Some(project), None) => format!(" — {project}"),
        _ => String::new(),
    }
}

fn render_memory_markdown(m: &Memory) -> String {
    let tags = if m.tags.is_empty() {
        "none".to_string()
    } else {
        m.tags.join(", ")
    };
    let marks = crate::kinds::header_marks(m, Utc::now());
    let marks = if marks.is_empty() {
        String::new()
    } else {
        format!(" _({})_", marks.join(", "))
    };
    let mut lines = vec![
        format!(
            "### Memory `{}`{}{}{}",
            m.id,
            if m.sensitive { " 🔒 _sensitive_" } else { "" },
            project_label(m),
            marks
        ),
        format!(
            "**Category:** {}  |  **Tags:** {}  |  **Source:** {}",
            m.category, tags, m.source
        ),
    ];
    lines.extend(crate::kinds::kind_lines(m));

    if let Some(object) = m.metadata.as_object() {
        if !object.is_empty() {
            let rendered = object
                .iter()
                .map(|(k, v)| match v {
                    serde_json::Value::String(s) => format!("{}={}", k, s),
                    other => format!("{}={}", k, other),
                })
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!("**Metadata:** {}", rendered));
        }
    }

    lines.push(format!(
        "**Created:** {}  |  **Updated:** {}",
        m.created_at, m.updated_at
    ));
    if let Some(remind_at) = &m.remind_at {
        lines.push(format!("**Reminder:** {}", remind_at));
    }
    lines.push(String::new());

    // Truncated by character, not byte, so a multi-byte boundary cannot be
    // split — the reference slices a Python str, where the same is free.
    let content: String = m.content.chars().take(2000).collect();
    let ellipsis = if m.content.chars().count() > 2000 {
        "…"
    } else {
        ""
    };
    lines.push(format!("{}{}", content, ellipsis));
    lines.push(String::new());

    lines.join("\n")
}
