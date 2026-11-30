//! Decisions log export: one project's decision memories rendered as a
//! markdown table (card #1565, pack D18 to D21).
//!
//! A read-only view: nothing flows back from the file. The output is
//! byte-identical for the same memories, so a regenerated `DECISIONS.md`
//! diffs cleanly. That rules out a run-time date: the header carries the
//! newest `updated_at` among the rendered rows instead.
//!
//! Field sources (D19, D177): number `metadata.decision_ref`, kept as
//! written and never generated; date the event time `metadata.occurred_at`
//! (a span's `from`), else `valid_from`, else `metadata.date` when it is a
//! `YYYY-MM-DD` day (an imported log entry's Date, #1564), else
//! `created_at`, except that an imported entry with none of the first
//! three shows `—` rather than its import day (D182); title
//! `metadata.title`, else the first line of `content`; rejected
//! `metadata.rejected`; tag `metadata.tag` as `[stated]`/`[default]`;
//! status `outcome`, else `superseded` when superseded, else `open`; source
//! `metadata.source`, then the memory id and capture.

use crate::db::memories::Memories;
use crate::db::Store;
use crate::kinds::OccurredAt;
use crate::models::Memory;
use chrono::{DateTime, Utc};

/// Longest title taken from `content`, in characters.
const TITLE_MAX_CHARS: usize = 100;

/// Placeholder for an empty cell.
const NONE: &str = "—";

/// Which decisions a log holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecisionsQuery {
    /// Matched against a memory's `project`, ignoring ASCII case.
    pub project: String,
    /// Keep superseded decisions, marked with what replaced them. Off by
    /// default: a log of live decisions.
    pub include_superseded: bool,
}

/// The template name `remind_me_export_memories` takes for this log.
pub const TEMPLATE: &str = "decisions";

/// A rendered log and how many decisions it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecisionsLog {
    pub markdown: String,
    pub rows: usize,
}

/// Read `query`'s decisions from `store` and render the log.
pub fn export(store: &Store<'_>, query: &DecisionsQuery) -> crate::db::Result<DecisionsLog> {
    let all = Memories::new(store).live_of_type("decision")?;
    let picked = select(&all, query);
    Ok(DecisionsLog {
        markdown: render(query, &picked),
        rows: picked.len(),
    })
}

/// The decisions `query` takes from `memories`, in log order (D182): rows
/// whose ref is `D<n>` by n, then the rest by date, `created_at` and id.
/// Sensitive memories never reach a file.
pub fn select<'m>(memories: &'m [Memory], query: &DecisionsQuery) -> Vec<&'m Memory> {
    let mut picked: Vec<&Memory> = memories
        .iter()
        .filter(|m| m.memory_type.as_deref() == Some("decision"))
        .filter(|m| m.deleted_at.is_none() && !m.sensitive)
        .filter(|m| query.include_superseded || m.superseded_by.is_none())
        .filter(|m| {
            m.project
                .as_deref()
                .is_some_and(|p| p.trim().eq_ignore_ascii_case(query.project.trim()))
        })
        .collect();
    picked.sort_by_cached_key(|m| order_key(m));
    picked
}

/// Where a decision sorts: numbered refs first, by number and suffix, then
/// unnumbered rows by day, `created_at` and id, so the order is total.
fn order_key(memory: &Memory) -> (bool, Option<(u32, String)>, String, String, String) {
    let number = metadata_str(memory, "decision_ref").and_then(ref_number);
    let day = event_day(memory).unwrap_or_else(|| day(&memory.created_at));
    (
        number.is_none(),
        number,
        day,
        memory.created_at.clone(),
        memory.id.clone(),
    )
}

/// The number and any suffix of a `D<n>` ref (`D93b` is `(93, "b")`);
/// `None` for any other ref.
fn ref_number(reference: &str) -> Option<(u32, String)> {
    let rest = reference.strip_prefix('D')?;
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let number = rest[..digits].parse().ok()?;
    Some((number, rest[digits..].to_string()))
}

/// Render `decisions` (already in log order) as the project's log.
pub fn render(query: &DecisionsQuery, decisions: &[&Memory]) -> String {
    let mut out = format!("# Decisions: {}\n\n", cell(&query.project));
    out.push_str(&header_line(query, decisions));
    out.push_str("\n\n");
    if decisions.is_empty() {
        out.push_str("_No decisions recorded._\n");
        return out;
    }
    out.push_str(
        "| D | Date | Decision | Rationale | Rejected | Tag | Status | Superseded by | Source |\n",
    );
    out.push_str("|---|---|---|---|---|---|---|---|---|\n");
    for memory in decisions {
        out.push_str(&row(memory, decisions));
    }
    out
}

/// The provenance line (D178): the newest change among the rows, and the
/// command that regenerates the file, so a reader knows how to refresh it.
fn header_line(query: &DecisionsQuery, decisions: &[&Memory]) -> String {
    let when = match decisions.iter().map(|m| day(&m.updated_at)).max() {
        Some(newest) => format!(" on {newest}"),
        None => String::new(),
    };
    format!(
        "Generated from remind-me{when} by {}; do not hand-edit.",
        code_span(&command(query))
    )
}

/// The CLI command that renders this log, ready to paste into a shell: the
/// project is one quoted argument, so its text never splits or expands.
pub fn command(query: &DecisionsQuery) -> String {
    let superseded = if query.include_superseded {
        " --include-superseded"
    } else {
        ""
    };
    format!(
        "rusty-remind-me export --template {TEMPLATE} --project {}{superseded}",
        shell_quote(&query.project)
    )
}

/// `text` as one literal shell word. Plain words stay bare; anything else is
/// single-quoted (POSIX), or ANSI-C quoted (`$'...'`, bash and zsh) when it
/// holds a control character, so no line break reaches the Markdown line.
fn shell_quote(text: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_-./:@+=,".contains(c);
    if !text.is_empty() && text.chars().all(plain) {
        return text.to_string();
    }
    if !text.chars().any(char::is_control) {
        return format!("'{}'", text.replace('\'', r"'\''"));
    }
    let mut out = String::from("$'");
    for c in text.chars() {
        match c {
            '\\' => out.push_str(r"\\"),
            '\'' => out.push_str(r"\'"),
            '\n' => out.push_str(r"\n"),
            '\t' => out.push_str(r"\t"),
            '\r' => out.push_str(r"\r"),
            // Fixed-width escapes bash and zsh read: `\xHH` for ASCII, `\uHHHH`
            // for the C1 controls (all below U+00A0).
            c if c.is_ascii_control() => out.push_str(&format!(r"\x{:02x}", u32::from(c))),
            c if c.is_control() => out.push_str(&format!(r"\u{:04x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// `text` as a CommonMark code span that shows it exactly: the fence is one
/// backtick longer than any run inside, padded when `text` starts or ends
/// with a backtick or a space.
fn code_span(text: &str) -> String {
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest + 1);
    let edge = |c: Option<char>| matches!(c, Some('`' | ' '));
    let pad = if edge(text.chars().next()) || edge(text.chars().last()) {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{text}{pad}{fence}")
}

fn row(memory: &Memory, all: &[&Memory]) -> String {
    let text = |key: &str| cell(metadata_str(memory, key).unwrap_or(NONE));
    format!(
        "| {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
        text("decision_ref"),
        cell(event_day(memory).as_deref().unwrap_or(NONE)),
        cell(&title(memory)),
        text("rationale"),
        text("rejected"),
        tag(memory),
        cell(status(memory)),
        superseded_by(memory, all),
        source(memory),
    )
}

/// The decision's event time (D177) as a UTC `YYYY-MM-DD`:
/// `metadata.occurred_at` (a span's `from`; a malformed value reads as
/// absent), else `valid_from`, else `metadata.date` when it is a calendar
/// day, else `created_at`. An imported entry keeps the day its source log
/// gave it, not the day it was imported: with none, it has no day (D182).
fn event_day(memory: &Memory) -> Option<String> {
    if let Some(occurred) = OccurredAt::of(&memory.metadata) {
        return Some(occurred.earliest().format("%Y-%m-%d").to_string());
    }
    if let Some(valid_from) = memory.valid_from.as_deref() {
        return Some(day(valid_from));
    }
    if let Some(logged) = metadata_str(memory, "date").filter(|d| is_day(d)) {
        return Some(logged.to_string());
    }
    match memory.metadata.get("imported") {
        Some(serde_json::Value::Null) | None => Some(day(&memory.created_at)),
        Some(_) => None,
    }
}

/// `metadata.tag` as `[stated]` or `[default]`, brackets added when the
/// stored tag has none.
fn tag(memory: &Memory) -> String {
    let Some(tag) = metadata_str(memory, "tag") else {
        return NONE.to_string();
    };
    let bare = tag.trim_start_matches('[').trim_end_matches(']').trim();
    match bare.is_empty() {
        true => NONE.to_string(),
        false => cell(&format!("[{bare}]")),
    }
}

/// Whether `text` is a calendar day written `YYYY-MM-DD`.
pub(crate) fn is_day(text: &str) -> bool {
    text.len() == 10 && chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").is_ok()
}

/// The UTC calendar day of an RFC 3339 time; the first ten characters of
/// anything else, so a malformed stamp still sorts and renders stably.
fn day(raw: &str) -> String {
    match DateTime::parse_from_rfc3339(raw) {
        Ok(t) => t.with_timezone(&Utc).format("%Y-%m-%d").to_string(),
        Err(_) => raw.chars().take(10).collect(),
    }
}

fn title(memory: &Memory) -> String {
    if let Some(title) = metadata_str(memory, "title") {
        return title.to_string();
    }
    let first = memory.content.lines().next().unwrap_or("").trim();
    truncate_on_word(first, TITLE_MAX_CHARS)
}

/// `text` cut to at most `max` characters, at the last space when there is
/// one, with an ellipsis when anything was cut.
fn truncate_on_word(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max).collect();
    let kept = cut.rfind(' ').map_or(cut.as_str(), |i| &cut[..i]);
    format!("{}…", kept.trim_end())
}

fn status(memory: &Memory) -> &str {
    match (memory.outcome.as_deref(), &memory.superseded_by) {
        (Some(outcome), _) => outcome,
        (None, Some(_)) => "superseded",
        (None, None) => "open",
    }
}

/// The replacing memory's id, led by its number when the log holds it.
fn superseded_by(memory: &Memory, all: &[&Memory]) -> String {
    let Some(id) = memory.superseded_by.as_deref() else {
        return NONE.to_string();
    };
    let number = all
        .iter()
        .find(|m| m.id == id)
        .and_then(|m| metadata_str(m, "decision_ref"));
    match number {
        Some(n) => format!("{} ({})", cell(n), code(id)),
        None => code(id),
    }
}

/// `metadata.source` as written, then the memory id and its capture.
fn source(memory: &Memory) -> String {
    let capture = memory
        .source_capture_id
        .as_deref()
        .or(memory.capture_id.as_deref());
    let ids = match capture {
        Some(c) => format!("{} · capture {}", code(&memory.id), code(c)),
        None => code(&memory.id),
    };
    match metadata_str(memory, "source") {
        Some(written) => format!("{} · {ids}", cell(written)),
        None => ids,
    }
}

fn metadata_str<'m>(memory: &'m Memory, key: &str) -> Option<&'m str> {
    memory
        .metadata
        .get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// An id as an inline code span, safe inside a table cell. Backticks are
/// dropped: they would end the span, and no id format uses them.
fn code(id: &str) -> String {
    format!("`{}`", cell(&id.replace('`', "")))
}

/// Text safe inside a table cell: newlines folded to spaces, `|` escaped.
fn cell(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('|', "\\|")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command_for(project: &str) -> String {
        command(&DecisionsQuery {
            project: project.into(),
            include_superseded: false,
        })
    }

    #[test]
    fn a_plain_project_stays_bare() {
        assert_eq!(
            command_for("rusty-remind-me"),
            "rusty-remind-me export --template decisions --project rusty-remind-me"
        );
    }

    #[test]
    fn a_project_with_shell_syntax_is_one_quoted_word() {
        // Inert: the commands are compared as text, never run.
        assert!(command_for("let em loose").ends_with("--project 'let em loose'"));
        assert!(command_for("a;b $(c) `d` *").ends_with("--project 'a;b $(c) `d` *'"));
        assert!(command_for("it's").ends_with(r"--project 'it'\''s'"));
        assert!(command_for("").ends_with("--project ''"));
        assert!(command_for("two\nlines").ends_with(r"--project $'two\nlines'"));
        assert!(command_for("bell\u{7}").ends_with(r"--project $'bell\x07'"));
        assert!(command_for("c1\u{85}").ends_with(r"--project $'c1\u0085'"));
        assert!(command_for("q'\\\t").ends_with(r"--project $'q\'\\\t'"));
    }

    #[test]
    fn the_header_code_span_survives_backticks() {
        assert_eq!(code_span("a`b"), "``a`b``");
        assert_eq!(code_span("``x"), "``` ``x ```");
        assert_eq!(code_span("plain"), "`plain`");
        let header = header_line(
            &DecisionsQuery {
                project: "x`y".into(),
                include_superseded: false,
            },
            &[],
        );
        assert_eq!(
            header,
            "Generated from remind-me by ``rusty-remind-me export --template decisions \
             --project 'x`y'``; do not hand-edit."
        );
    }

    #[test]
    fn d_refs_sort_by_number_and_suffix() {
        assert_eq!(ref_number("D7"), Some((7, String::new())));
        assert_eq!(ref_number("D93b"), Some((93, "b".into())));
        assert!(ref_number("D2") < ref_number("D10"));
        for other in ["D", "Dx1", "entry-rule", "gui-design D93", "d7"] {
            assert_eq!(ref_number(other), None, "{other}");
        }
    }

    #[test]
    fn cell_folds_newlines_and_escapes_pipes() {
        assert_eq!(cell("a |\n b\r\nc"), "a \\| b c");
    }

    #[test]
    fn code_spans_survive_hostile_ids() {
        assert_eq!(code("mem_1"), "`mem_1`");
        assert_eq!(code("a`b|c\nd"), "`ab\\|c d`");
    }

    #[test]
    fn truncate_keeps_short_text_and_cuts_long_text_on_a_word() {
        assert_eq!(truncate_on_word("short", 10), "short");
        assert_eq!(truncate_on_word("alpha beta gamma", 12), "alpha beta…");
        assert_eq!(truncate_on_word("abcdefghijkl", 5), "abcde…");
    }

    #[test]
    fn is_day_takes_only_real_calendar_days() {
        assert!(is_day("2026-10-21") && is_day("2024-02-29"));
        for text in [
            "2026-13-01",
            "2026-02-30",
            "2026-1-21",
            "21/10/2026",
            "2026-10-21T00:00:00Z",
            "",
        ] {
            assert!(!is_day(text), "{text}");
        }
    }

    #[test]
    fn day_normalises_to_utc_and_tolerates_malformed_stamps() {
        assert_eq!(day("2026-11-18T23:30:00-02:00"), "2026-11-19");
        assert_eq!(day("2026-11-18 10:00"), "2026-11-18");
        assert_eq!(
            cell(&day("a|b\nc")),
            "a\\|b c",
            "a malformed stamp is escaped like any cell"
        );
    }
}
