//! The dashboard's Questions screen (card #1714, approved by Nano
//! 2026-12-07): every question in one of four groups, with the decisions
//! that answered it. Read-only; `GET /api/questions` serves it.
//!
//! A question's state follows the questions log exactly
//! ([`crate::questions_log`]), so the screen and OPEN_QUESTIONS.md never
//! disagree: *answered* while a live decision lists it in
//! `metadata.answers`, *abandoned* when resolved so, otherwise open. Open
//! ones split on `metadata.blocking`: `y` is [`QuestionGroup::Blocking`].
//!
//! Sensitive and quarantined questions, and answers from sensitive or
//! quarantined decisions, are left out, as from the log.

use crate::db::memories::Memories;
use crate::db::{Result, Store};
use crate::decision_ref::Log;
use crate::decisions_log::{event_day, metadata_str};
use crate::models::Memory;
use crate::questions_log::{answering, answers, listed, TextRefs};
use serde::Serialize;

/// Where a question sits on the screen. Ordered as the screen shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum QuestionGroup {
    /// Open, and marked blocking (`y`).
    Blocking,
    /// Open, and not marked blocking.
    Open,
    Answered,
    Abandoned,
}

/// How many questions each group holds. Every group is present, zero or not.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct GroupCounts {
    pub blocking: usize,
    pub open: usize,
    pub answered: usize,
    pub abandoned: usize,
}

impl GroupCounts {
    fn add(&mut self, group: QuestionGroup) {
        match group {
            QuestionGroup::Blocking => self.blocking += 1,
            QuestionGroup::Open => self.open += 1,
            QuestionGroup::Answered => self.answered += 1,
            QuestionGroup::Abandoned => self.abandoned += 1,
        }
    }
}

/// A memory named from the other side of an answer: its id and its number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RefLink {
    pub id: String,
    /// `decision_ref` or `question_ref`, such as `D1007` or `Q1004`.
    #[serde(rename = "ref")]
    pub reference: Option<String>,
}

/// One question as the screen shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QuestionEntry {
    pub id: String,
    pub content: String,
    /// `metadata.question_ref`, such as `Q1004`.
    pub question_ref: Option<String>,
    pub project: Option<String>,
    /// `metadata.blocking` as stored: `y` or `n`; `None` on legacy rows.
    pub blocking: Option<String>,
    pub group: QuestionGroup,
    /// The question's day, `YYYY-MM-DD`, as the log dates it.
    pub date: Option<String>,
    pub created_at: String,
    pub options: Option<String>,
    pub interim: Option<String>,
    pub recommend: Option<String>,
    /// The live decisions that answered it.
    pub answered_by: Vec<RefLink>,
}

/// The whole screen: counts, then every question in screen order.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct QuestionsView {
    pub counts: GroupCounts,
    pub questions: Vec<QuestionEntry>,
}

/// Which questions a view lists.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ViewQuery {
    /// Case-insensitive; `None` or blank is every project.
    pub project: Option<String>,
    /// `Some(true)`: only questions marked blocking; `Some(false)`: only
    /// those that are not; `None`: both.
    pub blocking: Option<bool>,
}

/// The screen `query` asks for, read from `store`.
pub fn view(store: &Store<'_>, query: &ViewQuery) -> Result<QuestionsView> {
    let memories = Memories::new(store);
    let questions = memories.live_of_type(Log::Question.kind())?;
    let decisions = memories.live_of_type("decision")?;
    Ok(view_of(&questions, &decisions, query))
}

/// [`view`] over `questions` and `decisions` already read.
pub fn view_of(questions: &[Memory], decisions: &[Memory], query: &ViewQuery) -> QuestionsView {
    let answering = answering(decisions);
    let ambiguous = TextRefs::ambiguous(questions);
    let mut entries: Vec<QuestionEntry> = questions
        .iter()
        .filter(|q| listed(q))
        .filter(|q| in_project(q, query.project.as_deref()))
        .filter(|q| query.blocking.is_none_or(|want| is_blocking(q) == want))
        .map(|q| entry(q, &answering, &ambiguous))
        .collect();
    entries.sort_by_cached_key(order_key);
    let mut counts = GroupCounts::default();
    for e in &entries {
        counts.add(e.group);
    }
    QuestionsView {
        counts,
        questions: entries,
    }
}

/// The questions among `questions` that `decision` answers, as links. The
/// Decisions screen shows them; sensitive or quarantined ones are left out.
pub fn answered_by(decision: &Memory, questions: &[Memory]) -> Vec<RefLink> {
    let ambiguous = TextRefs::ambiguous(questions);
    questions
        .iter()
        .filter(|q| listed(q) && answers(decision, q, &ambiguous))
        .map(|q| link(q, Log::Question))
        .collect()
}

fn entry(question: &Memory, answering: &[&Memory], ambiguous: &TextRefs) -> QuestionEntry {
    let answered_by: Vec<RefLink> = answering
        .iter()
        .filter(|d| answers(d, question, ambiguous))
        .map(|d| link(d, Log::Decision))
        .collect();
    let group = if !answered_by.is_empty() {
        QuestionGroup::Answered
    } else if question.outcome.as_deref() == Some(crate::kinds::QUESTION_OUTCOME) {
        QuestionGroup::Abandoned
    } else if is_blocking(question) {
        QuestionGroup::Blocking
    } else {
        QuestionGroup::Open
    };
    let text = |key: &str| metadata_str(question, key).map(str::to_string);
    QuestionEntry {
        id: question.id.clone(),
        content: question.content.clone(),
        question_ref: text(Log::Question.key()),
        project: question.project.clone(),
        blocking: text("blocking"),
        group,
        date: event_day(question),
        created_at: question.created_at.clone(),
        options: text("options"),
        interim: text("interim"),
        recommend: text("recommend"),
        answered_by,
    }
}

fn link(memory: &Memory, log: Log) -> RefLink {
    RefLink {
        id: memory.id.clone(),
        reference: metadata_str(memory, log.key()).map(str::to_string),
    }
}

fn is_blocking(question: &Memory) -> bool {
    metadata_str(question, "blocking").is_some_and(|b| b.trim().eq_ignore_ascii_case("y"))
}

fn in_project(memory: &Memory, project: Option<&str>) -> bool {
    let Some(project) = project.map(str::trim).filter(|p| !p.is_empty()) else {
        return true;
    };
    memory
        .project
        .as_deref()
        .is_some_and(|p| p.trim().eq_ignore_ascii_case(project))
}

/// Group, then numbered before unnumbered, by number, then oldest first.
fn order_key(e: &QuestionEntry) -> (QuestionGroup, bool, Option<(u32, String)>, String, String) {
    let number = e
        .question_ref
        .as_deref()
        .and_then(|r| Log::Question.parse(r));
    (
        e.group,
        number.is_none(),
        number,
        e.created_at.clone(),
        e.id.clone(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::engine::memories::MemoryRow;
    use crate::db::memories::NewMemory;
    use serde_json::{json, Value};

    fn memory(id: &str, kind: &str, project: &str, metadata: Value) -> Memory {
        let mut row = NewMemory::new(id, format!("text of {id}"), "2026-12-01T10:00:00Z");
        row.memory_type = kind.into();
        row.project = Some(project.to_string());
        row.metadata = metadata;
        MemoryRow::from_new(&row).to_memory()
    }

    fn question(id: &str, number: &str, blocking: &str) -> Memory {
        memory(
            id,
            "question",
            "remind-me",
            json!({ "question_ref": number, "blocking": blocking }),
        )
    }

    fn decision(id: &str, number: &str, answers: &[&str]) -> Memory {
        memory(
            id,
            "decision",
            "remind-me",
            json!({ "decision_ref": number, "rationale": "r", "answers": answers }),
        )
    }

    fn ids(view: &QuestionsView) -> Vec<&str> {
        view.questions.iter().map(|q| q.id.as_str()).collect()
    }

    fn fixture() -> (Vec<Memory>, Vec<Memory>) {
        let mut abandoned = question("gone", "Q1005", "y");
        abandoned.outcome = Some(crate::kinds::QUESTION_OUTCOME.to_string());
        let mut secret = question("secret", "Q1006", "y");
        secret.sensitive = true;
        let questions = vec![
            question("open-late", "Q1004", "n"),
            question("answered", "Q1001", "y"),
            question("block-late", "Q1003", "y"),
            question("block-early", "Q1002", "y"),
            abandoned,
            secret,
        ];
        let decisions = vec![decision("d1", "D1010", &["Q1001"])];
        (questions, decisions)
    }

    #[test]
    fn groups_come_blocking_open_answered_abandoned_each_by_number() {
        let (questions, decisions) = fixture();
        let view = view_of(&questions, &decisions, &ViewQuery::default());
        assert_eq!(
            ids(&view),
            ["block-early", "block-late", "open-late", "answered", "gone"]
        );
        assert_eq!(
            view.counts,
            GroupCounts {
                blocking: 2,
                open: 1,
                answered: 1,
                abandoned: 1
            }
        );
        let answered = &view.questions[3];
        assert_eq!(answered.group, QuestionGroup::Answered);
        assert_eq!(
            answered.answered_by,
            [RefLink {
                id: "d1".into(),
                reference: Some("D1010".into())
            }]
        );
    }

    #[test]
    fn a_question_reopens_when_its_answer_is_no_longer_live() {
        let (questions, mut decisions) = fixture();
        decisions[0].outcome = Some("reverted".into());
        let view = view_of(&questions, &decisions, &ViewQuery::default());
        let q = view.questions.iter().find(|q| q.id == "answered").unwrap();
        assert_eq!(q.group, QuestionGroup::Blocking);
        assert!(q.answered_by.is_empty());
    }

    #[test]
    fn a_sensitive_decision_answers_nothing_on_the_screen() {
        let (questions, mut decisions) = fixture();
        decisions[0].sensitive = true;
        let view = view_of(&questions, &decisions, &ViewQuery::default());
        assert_eq!(view.counts.answered, 0);
    }

    #[test]
    fn filters_by_blocking_and_project() {
        let (mut questions, decisions) = fixture();
        questions.push(memory(
            "elsewhere",
            "question",
            "Mill-Board",
            json!({ "question_ref": "Q1007", "blocking": "y" }),
        ));
        let blocking = ViewQuery {
            project: None,
            blocking: Some(true),
        };
        assert_eq!(
            ids(&view_of(&questions, &decisions, &blocking)),
            ["block-early", "block-late", "elsewhere", "answered", "gone"]
        );
        let not = ViewQuery {
            project: Some(" remind-me ".into()),
            blocking: Some(false),
        };
        assert_eq!(ids(&view_of(&questions, &decisions, &not)), ["open-late"]);
        let other = ViewQuery {
            project: Some("mill-board".into()),
            blocking: None,
        };
        assert_eq!(ids(&view_of(&questions, &decisions, &other)), ["elsewhere"]);
    }

    #[test]
    fn a_legacy_answer_matches_only_its_own_project() {
        let legacy = memory(
            "legacy",
            "question",
            "rusty_term",
            json!({ "question_ref": "Q49", "blocking": "n" }),
        );
        let own = decision("d-own", "D7", &["Q49"]);
        let named = decision("d-named", "D8", &["rusty_term Q49"]);
        let questions = [legacy];
        let view = view_of(
            &questions,
            &[own.clone(), named.clone()],
            &ViewQuery::default(),
        );
        assert_eq!(view.questions[0].answered_by.len(), 1);
        assert_eq!(view.questions[0].answered_by[0].id, "d-named");
        assert!(answered_by(&own, &questions).is_empty());
        assert_eq!(
            answered_by(&named, &questions)[0].reference.as_deref(),
            Some("Q49")
        );
    }

    #[test]
    fn a_legacy_ref_that_is_not_numbered_matches_its_exact_text_in_its_project() {
        let q = |id: &str, project: &str, r: &str| {
            memory(
                id,
                "question",
                project,
                json!({ "question_ref": r, "blocking": "n" }),
            )
        };
        let questions = [
            q("pt5", "Wheelhouse", "PT5"),
            q("mb1", "Wheelhouse", "Q-MB1"),
            q("pt50", "Wheelhouse", "PT50"),
            q("blank", "Wheelhouse", " "),
        ];
        let mut d = decision("d", "D1060", &["PT5", "Q-MB1", " "]);
        d.project = Some("Wheelhouse".into());
        let other = decision("o", "D9", &["PT5"]);
        let named = decision("n", "D10", &["Wheelhouse PT5"]);
        let hits = |dec: &Memory| -> Vec<String> {
            answered_by(dec, &questions)
                .iter()
                .filter_map(|l| l.reference.clone())
                .collect()
        };
        assert_eq!(hits(&d), ["PT5", "Q-MB1"]);
        assert!(hits(&other).is_empty());
        assert_eq!(hits(&named), ["PT5"]);
    }

    #[test]
    fn a_text_ref_two_questions_share_answers_neither() {
        let q = |id: &str, r: &str| {
            memory(
                id,
                "question",
                "Wheelhouse",
                json!({ "question_ref": r, "blocking": "y" }),
            )
        };
        let questions = [q("first", "PT5"), q("second", "PT5"), q("pt6", "PT6")];
        let mut d = decision("d", "D1060", &["PT5", "PT6"]);
        d.project = Some("Wheelhouse".into());
        let hits: Vec<String> = answered_by(&d, &questions)
            .iter()
            .filter_map(|l| l.reference.clone())
            .collect();
        assert_eq!(hits, ["PT6"]);
        let view = view_of(&questions, &[d], &ViewQuery::default());
        assert_eq!(view.counts.answered, 1);
        assert_eq!(view.counts.open + view.counts.blocking, 2);
    }

    #[test]
    fn no_questions_is_an_empty_view_with_every_count() {
        let view = view_of(&[], &[], &ViewQuery::default());
        assert!(view.questions.is_empty());
        assert_eq!(view.counts, GroupCounts::default());
        let json = serde_json::to_value(&view).unwrap();
        assert_eq!(
            json["counts"],
            json!({ "blocking": 0, "open": 0, "answered": 0, "abandoned": 0 })
        );
    }
}
