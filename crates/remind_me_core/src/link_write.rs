//! The one transaction that adds or removes a record link (card #1910,
//! `docs/design/record-links.md`, "Write time").
//!
//! A link and its mirror commit together or not at all. The mirrors are the
//! older fields readers still use: `superseded_by` for `supersedes`, and the
//! question number in the decision's `metadata.answers` for `answers`.
//! [`drift`] reports a link whose mirror is missing, so a parity check can
//! catch a writer that bypassed this function.
//!
//! Joins the caller's transaction when one is open, so a memory write and its
//! links can land together or not at all.
//!
//! Core only: no tool arguments, no backfill, no read-side filtering of
//! hidden endpoints (that is [`crate::links::visible_links`]).

use crate::db::links::{Link, Links, NewLink};
use crate::db::memories::Memories;
use crate::db::{Store, StoreError};
use crate::decision_ref::Log;
use crate::links::{validate, Invalid, Rel};
use crate::models::Memory;
use crate::questions_log::{self, TextRefs};
use serde_json::{json, Value};

const ANSWERS: &str = "answers";
const QUESTION_REF: &str = "question_ref";
const DECISION: &str = "decision";
const QUESTION: &str = "question";

/// A link to add. `at` stamps the link and any mirror it writes.
#[derive(Debug, Clone)]
pub struct Request<'a> {
    pub from: &'a str,
    pub rel: &'a str,
    pub to: &'a str,
    pub written_by: &'a str,
    pub note: Option<&'a str>,
    pub at: &'a str,
}

/// Why a link was not written. Nothing is written in any of these cases.
#[derive(Debug)]
pub enum LinkError {
    Invalid(Invalid),
    /// An end names no live record.
    MissingEnd(String),
    /// `answers` joins a decision to a numbered question.
    NotAnAnswer(String),
    /// Undoing a supersession goes through the update that made it.
    SupersessionStays,
    Store(StoreError),
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LinkError::Invalid(e) => e.fmt(f),
            LinkError::MissingEnd(id) => write!(f, "no live record {id:?} to link"),
            LinkError::NotAnAnswer(why) => write!(f, "not a decision answering a question: {why}"),
            LinkError::SupersessionStays => f.write_str(
                "a supersedes link is removed by undoing the supersession, not on its own",
            ),
            LinkError::Store(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for LinkError {}

impl From<StoreError> for LinkError {
    fn from(e: StoreError) -> Self {
        LinkError::Store(e)
    }
}

impl From<Invalid> for LinkError {
    fn from(e: Invalid) -> Self {
        LinkError::Invalid(e)
    }
}

fn live(store: &Store<'_>, id: &str) -> Result<Memory, LinkError> {
    Memories::new(store)
        .get_live(id)?
        .ok_or_else(|| LinkError::MissingEnd(id.to_string()))
}

/// The `answers` entry that names `question`, as the readers resolve it
/// (`questions_log::answers`): a global number (Q1001 and up) stands alone;
/// a legacy number is qualified with the question's own project, so it never
/// reads as the same number in the decision's project. A question without a
/// number, or a legacy one without a project, has no exact entry: refused.
fn mirror_entry(question: &Memory) -> Result<String, LinkError> {
    let refuse = |why: &str| LinkError::NotAnAnswer(format!("{}: {why}", question.id));
    if question.memory_type.as_deref() != Some(QUESTION) {
        return Err(refuse("not a question"));
    }
    let stored = question
        .metadata
        .get(QUESTION_REF)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .ok_or_else(|| refuse("no question number"))?;
    let (number, _) = Log::Question
        .parse(stored)
        .ok_or_else(|| refuse("its ref is not Q<number>, so no exact entry exists"))?;
    if number >= Log::Question.start() {
        return Ok(stored.to_string());
    }
    match question.project.as_deref().map(str::trim) {
        Some(p) if !p.is_empty() => Ok(format!("{p} {stored}")),
        _ => Err(refuse("a legacy number needs the question's project")),
    }
}

/// Whether the readers count `decision` as answering `question`.
fn answered_by(decision: &Memory, question: &Memory) -> bool {
    questions_log::answers(decision, question, &TextRefs::default())
}

/// `decision`'s `answers` entries minus those that name `question`.
fn answers_without(decision: &Memory, question: &Memory) -> Vec<String> {
    answers_of(decision)
        .into_iter()
        .filter(|entry| {
            let probe = Memory {
                metadata: json!({ ANSWERS: [entry] }),
                ..decision.clone()
            };
            !answered_by(&probe, question)
        })
        .collect()
}

fn answers_of(decision: &Memory) -> Vec<String> {
    decision
        .metadata
        .get(ANSWERS)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect()
}

fn with_answers(decision: &Memory, answers: Vec<String>) -> Value {
    let mut metadata = match &decision.metadata {
        Value::Object(_) => decision.metadata.clone(),
        _ => json!({}),
    };
    metadata[ANSWERS] = json!(answers);
    metadata
}

fn check_answer_ends(decision: &Memory, question: &Memory) -> Result<String, LinkError> {
    if decision.memory_type.as_deref() != Some(DECISION) {
        return Err(LinkError::NotAnAnswer(format!(
            "{} is not a decision",
            decision.id
        )));
    }
    mirror_entry(question)
}

/// Add the link and write its mirror in one transaction. The new link's row
/// id, or `None` when that exact link already existed (nothing changes).
///
/// # Errors
///
/// [`LinkError`] naming why; nothing is written.
pub fn add(store: &Store<'_>, req: &Request<'_>) -> Result<Option<i64>, LinkError> {
    let rel = validate(req.from, req.rel, req.to)?;
    store.atomically(|s| {
        let from = live(s, req.from)?;
        let to = live(s, req.to)?;
        let mirror = match rel {
            Rel::Answers => Some(check_answer_ends(&from, &to)?),
            _ => None,
        };
        let new = NewLink {
            from_id: req.from,
            rel: rel.as_str(),
            to_id: req.to,
            created_at: req.at,
            written_by: req.written_by,
            note: req.note,
        };
        let Some(id) = Links::new(s).insert(&new)? else {
            return Ok(None);
        };
        let memories = Memories::new(s);
        match (rel, mirror) {
            (Rel::Supersedes, _) => memories.set_superseded_by(req.to, req.from, Some(req.at))?,
            (Rel::Answers, Some(entry)) if !answered_by(&from, &to) => {
                let mut held = answers_of(&from);
                held.push(entry);
                memories.set_metadata_local(req.from, &with_answers(&from, held), req.at)?;
            }
            _ => {}
        }
        Ok(Some(id))
    })
}

/// Remove the link and its mirror in one transaction. Whether one was removed.
///
/// A `supersedes` link is not removed here: undoing a supersession is the
/// update path's job, and it leaves the link's history intact.
///
/// # Errors
///
/// [`LinkError`] naming why; nothing is written.
pub fn remove(
    store: &Store<'_>,
    from: &str,
    rel: &str,
    to: &str,
    at: &str,
) -> Result<bool, LinkError> {
    let rel = validate(from, rel, to)?;
    if rel == Rel::Supersedes {
        return Err(LinkError::SupersessionStays);
    }
    store.atomically(|s| {
        if !Links::new(s).remove(from, rel.as_str(), to)? {
            return Ok(false);
        }
        if rel == Rel::Answers {
            let memories = Memories::new(s);
            if let (Some(decision), Some(question)) =
                (memories.get_live(from)?, memories.get_live(to)?)
            {
                let kept = answers_without(&decision, &question);
                memories.set_metadata_local(from, &with_answers(&decision, kept), at)?;
            }
        }
        Ok(true)
    })
}

/// Make `decision_id`'s `metadata.answers` exactly the entries for `questions`,
/// dropping any other, including entries no link backs yet (a store before
/// backfill). For replacing the `answers` relation. Call inside the editing
/// transaction.
///
/// # Errors
///
/// [`LinkError`] if a question has no exact entry, or the store fails.
pub(crate) fn set_answers(
    store: &Store<'_>,
    decision_id: &str,
    questions: &[String],
    at: &str,
) -> Result<(), LinkError> {
    let memories = Memories::new(store);
    let Some(decision) = memories.get_live(decision_id)? else {
        return Ok(());
    };
    let mut entries = Vec::new();
    for id in questions {
        let question = live(store, id)?;
        let entry = mirror_entry(&question)?;
        if !entries.contains(&entry) {
            entries.push(entry);
        }
    }
    if entries != answers_of(&decision) {
        memories.set_metadata_local(decision_id, &with_answers(&decision, entries), at)?;
    }
    Ok(())
}

/// Put back any `answers` mirror entry `decision_id`'s links call for: an edit
/// that replaced the decision's metadata wholesale drops them, and the links
/// stay the truth. Call inside the editing transaction.
///
/// # Errors
///
/// The store's error if a read or write fails.
pub(crate) fn restore_answers(
    store: &Store<'_>,
    decision_id: &str,
    at: &str,
) -> Result<(), StoreError> {
    let memories = Memories::new(store);
    let Some(decision) = memories.get_live(decision_id)? else {
        return Ok(());
    };
    if decision.memory_type.as_deref() != Some(DECISION) {
        return Ok(());
    }
    let mut held = answers_of(&decision);
    let mut changed = false;
    for link in Links::new(store).from(decision_id, Some(Rel::Answers.as_str()))? {
        let Some(question) = memories.get_live(&link.to_id)? else {
            continue;
        };
        let probe = Memory {
            metadata: with_answers(&decision, held.clone()),
            ..decision.clone()
        };
        if answered_by(&probe, &question) {
            continue;
        }
        if let Ok(entry) = mirror_entry(&question) {
            held.push(entry);
            changed = true;
        }
    }
    if changed {
        memories.set_metadata_local(decision_id, &with_answers(&decision, held), at)?;
    }
    Ok(())
}

/// Take a question's `answers` mirror out of every decision that links to it,
/// before the question is deleted. Call inside the deleting transaction.
///
/// # Errors
///
/// The store's error if a read or write fails.
pub(crate) fn detach_question(
    store: &Store<'_>,
    question_id: &str,
    at: &str,
) -> Result<(), StoreError> {
    let memories = Memories::new(store);
    let Some(question) = memories.get_live(question_id)? else {
        return Ok(());
    };
    for l in Links::new(store).to(question_id, Some(Rel::Answers.as_str()))? {
        let Some(decision) = memories.get_live(&l.from_id)? else {
            continue;
        };
        let kept = answers_without(&decision, &question);
        if kept.len() != answers_of(&decision).len() {
            memories.set_metadata_local(&l.from_id, &with_answers(&decision, kept), at)?;
        }
    }
    Ok(())
}

/// A link whose mirror is missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drift {
    pub from: String,
    pub rel: String,
    pub to: String,
    pub why: &'static str,
}

/// Why `link` and its ends disagree, if they do: an end that is not a live
/// record, or a mirror that is missing.
fn disagreement(store: &Store<'_>, l: &Link) -> Result<Option<&'static str>, StoreError> {
    let memories = Memories::new(store);
    let (Some(from), Some(to)) = (memories.get_live(&l.from_id)?, memories.get_live(&l.to_id)?)
    else {
        return Ok(Some("an end is not a live record"));
    };
    Ok(match Rel::parse(&l.rel) {
        Some(Rel::Supersedes) if to.superseded_by.as_deref() != Some(l.from_id.as_str()) => {
            Some("superseded_by does not point at the superseder")
        }
        Some(Rel::Answers) if !answered_by(&from, &to) => {
            Some("metadata.answers does not name the question")
        }
        _ => None,
    })
}

fn collect(store: &Store<'_>, links: Vec<Link>) -> Result<Vec<Drift>, StoreError> {
    let mut out = Vec::new();
    for l in links {
        if let Some(why) = disagreement(store, &l)? {
            out.push(Drift {
                from: l.from_id,
                rel: l.rel,
                to: l.to_id,
                why,
            });
        }
    }
    Ok(out)
}

/// Links leaving `from_ids` whose mirror disagrees. Records with no link are
/// not drift: filling those in is the backfill's job.
///
/// # Errors
///
/// The store's error if a read fails.
pub fn drift(store: &Store<'_>, from_ids: &[String]) -> Result<Vec<Drift>, StoreError> {
    let links = Links::new(store);
    let mut found = Vec::new();
    for id in from_ids {
        found.extend(links.from(id, None)?);
    }
    collect(store, found)
}

/// The parity check: every link in the store, so a link left dangling by a
/// delete that bypassed [`crate::db::queries::delete_memory`] (a sync-delivered
/// tombstone, say) is found too.
///
/// # Errors
///
/// The store's error if a read fails.
pub fn parity(store: &Store<'_>) -> Result<Vec<Drift>, StoreError> {
    collect(store, Links::new(store).all()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::memories::NewMemory;
    use crate::db::Database;

    const T: &str = "2026-12-27T00:00:00+00:00";
    const T2: &str = "2026-12-27T01:00:00+00:00";

    fn add_memory(store: &Store<'_>, id: &str, kind: &str, metadata: Value) {
        let row = NewMemory {
            memory_type: kind.to_string(),
            metadata,
            ..NewMemory::new(id, format!("{id} text"), T)
        };
        Memories::new(store).insert(&row).unwrap();
    }

    fn req<'a>(from: &'a str, rel: &'a str, to: &'a str) -> Request<'a> {
        Request {
            from,
            rel,
            to,
            written_by: "test",
            note: None,
            at: T2,
        }
    }

    fn db() -> Database {
        let db = Database::open_in_memory().unwrap();
        {
            let s = db.store();
            add_memory(&s, "d1", "decision", json!({}));
            add_memory(&s, "d2", "decision", json!({}));
            add_memory(&s, "q1", "question", json!({ "question_ref": "Q1048" }));
            add_memory(&s, "q0", "question", json!({}));
            add_memory(&s, "f1", "fact", json!({}));
        }
        db
    }

    #[test]
    fn an_answers_link_mirrors_into_the_decision_and_is_undone_with_it() {
        let db = db();
        let s = db.store();
        assert!(add(&s, &req("d1", "answers", "q1")).unwrap().is_some());
        let d = Memories::new(&s).get_live("d1").unwrap().unwrap();
        assert_eq!(answers_of(&d), ["Q1048"]);
        assert_eq!(
            add(&s, &req("d1", "answers", "q1")).unwrap(),
            None,
            "already there"
        );
        assert_eq!(
            answers_of(&Memories::new(&s).get_live("d1").unwrap().unwrap()),
            ["Q1048"]
        );
        assert!(drift(&s, &["d1".into()]).unwrap().is_empty());

        assert!(remove(&s, "d1", "answers", "q1", T2).unwrap());
        let d = Memories::new(&s).get_live("d1").unwrap().unwrap();
        assert!(answers_of(&d).is_empty());
        assert!(
            !remove(&s, "d1", "answers", "q1", T2).unwrap(),
            "nothing left"
        );
    }

    #[test]
    fn a_supersedes_link_sets_superseded_by_and_stays_until_the_supersession_is_undone() {
        let db = db();
        let s = db.store();
        add(&s, &req("d2", "supersedes", "d1")).unwrap();
        let old = Memories::new(&s).get_live("d1").unwrap().unwrap();
        assert_eq!(old.superseded_by.as_deref(), Some("d2"));
        assert!(drift(&s, &["d2".into()]).unwrap().is_empty());
        assert!(matches!(
            remove(&s, "d2", "supersedes", "d1", T2),
            Err(LinkError::SupersessionStays)
        ));
        assert_eq!(Links::new(&s).from("d2", None).unwrap().len(), 1);
    }

    #[test]
    fn a_refused_link_writes_nothing_not_even_the_row() {
        let db = db();
        let s = db.store();
        for (from, rel, to) in [
            ("d1", "answers", "q0"),    // question without a number
            ("f1", "answers", "q1"),    // not a decision
            ("d1", "answers", "f1"),    // not a question
            ("d1", "answers", "ghost"), // no such record
            ("d1", "answers", "d1"),    // itself
            ("d1", "likes", "q1"),      // unknown relation
        ] {
            assert!(add(&s, &req(from, rel, to)).is_err(), "{from} {rel} {to}");
        }
        assert!(Links::new(&s).from("d1", None).unwrap().is_empty());
        let d = Memories::new(&s).get_live("d1").unwrap().unwrap();
        assert!(answers_of(&d).is_empty());
    }

    #[test]
    fn a_failing_mirror_rolls_the_link_back() {
        let db = db();
        let s = db.store();
        // A dialog row refuses to be superseded: the link row must not survive.
        let row = NewMemory {
            category: crate::models::DIALOG_CATEGORY.to_string(),
            ..NewMemory::new("dlg", "dialog text", T)
        };
        Memories::new(&s).insert(&row).unwrap();
        assert!(add(&s, &req("d2", "supersedes", "dlg")).is_err());
        assert!(
            Links::new(&s).from("d2", None).unwrap().is_empty(),
            "rolled back"
        );
    }

    #[test]
    fn deleting_a_record_drops_its_links_both_ways() {
        let db = db();
        let s = db.store();
        add(&s, &req("d1", "answers", "q1")).unwrap();
        add(&s, &req("d1", "relates_to", "d2")).unwrap();
        assert!(crate::db::queries::delete_memory(&s, "d1").unwrap());
        assert!(Links::new(&s).to("q1", None).unwrap().is_empty());
        assert!(Links::new(&s).to("d2", None).unwrap().is_empty());
    }

    fn add_in(store: &Store<'_>, id: &str, kind: &str, project: &str, metadata: Value) {
        let row = NewMemory {
            memory_type: kind.to_string(),
            metadata,
            project: Some(project.to_string()),
            ..NewMemory::new(id, format!("{id} text"), T)
        };
        Memories::new(store).insert(&row).unwrap();
    }

    #[test]
    fn a_legacy_number_is_qualified_so_projects_never_share_a_mirror() {
        let db = Database::open_in_memory().unwrap();
        let s = db.store();
        add_in(&s, "da", "decision", "A", json!({ "answers": ["Q49"] }));
        add_in(&s, "qa", "question", "A", json!({ "question_ref": "Q49" }));
        add_in(&s, "qb", "question", "B", json!({ "question_ref": "Q49" }));
        let get = |id: &str| Memories::new(&s).get_live(id).unwrap().unwrap();
        // A's own bare Q49 already answers A/Q49, not B/Q49.
        assert!(answered_by(&get("da"), &get("qa")));
        assert!(!answered_by(&get("da"), &get("qb")));

        add(&s, &req("da", "answers", "qa")).unwrap();
        assert_eq!(
            answers_of(&get("da")),
            ["Q49"],
            "already answered: no duplicate"
        );
        add(&s, &req("da", "answers", "qb")).unwrap();
        assert_eq!(answers_of(&get("da")), ["Q49", "B Q49"]);
        assert!(drift(&s, &["da".into()]).unwrap().is_empty());

        // Removing B's edge keeps A's.
        assert!(remove(&s, "da", "answers", "qb", T2).unwrap());
        assert_eq!(answers_of(&get("da")), ["Q49"]);
        assert!(answered_by(&get("da"), &get("qa")));
        assert!(!answered_by(&get("da"), &get("qb")));
    }

    #[test]
    fn a_question_with_no_exact_entry_is_refused() {
        let db = Database::open_in_memory().unwrap();
        let s = db.store();
        add_in(&s, "d", "decision", "A", json!({}));
        add_in(
            &s,
            "txt",
            "question",
            "A",
            json!({ "question_ref": "Q-MB1" }),
        );
        add_memory(&s, "noproj", "question", json!({ "question_ref": "Q49" }));
        for q in ["txt", "noproj"] {
            assert!(matches!(
                add(&s, &req("d", "answers", q)),
                Err(LinkError::NotAnAnswer(_))
            ));
        }
        assert!(Links::new(&s).from("d", None).unwrap().is_empty());
    }

    #[test]
    fn deleting_the_question_takes_its_mirror_out_and_keeps_the_rest() {
        let db = Database::open_in_memory().unwrap();
        let s = db.store();
        add_in(&s, "d", "decision", "A", json!({ "answers": ["Q1050"] }));
        add_in(
            &s,
            "q1",
            "question",
            "A",
            json!({ "question_ref": "Q1048" }),
        );
        add_in(
            &s,
            "q2",
            "question",
            "A",
            json!({ "question_ref": "Q1050" }),
        );
        add(&s, &req("d", "answers", "q1")).unwrap();
        let get = |id: &str| Memories::new(&s).get_live(id).unwrap().unwrap();
        assert_eq!(answers_of(&get("d")), ["Q1050", "Q1048"]);

        assert!(crate::db::queries::delete_memory(&s, "q1").unwrap());
        assert_eq!(answers_of(&get("d")), ["Q1050"], "unrelated answer kept");
        assert!(Links::new(&s).from("d", None).unwrap().is_empty());
        assert!(Links::new(&s).to("q1", None).unwrap().is_empty());
        assert!(drift(&s, &["d".into()]).unwrap().is_empty());
    }

    #[test]
    fn a_question_removed_around_delete_memory_leaves_a_dangling_link_the_parity_check_finds() {
        let db = db();
        let s = db.store();
        add(&s, &req("d1", "answers", "q1")).unwrap();
        assert!(parity(&s).unwrap().is_empty());
        // What a sync-delivered tombstone does: the row goes, the link stays.
        assert!(Memories::new(&s).delete_live("q1", Some(T2)).unwrap());
        let found = parity(&s).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].why, "an end is not a live record");
    }

    #[test]
    fn drift_reports_a_link_written_around_this_function() {
        let db = db();
        let s = db.store();
        Links::new(&s)
            .insert(&NewLink {
                from_id: "d1",
                rel: "answers",
                to_id: "q1",
                created_at: T,
                written_by: "raw",
                note: None,
            })
            .unwrap();
        let found = drift(&s, &["d1".into()]).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].why, "metadata.answers does not name the question");
    }
}
