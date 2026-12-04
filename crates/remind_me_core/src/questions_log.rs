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

use crate::db::memories::Memories;
use crate::db::Store;
use crate::decision_ref::Log;
use crate::decisions_log::{
    cell, code, code_span, day, event_day, is_live, metadata_str, shell_quote, DecisionsLog,
};
use crate::models::Memory;

/// The header line that tells global numbers from legacy ones.
pub const GLOBAL_LINE: &str =
    "Q1001 and up are global; lower numbers are this project's legacy numbers.";

/// Where a question stands.
#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Open,
    /// The refs (or ids) of the live decisions answering it.
    Answered(Vec<String>),
    Abandoned,
}

/// Read `project`'s questions and every live decision from `store`, and
/// render the list.
pub fn export(store: &Store<'_>, project: &str) -> crate::db::Result<DecisionsLog> {
    let memories = Memories::new(store);
    let questions = memories.live_of_type(Log::Question.kind())?;
    let decisions = memories.live_of_type("decision")?;
    Ok(render(project, &questions, &decisions))
}

/// Render `project`'s questions among `questions`, answered by `decisions`.
pub fn render(project: &str, questions: &[Memory], decisions: &[Memory]) -> DecisionsLog {
    let answering: Vec<&Memory> = decisions
        .iter()
        .filter(|d| is_live(d) && !d.sensitive)
        .filter(|d| !crate::quarantine::is_quarantined(&d.metadata))
        .collect();
    let mut rows: Vec<(State, Option<(u32, String)>, String, &Memory)> = questions
        .iter()
        .filter(|q| q.memory_type.as_deref() == Some(Log::Question.kind()))
        .filter(|q| q.deleted_at.is_none() && !q.sensitive)
        .filter(|q| !crate::quarantine::is_quarantined(&q.metadata))
        .filter(|q| in_project(q, project))
        .map(|q| {
            let number = metadata_str(q, Log::Question.key()).and_then(|r| Log::Question.parse(r));
            (state(q, &answering), number, q.created_at.clone(), q)
        })
        .collect();
    rows.sort_by(|a, b| {
        let group = |s: &State| match s {
            State::Open => 0,
            State::Answered(_) => 1,
            State::Abandoned => 2,
        };
        (group(&a.0), a.1.is_none(), &a.1, &a.2, &a.3.id).cmp(&(
            group(&b.0),
            b.1.is_none(),
            &b.1,
            &b.2,
            &b.3.id,
        ))
    });

    let mut out = format!("# Open questions: {}\n\n", cell(project));
    out.push_str(&header_line(project, rows.iter().map(|r| r.3)));
    out.push('\n');
    out.push_str(GLOBAL_LINE);
    out.push_str("\n\n");
    if rows.is_empty() {
        out.push_str("_No questions recorded._\n");
    }
    for (state, _, _, question) in &rows {
        out.push_str(&line(question, state));
    }
    DecisionsLog {
        markdown: out,
        rows: rows.len(),
    }
}

fn in_project(memory: &Memory, project: &str) -> bool {
    memory
        .project
        .as_deref()
        .is_some_and(|p| p.trim().eq_ignore_ascii_case(project.trim()))
}

/// The CLI command that renders this list.
pub fn command(project: &str) -> String {
    format!(
        "rusty-remind-me export --template questions --project {}",
        shell_quote(project)
    )
}

fn header_line<'m>(project: &str, questions: impl Iterator<Item = &'m Memory>) -> String {
    let when = match questions.map(|m| day(&m.updated_at)).max() {
        Some(newest) => format!(" on {newest}"),
        None => String::new(),
    };
    format!(
        "Generated from remind-me{when} by {}; do not hand-edit.",
        code_span(&command(project))
    )
}

/// `question`'s state against the live decisions in `answering`.
fn state(question: &Memory, answering: &[&Memory]) -> State {
    let by: Vec<String> = answering
        .iter()
        .filter(|d| answers(d, question))
        .map(|d| metadata_str(d, Log::Decision.key()).map_or_else(|| code(&d.id), cell))
        .collect();
    if !by.is_empty() {
        return State::Answered(by);
    }
    match question.outcome.as_deref() {
        Some(crate::kinds::QUESTION_OUTCOME) => State::Abandoned,
        _ => State::Open,
    }
}

/// Whether `decision`'s `answers` names `question`.
fn answers(decision: &Memory, question: &Memory) -> bool {
    let Some(held) =
        metadata_str(question, Log::Question.key()).and_then(|r| Log::Question.parse(r))
    else {
        return false;
    };
    let entries = decision
        .metadata
        .get("answers")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str);
    let own = decision.project.as_deref().unwrap_or_default();
    let global = held.0 >= crate::decision_ref::GLOBAL_START;
    entries.into_iter().any(|entry| {
        let entry = entry.trim();
        let (named, reference) = match entry.rsplit_once(char::is_whitespace) {
            Some((project, reference)) => (project.trim(), reference),
            None => (own, entry),
        };
        if Log::Question.parse(reference) != Some(held.clone()) {
            return false;
        }
        global || in_project(question, named)
    })
}

/// One list line: `- [ ] Q1004 (2026-12-03, y): <question> — options: …`
/// while open, `- [x] Q1004 → D1010` once answered, `- [x] Q1004 →
/// abandoned` when abandoned.
fn line(question: &Memory, state: &State) -> String {
    let reference =
        metadata_str(question, Log::Question.key()).map_or_else(|| code(&question.id), cell);
    match state {
        State::Answered(by) => format!("- [x] {reference} → {}\n", by.join(", ")),
        State::Abandoned => format!("- [x] {reference} → abandoned\n"),
        State::Open => {
            let mut when = Vec::new();
            if let Some(day) = event_day(question) {
                when.push(day);
            }
            if let Some(blocking) = metadata_str(question, "blocking") {
                when.push(cell(blocking));
            }
            let when = match when.is_empty() {
                true => String::new(),
                false => format!(" ({})", when.join(", ")),
            };
            let extras: Vec<String> = ["options", "interim", "recommend"]
                .into_iter()
                .filter_map(|key| {
                    metadata_str(question, key).map(|v| format!("{key}: {}", cell(v)))
                })
                .collect();
            let extras = match extras.is_empty() {
                true => String::new(),
                false => format!(" — {}", extras.join(" ")),
            };
            format!(
                "- [ ] {reference}{when}: {}{extras}\n",
                cell(&question.content)
            )
        }
    }
}
