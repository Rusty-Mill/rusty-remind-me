//! Questions log export: one project's questions rendered as an
//! OPEN_QUESTIONS.md list (D205 (2), (4); D208 (4)).
//!
//! Read-only and one-way, like the decisions log: byte-identical for the
//! same memories, with no import. Open questions come first, then answered
//! ones, then abandoned ones, each group by number. A question's state is
//! derived, never stored: *answered* while a live decision lists it in
//! `metadata.answers`, *abandoned* when resolved so, otherwise *open*.
//!
//! An `answers` entry of Q1001 and up names a global question in any
//! project; a bare legacy `Q49` names Q49 of the decision's own project,
//! and `"<project> Q49"` another project's.
//!
//! The file is committed to public repos, so a line shows only the
//! question's number, date, blocking, text, options, interim and
//! recommendation, or what answered it (D1201). A question or answering
//! decision with no number shows `—`, never its memory id.

use std::collections::HashSet;

use crate::db::memories::Memories;
use crate::db::Store;
use crate::decision_ref::Log;
use crate::decisions_log::{
    cell, code_span, day, event_day, is_live, mask_pointers, metadata_str, shell_quote,
    DecisionsLog,
};
use crate::export_filter::ExportFilter;
use crate::models::Memory;

/// The header line that tells global numbers from legacy ones.
pub const GLOBAL_LINE: &str =
    "Q1001 and up are global; lower numbers are this project's legacy numbers.";

/// Placeholder for a missing number.
const NONE: &str = "—";

/// Where a question stands.
#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Open,
    /// The refs of the live decisions answering it (`—` for one with none).
    Answered(Vec<String>),
    Abandoned,
}

/// Read `project`'s questions and every live decision from `store`, and
/// render the list.
pub fn export(
    store: &Store<'_>,
    project: &str,
    filter: Option<&ExportFilter>,
) -> crate::db::Result<DecisionsLog> {
    let memories = Memories::new(store);
    let questions = memories.live_of_type(Log::Question.kind())?;
    let decisions = memories.live_of_type("decision")?;
    Ok(render(project, filter, &questions, &decisions))
}

/// Render `project`'s questions among `questions` that `filter` keeps,
/// answered by `decisions`.
pub fn render(
    project: &str,
    filter: Option<&ExportFilter>,
    questions: &[Memory],
    decisions: &[Memory],
) -> DecisionsLog {
    let answering = answering(decisions);
    let ambiguous = TextRefs::ambiguous(questions);
    let mut rows: Vec<(State, &Memory)> = questions
        .iter()
        .filter(|q| listed(q))
        .filter(|q| in_project(q, project))
        .filter(|q| filter.is_none_or(|f| f.keeps(q, Log::Question.key())))
        .map(|q| (state(q, &answering, &ambiguous), q))
        .collect();
    rows.sort_by_cached_key(|(state, q)| order_key(state, q));

    let mut out = format!("# Open questions: {}\n\n", cell(project));
    out.push_str(&header_line(project, filter, rows.iter().map(|r| r.1)));
    out.push('\n');
    out.push_str(GLOBAL_LINE);
    out.push_str("\n\n");
    if rows.is_empty() {
        out.push_str("_No questions recorded._\n");
    }
    for (state, question) in &rows {
        out.push_str(&line(question, state));
    }
    DecisionsLog {
        markdown: out,
        rows: rows.len(),
    }
}

/// The decisions whose `answers` count: live, not sensitive, not
/// quarantined. The Questions screen reads answered status by this rule too.
pub(crate) fn answering(decisions: &[Memory]) -> Vec<&Memory> {
    decisions
        .iter()
        .filter(|d| is_live(d) && !d.sensitive)
        .filter(|d| !crate::quarantine::is_quarantined(&d.metadata))
        .collect()
}

/// Whether a question may be listed at all: a question, not deleted,
/// sensitive or quarantined.
pub(crate) fn listed(question: &Memory) -> bool {
    question.memory_type.as_deref() == Some(Log::Question.kind())
        && question.deleted_at.is_none()
        && !question.sensitive
        && !crate::quarantine::is_quarantined(&question.metadata)
}

/// Where a question sorts: open, answered, then abandoned; numbered ones
/// first within each, by number and suffix; then `created_at` and id.
fn order_key(
    state: &State,
    question: &Memory,
) -> (u8, bool, Option<(u32, String)>, String, String) {
    let group = match state {
        State::Open => 0,
        State::Answered(_) => 1,
        State::Abandoned => 2,
    };
    let number = metadata_str(question, Log::Question.key()).and_then(|r| Log::Question.parse(r));
    (
        group,
        number.is_none(),
        number,
        question.created_at.clone(),
        question.id.clone(),
    )
}

fn in_project(memory: &Memory, project: &str) -> bool {
    memory
        .project
        .as_deref()
        .is_some_and(|p| p.trim().eq_ignore_ascii_case(project.trim()))
}

/// The CLI command that renders this list.
pub fn command(project: &str, filter: Option<&ExportFilter>) -> String {
    let filter = filter.map(|f| format!(" {}", f.arg())).unwrap_or_default();
    format!(
        "rusty-remind-me export --template questions --project {}{filter}",
        shell_quote(project)
    )
}

fn header_line<'m>(
    project: &str,
    filter: Option<&ExportFilter>,
    questions: impl Iterator<Item = &'m Memory>,
) -> String {
    let when = match questions.map(|m| day(&m.updated_at)).max() {
        Some(newest) => format!(" on {newest}"),
        None => String::new(),
    };
    format!(
        "Generated from remind-me{when} by {}; do not hand-edit.",
        code_span(&command(project, filter))
    )
}

/// `question`'s state against the live decisions in `answering`.
fn state(question: &Memory, answering: &[&Memory], ambiguous: &TextRefs) -> State {
    let by: Vec<String> = answering
        .iter()
        .filter(|d| answers(d, question, ambiguous))
        .map(|d| metadata_str(d, Log::Decision.key()).map_or_else(|| NONE.to_string(), cell))
        .collect();
    if !by.is_empty() {
        return State::Answered(by);
    }
    match question.outcome.as_deref() {
        Some(crate::kinds::QUESTION_OUTCOME) => State::Abandoned,
        _ => State::Open,
    }
}

/// Legacy question refs that are not `Q<n>` (Wheelhouse's `PT5`,
/// `Q-MB1`) held by more than one listed question of one project. Such
/// refs have no taken-number check, so two questions can share one; a
/// decision naming it then answers neither, and both stay open.
#[derive(Debug, Default)]
pub(crate) struct TextRefs(HashSet<(String, String)>);

impl TextRefs {
    /// The text refs among `questions` that more than one listed
    /// question of the same project holds.
    pub(crate) fn ambiguous(questions: &[Memory]) -> Self {
        let mut seen = HashSet::new();
        let mut twice = HashSet::new();
        for key in questions.iter().filter(|q| listed(q)).filter_map(text_key) {
            if !seen.insert(key.clone()) {
                twice.insert(key);
            }
        }
        Self(twice)
    }

    fn holds(&self, question: &Memory) -> bool {
        text_key(question).is_some_and(|key| self.0.contains(&key))
    }
}

/// `(project, ref)` for a question whose ref is not `Q<n>`, the project
/// lowercased as [`in_project`] compares it.
fn text_key(question: &Memory) -> Option<(String, String)> {
    let stored = metadata_str(question, Log::Question.key())?.trim();
    if stored.is_empty() || Log::Question.parse(stored).is_some() {
        return None;
    }
    let project = question.project.as_deref().unwrap_or_default();
    Some((project.trim().to_ascii_lowercase(), stored.to_string()))
}

/// Whether `decision`'s `answers` names `question`. A numbered ref
/// (`Q49`, `Q1004`) matches by number; a legacy ref that is not `Q<n>`
/// matches the same text exactly, in the question's own project, unless
/// another question there holds it too (`ambiguous`).
pub(crate) fn answers(decision: &Memory, question: &Memory, ambiguous: &TextRefs) -> bool {
    let Some(stored) = metadata_str(question, Log::Question.key())
        .map(str::trim)
        .filter(|r| !r.is_empty())
    else {
        return false;
    };
    let held = Log::Question.parse(stored);
    let entries = decision
        .metadata
        .get("answers")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str);
    let own = decision.project.as_deref().unwrap_or_default();
    let global = held
        .as_ref()
        .is_some_and(|(n, _)| *n >= Log::Question.start());
    entries.into_iter().any(|entry| {
        let (named, reference) = crate::decision_ref::answer_ref(entry);
        let named = named.unwrap_or(own);
        let same = match &held {
            Some(h) => Log::Question.parse(reference).as_ref() == Some(h),
            None => reference.trim() == stored && !ambiguous.holds(question),
        };
        same && (global || in_project(question, named))
    })
}

/// The blocking cell: `y` or `n`, followed by ` until <condition>` when
/// the question carries `blocking_until` (D1180).
fn blocking_cell(question: &Memory) -> Option<String> {
    let blocking = metadata_str(question, "blocking")?;
    Some(match metadata_str(question, "blocking_until") {
        Some(until) => cell(&format!("{blocking} until {until}")),
        None => cell(blocking),
    })
}

/// One list line: `- [ ] Q1004 (2026-12-03, y): <question> — options: …`
/// while open, `- [x] Q1004 → D1010` once answered, `- [x] Q1004 →
/// abandoned` when abandoned.
fn line(question: &Memory, state: &State) -> String {
    let reference =
        metadata_str(question, Log::Question.key()).map_or_else(|| NONE.to_string(), cell);
    match state {
        State::Answered(by) => format!("- [x] {reference} → {}\n", by.join(", ")),
        State::Abandoned => format!("- [x] {reference} → abandoned\n"),
        State::Open => {
            let mut when = Vec::new();
            if let Some(day) = event_day(question) {
                when.push(day);
            }
            if let Some(blocking) = blocking_cell(question) {
                when.push(blocking);
            }
            let when = match when.is_empty() {
                true => String::new(),
                false => format!(" ({})", when.join(", ")),
            };
            let extras: Vec<String> = ["options", "interim", "recommend"]
                .into_iter()
                .filter_map(|key| {
                    metadata_str(question, key)
                        .map(|v| format!("{key}: {}", cell(&mask_pointers(v))))
                })
                .collect();
            let extras = match extras.is_empty() {
                true => String::new(),
                false => format!(" — {}", extras.join(" ")),
            };
            format!(
                "- [ ] {reference}{when}: {}{extras}\n",
                cell(&mask_pointers(&question.content))
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(metadata: serde_json::Value) -> Memory {
        let new = crate::db::memories::NewMemory::new("q", "Who owns it?", "2026-11-20T00:00:00Z");
        let mut memory = crate::db::memory_row::MemoryRow::from_new(&new).to_memory();
        memory.metadata = metadata;
        memory
    }

    #[test]
    fn blocking_until_renders_after_the_blocking_value() {
        let open = question(serde_json::json!({
            "question_ref": "Q3", "blocking": "n", "blocking_until": "Phase 3"
        }));
        assert!(line(&open, &State::Open).contains(", n until Phase 3): Who owns it?"));
    }

    #[test]
    fn without_blocking_until_the_line_is_unchanged() {
        let open = question(serde_json::json!({ "question_ref": "Q3", "blocking": "n" }));
        let rendered = line(&open, &State::Open);
        assert!(rendered.contains(", n): Who owns it?"), "{rendered}");
        assert!(!rendered.contains("until"));
    }

    #[test]
    fn answered_lines_ignore_blocking_until() {
        let answered = question(serde_json::json!({
            "question_ref": "Q14", "blocking": "n", "blocking_until": "passthrough is built"
        }));
        assert_eq!(
            line(&answered, &State::Answered(vec!["D23".into()])),
            "- [x] Q14 → D23\n"
        );
    }
}
