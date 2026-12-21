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
//! three shows `—` rather than its import day (D182); decision the whole
//! `content` on one line, never cut and never replaced by `metadata.title` (D185),
//! so the file reads back as it was stored (D184); rejected
//! `metadata.rejected`; tag `metadata.tag` as `[stated]`/`[default]`;
//! status `outcome`, else `superseded` when superseded, else `open`.
//!
//! The files are committed to public repos, so a row shows only its
//! number, date, decision and why (D1201): rejected options, tag, the
//! source pointer (`metadata.source`, memory and capture ids) and the
//! replacing memory's id stay in remind-me. Pointer ids quoted inside the
//! decision and why text are masked as they render ([`mask_pointers`],
//! D1203); the stored text keeps them. With `include_superseded` a
//! Status column is added, so a replaced row is not read as live; it names
//! the replacement by number only.

use crate::db::memories::Memories;
use crate::db::Store;
use crate::kinds::OccurredAt;
use crate::models::Memory;
use chrono::{DateTime, Utc};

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
    /// Keep or drop rows by tag or ref prefix (D1155); `None` keeps all.
    pub filter: Option<crate::export_filter::ExportFilter>,
}

/// The template name `remind_me_export_memories` takes for this log.
pub const TEMPLATE: &str = "decisions";

/// What a template export renders for one project (D205 (4), D208 (5)).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Template {
    /// The markdown DECISIONS.md log.
    #[default]
    Decisions,
    /// The markdown OPEN_QUESTIONS.md list.
    Questions,
    /// One JSON object per decision row, non-live ones included, for jev.
    DecisionsJsonl,
    /// The project's ADRs: a JSON bundle of sealed files, see [`crate::adr_log`].
    Adr,
}

impl Template {
    pub const ALL: [Self; 4] = [
        Self::Decisions,
        Self::Questions,
        Self::DecisionsJsonl,
        Self::Adr,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Decisions => TEMPLATE,
            Self::Questions => "questions",
            Self::DecisionsJsonl => "decisions_jsonl",
            Self::Adr => "adr",
        }
    }

    /// The template named `name`, or a refusal listing the names.
    pub fn parse(name: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|t| t.as_str() == name)
            .ok_or_else(|| {
                let names: Vec<&str> = Self::ALL.iter().map(|t| t.as_str()).collect();
                format!(
                    "unknown template {name:?}; expected one of {}",
                    names.join(", ")
                )
            })
    }
}

/// Render `template` for `query`'s project; a markdown template ends with
/// its [`crate::export_seal`] line. `include_superseded` applies
/// to the markdown decisions log only: the questions list shows every
/// state, and the JSONL form every row with its `live` flag.
pub fn export_template(
    store: &Store<'_>,
    template: Template,
    query: &DecisionsQuery,
) -> crate::db::Result<DecisionsLog> {
    if query.include_superseded && template != Template::Decisions {
        return Err(crate::db::StoreError::Invalid(format!(
            "include_superseded applies only to the decisions template, not {}",
            template.as_str()
        )));
    }
    if template == Template::Questions && query.filter.as_ref().is_some_and(|f| f.is_tag()) {
        return Err(crate::db::StoreError::Invalid(
            "a tag: filter applies to decisions only; questions carry no tag".to_string(),
        ));
    }
    if template == Template::Adr && query.filter.is_some() {
        return Err(crate::db::StoreError::Invalid(
            "a filter does not apply to the adr template".to_string(),
        ));
    }
    let sealed = |log: DecisionsLog| DecisionsLog {
        markdown: crate::export_seal::seal(&log.markdown),
        ..log
    };
    // The markdown files are committed, so they carry the seal CI checks
    // (card #1712); the JSONL form is read by jev, not committed.
    match template {
        Template::Decisions => export(store, query).map(sealed),
        Template::Questions => {
            crate::questions_log::export(store, &query.project, query.filter.as_ref()).map(sealed)
        }
        Template::DecisionsJsonl => export_jsonl(store, query),
        // Each file inside the bundle is sealed already.
        Template::Adr => crate::adr_log::export(store, query),
    }
}

/// Whether a decision is live (§6 of the design, D208): not deleted, no
/// `superseded_by`, and an outcome other than superseded, reverted or
/// abandoned. `done` and `carded` mean it was carried out and stay live.
pub fn is_live(memory: &Memory) -> bool {
    memory.deleted_at.is_none()
        && memory.superseded_by.is_none()
        && !matches!(
            memory.outcome.as_deref(),
            Some("superseded" | "reverted" | "abandoned")
        )
}

/// One `decisions_jsonl` line (D208 (5)), fields in this order.
#[derive(Debug, serde::Serialize)]
struct JsonlRow<'m> {
    number: Option<&'m str>,
    project: Option<&'m str>,
    date: Option<String>,
    title: Option<&'m str>,
    content: &'m str,
    rationale: Option<&'m str>,
    tag: Option<&'m str>,
    live: bool,
    outcome: Option<&'m str>,
    superseded_by: Option<&'m str>,
    answers: Vec<&'m str>,
}

/// Every non-sensitive, non-quarantined decision of `project`, superseded
/// and resolved ones included, one JSON object per line in log order.
fn export_jsonl(store: &Store<'_>, query: &DecisionsQuery) -> crate::db::Result<DecisionsLog> {
    let all = Memories::new(store).live_of_type("decision")?;
    let query = DecisionsQuery {
        include_superseded: true,
        ..query.clone()
    };
    let picked = select(&all, &query);
    let mut out = String::new();
    for memory in &picked {
        let row = JsonlRow {
            number: metadata_str(memory, "decision_ref"),
            project: memory.project.as_deref(),
            date: event_day(memory),
            title: metadata_str(memory, "title"),
            content: &memory.content,
            rationale: metadata_str(memory, "rationale"),
            tag: metadata_str(memory, "tag"),
            live: is_live(memory),
            outcome: memory.outcome.as_deref(),
            // Resolved from the exported rows only, as the markdown log
            // does: a hidden successor's ref never leaves the store.
            superseded_by: memory.superseded_by.as_deref().map(|id| {
                picked
                    .iter()
                    .find(|m| m.id == id)
                    .and_then(|m| metadata_str(m, "decision_ref"))
                    .unwrap_or(id)
            }),
            answers: memory
                .metadata
                .get("answers")
                .and_then(serde_json::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(serde_json::Value::as_str)
                .collect(),
        };
        let line = serde_json::to_string(&row)
            .map_err(|e| crate::db::StoreError::Invalid(format!("decisions_jsonl: {e}")))?;
        out.push_str(&line);
        out.push('\n');
    }
    Ok(DecisionsLog {
        markdown: out,
        rows: picked.len(),
    })
}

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
        .filter(|m| !crate::quarantine::is_quarantined(&m.metadata))
        .filter(|m| query.include_superseded || m.superseded_by.is_none())
        .filter(|m| {
            m.project
                .as_deref()
                .is_some_and(|p| p.trim().eq_ignore_ascii_case(query.project.trim()))
        })
        .filter(|m| {
            query
                .filter
                .as_ref()
                .is_none_or(|f| f.keeps(m, "decision_ref"))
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
pub(crate) fn ref_number(reference: &str) -> Option<(u32, String)> {
    prefixed_number('D', reference)
}

/// The number and any suffix of a `<prefix><n>` ref, as [`ref_number`]
/// reads a `D<n>` one; `Q` reads question refs.
pub(crate) fn prefixed_number(prefix: char, reference: &str) -> Option<(u32, String)> {
    let rest = reference.strip_prefix(prefix)?;
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    let number = rest[..digits].parse().ok()?;
    Some((number, rest[digits..].to_string()))
}

/// Render `decisions` (already in log order) as the project's log.
pub fn render(query: &DecisionsQuery, decisions: &[&Memory]) -> String {
    let mut out = format!("# Decisions: {}\n\n", cell(&query.project));
    out.push_str(&header_line(query, decisions));
    out.push('\n');
    out.push_str(GLOBAL_LINE);
    out.push_str("\n\n");
    if decisions.is_empty() {
        out.push_str("_No decisions recorded._\n");
        return out;
    }
    match query.include_superseded {
        true => out.push_str("| D | Date | Decision | Why | Status |\n|---|---|---|---|---|\n"),
        false => out.push_str("| D | Date | Decision | Why |\n|---|---|---|---|\n"),
    }
    for memory in decisions {
        out.push_str(&row(memory, decisions, query.include_superseded));
    }
    out
}

/// The header line that tells global numbers from legacy ones (D205 (4)).
pub const GLOBAL_LINE: &str =
    "D1001 and up are global; lower numbers are this project's legacy numbers.";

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
    let filter = query
        .filter
        .as_ref()
        .map(|f| format!(" {}", f.arg()))
        .unwrap_or_default();
    format!(
        "rusty-remind-me export --template {TEMPLATE} --project {}{filter}{superseded}",
        shell_quote(&query.project)
    )
}

/// `text` as one literal shell word. Plain words stay bare; anything else is
/// single-quoted (POSIX), or ANSI-C quoted (`$'...'`, bash and zsh) when it
/// holds a control character, so no line break reaches the Markdown line.
pub(crate) fn shell_quote(text: &str) -> String {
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
pub(crate) fn code_span(text: &str) -> String {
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

/// One public row (D1201): number, date, decision and why, plus the
/// status when the log keeps superseded rows.
fn row(memory: &Memory, all: &[&Memory], with_status: bool) -> String {
    let mut out = format!(
        "| {} | {} | {} | {} |",
        cell(metadata_str(memory, "decision_ref").unwrap_or(NONE)),
        cell(event_day(memory).as_deref().unwrap_or(NONE)),
        cell(&mask_pointers(title(memory))),
        cell(&mask_pointers(
            metadata_str(memory, "rationale").unwrap_or(NONE)
        )),
    );
    if with_status {
        out.push_str(&format!(" {} |", status_cell(memory, all)));
    }
    out.push('\n');
    out
}

/// The decision's event time (D177) as a UTC `YYYY-MM-DD`:
/// `metadata.occurred_at` (a span's `from`; a malformed value reads as
/// absent), else `valid_from`, else `metadata.date` when it is a calendar
/// day, else `created_at`. An imported entry keeps the day its source log
/// gave it, not the day it was imported: with none, it has no day (D182).
pub(crate) fn event_day(memory: &Memory) -> Option<String> {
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

/// Whether `text` is a calendar day written `YYYY-MM-DD`.
pub(crate) fn is_day(text: &str) -> bool {
    text.len() == 10 && chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").is_ok()
}

/// The UTC calendar day of an RFC 3339 time; the first ten characters of
/// anything else, so a malformed stamp still sorts and renders stably.
pub(crate) fn day(raw: &str) -> String {
    match DateTime::parse_from_rfc3339(raw) {
        Ok(t) => t.with_timezone(&Utc).format("%Y-%m-%d").to_string(),
        Err(_) => raw.chars().take(10).collect(),
    }
}

/// What the row decides: all of `content`, the statement the import
/// compares (D184, D185), never a display title; [`cell`] folds it onto one line.
fn title(memory: &Memory) -> &str {
    &memory.content
}

fn status(memory: &Memory) -> &str {
    match (memory.outcome.as_deref(), &memory.superseded_by) {
        (Some(outcome), _) => outcome,
        (None, Some(_)) => "superseded",
        (None, None) => "open",
    }
}

/// The status, and for a replaced row the replacement's number when the
/// log holds one: `superseded by D2`. Never a memory id (D1201).
fn status_cell(memory: &Memory, all: &[&Memory]) -> String {
    let status = cell(status(memory));
    let number = memory
        .superseded_by
        .as_deref()
        .and_then(|id| all.iter().find(|m| m.id == id))
        .and_then(|m| metadata_str(m, "decision_ref"));
    match number {
        Some(n) if status == "superseded" => format!("superseded by {}", cell(n)),
        Some(n) => format!("{status}, replaced by {}", cell(n)),
        None => status,
    }
}

pub(crate) fn metadata_str<'m>(memory: &'m Memory, key: &str) -> Option<&'m str> {
    memory
        .metadata
        .get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Pointer kinds a public file never shows (D1201, Q1043's default): the
/// id prefix and the readable placeholder that replaces the id.
const POINTERS: [(&str, &str); 7] = [
    ("cmsg_", "[message id]"),
    ("mem_", "[memory id]"),
    ("cap_", "[capture id]"),
    ("user_", "[user id]"),
    ("session_", "[session id]"),
    ("chan_", "[channel id]"),
    ("file_", "[file id]"),
];

/// Shortest id body masked: real ids are 26 to 46 characters, while field
/// names (`capture_id`, `session_id`) and test ids (`mem_lone`) are short.
const MIN_ID_BODY: usize = 16;

/// `text` as a public file shows it (D1201, D1203): every pointer id (a
/// [`POINTERS`] prefix, then at least [`MIN_ID_BODY`] letters and digits,
/// standing as its own word) becomes its placeholder, and every backup label
/// ([`is_backup_label`]) becomes `[backup]`. A code span holding only the
/// masked text loses its backticks. The stored text is untouched.
pub fn mask_pointers(text: &str) -> String {
    let id_char = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let ids = mask_with(text, |rest| next_pointer(rest, id_char));
    mask_with(&ids, next_backup)
}

/// Replace each `(offset, placeholder, length)` that `next` finds, widening
/// it over a pair of backticks that hold only it.
fn mask_with(text: &str, next: impl Fn(&str) -> Option<(usize, &'static str, usize)>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((at, label, len)) = next(rest) {
        let (mut start, mut end) = (at, at + len);
        if rest[..start].ends_with('`') && rest[end..].starts_with('`') {
            start -= 1;
            end += 1;
        }
        out.push_str(&rest[..start]);
        out.push_str(label);
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// The first backup label in `text`, as a whole word.
fn next_backup(text: &str) -> Option<(usize, &'static str, usize)> {
    let word_char = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
    let mut from = 0;
    while let Some(i) = text[from..].find(|c: char| c.is_ascii_alphabetic()) {
        let at = from + i;
        let end = text[at..]
            .find(|c: char| !word_char(c))
            .map_or(text.len(), |n| at + n);
        let starts_word = !text[..at].chars().next_back().is_some_and(word_char);
        // A sentence's full stop is not part of the name.
        let word = text[at..end].trim_end_matches('.');
        if starts_word && is_backup_label(word) {
            return Some((at, "[backup]", word.len()));
        }
        from = end.max(at + 1);
    }
    None
}

/// Whether `word` is a backup or snapshot name as `admin backup` and the
/// dialog passes write it, or a file kept under such a suffix
/// (`node.env.pre-profile-<stamp>`): a label (a letter, then letters, digits,
/// hyphens and dots), `-`, a compact UTC stamp `YYYYMMDDTHHMMSS` with optional
/// fraction digits and a `Z`, then optional `.ext` parts (`.engine`,
/// `.dialogs`). An ISO date (`2026-12-19`) or plain hyphenated word is not.
pub(crate) fn is_backup_label(word: &str) -> bool {
    let label_ok = |label: &str| {
        label.starts_with(|c: char| c.is_ascii_alphabetic())
            && label
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-.".contains(c))
    };
    let stamp_len = |rest: &str| -> Option<usize> {
        let b = rest.as_bytes();
        let digits = |from: usize| {
            b[from.min(b.len())..]
                .iter()
                .take_while(|c| c.is_ascii_digit())
                .count()
        };
        (digits(0) == 8 && b.get(8) == Some(&b'T')).then_some(())?;
        let time = digits(9);
        (time >= 6 && b.get(9 + time) == Some(&b'Z')).then_some(10 + time)
    };
    word.match_indices('-').any(|(dash, _)| {
        let rest = &word[dash + 1..];
        label_ok(&word[..dash])
            && stamp_len(rest).is_some_and(|n| {
                let tail = &rest[n..];
                tail.is_empty()
                    || tail.strip_prefix('.').is_some_and(|t| {
                        t.split('.').all(|part| {
                            !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric())
                        })
                    })
            })
    })
}

/// The first pointer id in `text`: its byte offset, placeholder and length.
fn next_pointer(
    text: &str,
    id_char: impl Fn(char) -> bool,
) -> Option<(usize, &'static str, usize)> {
    let mut from = 0;
    while from < text.len() {
        let found = POINTERS
            .iter()
            .filter_map(|(prefix, label)| {
                text[from..]
                    .find(prefix)
                    .map(|i| (from + i, *prefix, *label))
            })
            .min_by_key(|(i, _, _)| *i)?;
        let (at, prefix, label) = found;
        let starts_word = !text[..at].chars().next_back().is_some_and(&id_char);
        let body = text[at + prefix.len()..]
            .find(|c: char| !id_char(c))
            .unwrap_or(text.len() - at - prefix.len());
        let id_body = &text[at + prefix.len()..at + prefix.len() + body];
        if starts_word
            && id_body.len() >= MIN_ID_BODY
            && id_body.chars().all(|c| c.is_ascii_alphanumeric())
        {
            return Some((at, label, prefix.len() + body));
        }
        from = at + prefix.len();
    }
    None
}

/// Text safe inside a table cell: newlines folded to spaces, `|` escaped.
pub(crate) fn cell(text: &str) -> String {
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
            filter: None,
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
                filter: None,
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

    const MSG: &str = "cmsg_012spbR8vYb6jWVUuV6ALzxuFKrgpWmztBvZxxLurqZu24";
    const MEM: &str = "mem_6af73a8e794c43edb2f893d46ae09166";

    #[test]
    fn mask_pointers_replaces_ids_with_readable_placeholders() {
        assert_eq!(
            mask_pointers(&format!(
                "Nano said yes (thread message {MSG}, 2026-11-16)."
            )),
            "Nano said yes (thread message [message id], 2026-11-16)."
        );
        assert_eq!(
            mask_pointers(
                "by user_017VLiNhKozoDrKfnzzxWqhg and cap_25efcb67097d4a16befb08c9990935e6"
            ),
            "by [user id] and [capture id]"
        );
    }

    #[test]
    fn mask_pointers_takes_ids_at_either_end_and_in_code_spans() {
        assert_eq!(mask_pointers(MEM), "[memory id]");
        assert_eq!(mask_pointers(&format!("{MEM} first")), "[memory id] first");
        assert_eq!(mask_pointers(&format!("last {MSG}")), "last [message id]");
        assert_eq!(
            mask_pointers(&format!("see `{MEM}`, `{MSG}`.")),
            "see [memory id], [message id]."
        );
        // A code span holding more than the id keeps its backticks.
        assert_eq!(mask_pointers(&format!("`get {MEM}`")), "`get [memory id]`");
    }

    #[test]
    fn mask_pointers_replaces_backup_labels() {
        // Synthetic labels in the shapes `admin backup` and the dialog passes write.
        assert_eq!(
            mask_pointers("restored from manual-20990101T000000123456Z before the move"),
            "restored from [backup] before the move"
        );
        assert_eq!(
            mask_pointers("kept `pre-backfill-20990101T000000Z.dialogs` and backups/manual-20990101T000000Z.engine."),
            "kept [backup] and backups/[backup]."
        );
        assert_eq!(
            mask_pointers("nightly-20990101T000000.5Z"),
            "nightly-20990101T000000.5Z",
            "fraction is digits only"
        );
        assert_eq!(mask_pointers("nightly-20990101T000000500Z"), "[backup]");
        // A file kept under a backup suffix is masked whole, file name included.
        assert_eq!(
            mask_pointers("Backup node.env.pre-profile-20990101T000000Z. Purpose: x"),
            "Backup [backup]. Purpose: x"
        );
        assert_eq!(mask_pointers("x.manual-20990101T000000Z"), "[backup]");
    }

    #[test]
    fn mask_pointers_leaves_text_without_ids_unchanged() {
        for text in [
            "",
            "Keep one log; no ids here.",
            "Every row carries its `capture_id` and `session_id`.",
            "mem_lone, cap_gen_7 and mem_hidden_3 are test names",
            "xmem_6af73a8e794c43edb2f893d46ae09166 is not a word start",
            "dialogs.sqlite3 and docs.sqlite3 are design names",
            "naïve — unicode stays — mem_",
            "a well-known pre-release on 2026-12-19, at 2026-12-19T17:28:24Z",
            "manual-2026-12-19 and pre-backfill-run are not labels",
            "-20990101T000000Z has no label; manual-20990101T000000 has no Z",
            "1.manual-20990101T000000Z starts with a digit",
        ] {
            assert_eq!(mask_pointers(text), text);
        }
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
