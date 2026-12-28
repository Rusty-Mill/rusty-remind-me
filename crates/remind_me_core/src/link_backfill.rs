//! Dry run of the link backfill (card #1910, `docs/design/record-links.md`,
//! "Backfill"): what links the older fields imply, counted and digested,
//! with nothing written. Core only: no apply, no undo, no command.
//!
//! Sources, per relation:
//! - `answers`: each decision's `metadata.answers` entry, resolved to a
//!   question the way the readers do (`questions_log::answers`).
//! - `supersedes`: `superseded_by` on a record, as the edge from the
//!   superseder to it.
//! - `from_dialog`: `source_capture_id` on a record, and `capture_id` on a
//!   capture's summary, as an edge to each dialog of that capture.
//!
//! An entry that names nothing is *dangling*; one that names several
//! questions is *ambiguous*. Neither yields an edge, and an apply would
//! refuse the whole run while any dangling target remains.

use crate::db::links::Links;
use crate::db::memories::Memories;
use crate::db::{Result, Store};
use crate::decision_ref::Log;
use crate::links::Rel;
use crate::models::Memory;
use crate::questions_log::{self, TextRefs};
use serde::Serialize;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

const EXAMPLES: usize = 20;

/// A source entry that yields no edge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Skipped {
    /// `dangling` (names nothing), `ambiguous` (names several) or `invalid`
    /// (malformed, a self-link, or ends of different kinds).
    pub kind: &'static str,
    pub from: String,
    pub rel: &'static str,
    /// What it named, or why it is invalid.
    pub entry: String,
}

/// What a backfill would do. Edges are `(from, rel, to)`, sorted.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Plan {
    /// Edges that would be inserted.
    pub would_add: BTreeMap<&'static str, usize>,
    /// Edges the sources imply that already exist (an apply leaves them).
    pub existing: BTreeMap<&'static str, usize>,
    pub dangling: usize,
    pub ambiguous: usize,
    pub invalid: usize,
    /// The first few of each kind, for the report.
    pub examples: Vec<Skipped>,
    /// sha256 over the sorted edges that would be inserted, as a JSON list of
    /// `[from, rel, to]`: an apply names it, so it cannot run against a plan
    /// that has since changed.
    pub digest: String,
}

type Edge = (String, &'static str, String);

impl Plan {
    fn skip(&mut self, kind: &'static str, from: &str, rel: &'static str, entry: &str) {
        let count = match kind {
            "dangling" => &mut self.dangling,
            "ambiguous" => &mut self.ambiguous,
            _ => &mut self.invalid,
        };
        *count += 1;
        if self.examples.iter().filter(|e| e.kind == kind).count() < EXAMPLES {
            self.examples.push(Skipped {
                kind,
                from: from.into(),
                rel,
                entry: entry.into(),
            });
        }
    }
}

/// The `answers` entries of `decision`, and what is wrong with the field if
/// anything: a value that is not a list, or an element that is not text.
fn entries(decision: &Memory) -> (Vec<String>, Vec<String>) {
    let (mut good, mut bad) = (Vec::new(), Vec::new());
    match decision.metadata.get("answers") {
        None | Some(serde_json::Value::Null) => {}
        Some(serde_json::Value::Array(items)) => {
            for item in items {
                match item.as_str() {
                    Some(text) => good.push(text.to_string()),
                    None => bad.push(format!("answers entry is not text: {item}")),
                }
            }
        }
        Some(other) => bad.push(format!("answers is not a list: {other}")),
    }
    (good, bad)
}

/// The questions one `answers` entry of `decision` names, read the way the
/// readers do but without their ambiguity suppression, so two questions
/// sharing a text ref are counted as two.
fn candidates(decision: &Memory, entry: &str, questions: &[&Memory]) -> Vec<String> {
    let probe = Memory {
        metadata: json!({ "answers": [entry] }),
        ..decision.clone()
    };
    let none = TextRefs::default();
    questions
        .iter()
        .filter(|q| questions_log::answers(&probe, q, &none))
        .map(|q| q.id.clone())
        .collect()
}

fn text<'m>(memory: &'m Memory, key: &str) -> Option<&'m str> {
    memory
        .metadata
        .get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|v| !v.is_empty())
}

/// Whether the edge may exist: the relation's own rules, and for
/// `supersedes` ends of one kind.
fn allowed(from: &Memory, rel: Rel, to: &Memory) -> std::result::Result<(), String> {
    crate::links::validate(&from.id, rel.as_str(), &to.id).map_err(|e| e.to_string())?;
    if rel == Rel::Supersedes && from.memory_type != to.memory_type {
        return Err(format!(
            "supersedes joins one kind, not {:?} and {:?}",
            from.memory_type, to.memory_type
        ));
    }
    Ok(())
}

/// What a backfill would do to this store. Reads only, from one state of the
/// store: the legacy fields and the existing links are read together.
///
/// # Errors
///
/// The store's error if a read fails.
pub fn plan(store: &Store<'_>) -> Result<Plan> {
    store.read_consistent(plan_now)
}

fn plan_now(store: &Store<'_>) -> Result<Plan> {
    let all = Memories::new(store).all_live()?;
    let by_id: BTreeMap<&str, &Memory> = all.iter().map(|m| (m.id.as_str(), m)).collect();
    let questions: Vec<&Memory> = all
        .iter()
        .filter(|m| m.memory_type.as_deref() == Some(Log::Question.kind()))
        .collect();
    let mut dialogs: BTreeMap<&str, Vec<&Memory>> = BTreeMap::new();
    for m in all.iter().filter(|m| crate::dialog::is_store_dialog(m)) {
        if let Some(capture) = m.capture_id.as_deref() {
            dialogs.entry(capture).or_default().push(m);
        }
    }

    let mut edges: BTreeSet<Edge> = BTreeSet::new();
    let mut plan = Plan::default();
    let mut propose = |plan: &mut Plan, from: &Memory, rel: Rel, to: &Memory| {
        match allowed(from, rel, to) {
            Ok(()) => {
                edges.insert((from.id.clone(), rel.as_str(), to.id.clone()));
            }
            Err(why) => plan.skip("invalid", &from.id, rel.as_str(), &why),
        };
    };

    for m in &all {
        if m.memory_type.as_deref() == Some(Log::Decision.kind()) {
            let (entries, malformed) = entries(m);
            for why in malformed {
                plan.skip("invalid", &m.id, Rel::Answers.as_str(), &why);
            }
            for entry in entries {
                let hits = candidates(m, &entry, &questions);
                match hits.as_slice() {
                    [] => plan.skip("dangling", &m.id, Rel::Answers.as_str(), &entry),
                    [one] => propose(&mut plan, m, Rel::Answers, by_id[one.as_str()]),
                    _ => plan.skip("ambiguous", &m.id, Rel::Answers.as_str(), &entry),
                }
            }
        }
        if let Some(by) = m.superseded_by.as_deref() {
            match by_id.get(by) {
                Some(superseder) => propose(&mut plan, superseder, Rel::Supersedes, m),
                None => plan.skip("dangling", &m.id, Rel::Supersedes.as_str(), by),
            }
        }
        // A capture's summary names its capture in `capture_id`.
        let capture = m.source_capture_id.as_deref().or_else(|| {
            (text(m, "type") == Some("summary"))
                .then_some(m.capture_id.as_deref())
                .flatten()
        });
        if let Some(capture) = capture {
            match dialogs.get(capture) {
                Some(found) => found
                    .iter()
                    .filter(|d| d.id != m.id)
                    .for_each(|d| propose(&mut plan, m, Rel::FromDialog, d)),
                None => plan.skip("dangling", &m.id, Rel::FromDialog.as_str(), capture),
            }
        }
    }

    let held: BTreeSet<Edge> = Links::new(store)
        .all()?
        .into_iter()
        .filter_map(|l| Some((l.from_id, Rel::parse(&l.rel)?.as_str(), l.to_id)))
        .collect();
    let mut fresh: Vec<&Edge> = Vec::new();
    for e in &edges {
        if held.contains(e) {
            *plan.existing.entry(e.1).or_default() += 1;
        } else {
            *plan.would_add.entry(e.1).or_default() += 1;
            fresh.push(e);
        }
    }
    // A JSON list of triples: no id can run into its neighbour.
    let listed = serde_json::to_string(&fresh).unwrap_or_default();
    plan.digest = sha256::digest(listed);
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::memories::NewMemory;
    use crate::db::Database;

    const T: &str = "2026-12-28T00:00:00+00:00";

    fn put(
        store: &Store<'_>,
        id: &str,
        kind: &str,
        meta: serde_json::Value,
        edit: impl Fn(&mut NewMemory),
    ) {
        let mut row = NewMemory::new(id, format!("{id} text"), T);
        row.memory_type = kind.to_string();
        row.metadata = meta;
        edit(&mut row);
        Memories::new(store).insert(&row).unwrap();
    }

    fn fixture() -> Database {
        let db = Database::open_in_memory().unwrap();
        {
            let s = db.store();
            let p = |r: &mut NewMemory| r.project = Some("A".into());
            put(&s, "q1", "question", json!({ "question_ref": "Q1048" }), p);
            put(&s, "qa", "question", json!({ "question_ref": "Q49" }), p);
            put(
                &s,
                "qb",
                "question",
                json!({ "question_ref": "Q49" }),
                |r| r.project = Some("B".into()),
            );
            put(
                &s,
                "d1",
                "decision",
                json!({ "answers": ["Q1048", "Q1999", "B Q49"] }),
                p,
            );
            put(&s, "d2", "decision", json!({ "answers": ["Q49"] }), p);
            put(&s, "d0", "decision", json!({}), p);
            put(&s, "d3", "decision", json!({}), |r| {
                r.project = Some("A".into())
            });
        }
        db
    }

    #[test]
    fn answers_resolve_like_the_readers_and_the_rest_are_dangling() {
        let db = fixture();
        let s = db.store();
        let plan = plan(&s).unwrap();
        // d1 -> q1, d1 -> qb (B Q49), d2 -> qa (its own project's Q49).
        assert_eq!(plan.would_add.get("answers"), Some(&3));
        assert_eq!((plan.dangling, plan.ambiguous), (1, 0));
        assert_eq!(plan.examples[0].entry, "Q1999");
    }

    #[test]
    fn supersession_and_dialog_capture_become_edges_and_a_dangling_capture_is_reported() {
        let db = fixture();
        let s = db.store();
        Memories::new(&s)
            .set_superseded_by("d0", "d3", Some(T))
            .unwrap();
        put(&s, "dlg1", "fact", json!({}), |r| {
            r.category = crate::models::DIALOG_CATEGORY.to_string();
            r.capture_id = Some("cap1".into());
        });
        put(&s, "f1", "fact", json!({}), |r| {
            r.source_capture_id = Some("cap1".into())
        });
        put(&s, "f2", "fact", json!({}), |r| {
            r.source_capture_id = Some("nocap".into())
        });
        let plan = plan(&s).unwrap();
        assert_eq!(plan.would_add.get("supersedes"), Some(&1));
        assert_eq!(plan.would_add.get("from_dialog"), Some(&1));
        assert!(plan
            .examples
            .iter()
            .any(|e| e.from == "f2" && e.entry == "nocap"));
    }

    #[test]
    fn existing_links_are_counted_not_added_and_the_digest_tracks_the_plan() {
        let db = fixture();
        let s = db.store();
        let before = plan(&s).unwrap();
        assert_eq!(before, plan(&s).unwrap(), "a dry run is repeatable");
        let req = crate::link_write::Request {
            from: "d1",
            rel: "answers",
            to: "q1",
            written_by: "t",
            note: None,
            at: T,
        };
        crate::link_write::add(&s, &req).unwrap();
        let after = plan(&s).unwrap();
        assert_eq!(after.existing.get("answers"), Some(&1));
        assert_eq!(after.would_add.get("answers"), Some(&2));
        assert_ne!(before.digest, after.digest);
        assert!(
            Links::new(&s).all().unwrap().len() == 1,
            "the dry run wrote nothing"
        );
    }

    #[test]
    fn an_entry_naming_two_questions_is_ambiguous_and_yields_no_edge() {
        let db = fixture();
        let s = db.store();
        put(
            &s,
            "qa2",
            "question",
            json!({ "question_ref": "Q49" }),
            |r| r.project = Some("A".into()),
        );
        let plan = plan(&s).unwrap();
        // d2's bare Q49 now names both A questions; d1's "B Q49" is still one.
        assert_eq!(plan.ambiguous, 1);
        assert_eq!(
            plan.examples
                .iter()
                .find(|e| e.kind == "ambiguous")
                .unwrap()
                .from,
            "d2"
        );
        assert_eq!(plan.would_add.get("answers"), Some(&2));
    }

    #[test]
    fn malformed_answers_self_and_cross_kind_supersession_and_text_refs_are_reported() {
        let db = fixture();
        let s = db.store();
        let a = |r: &mut NewMemory| r.project = Some("A".into());
        put(&s, "m1", "decision", json!({ "answers": [123, null] }), a);
        put(&s, "m2", "decision", json!({ "answers": "Q1048" }), a);
        put(&s, "t1", "question", json!({ "question_ref": "Q-MB1" }), a);
        put(&s, "t2", "question", json!({ "question_ref": "Q-MB1" }), a);
        put(&s, "d4", "decision", json!({ "answers": ["Q-MB1"] }), a);
        put(&s, "f1", "fact", json!({}), a);
        Memories::new(&s)
            .set_superseded_by("d3", "d3", Some(T))
            .unwrap();
        Memories::new(&s)
            .set_superseded_by("d0", "f1", Some(T))
            .unwrap();
        let plan = plan(&s).unwrap();
        let of = |kind: &str, from: &str| {
            plan.examples
                .iter()
                .any(|e| e.kind == kind && e.from == from)
        };
        assert!(of("invalid", "m1") && of("invalid", "m2"), "{plan:?}");
        assert!(of("ambiguous", "d4"), "two questions share Q-MB1: {plan:?}");
        assert!(
            of("invalid", "d3") && of("invalid", "f1"),
            "self and cross-kind: {plan:?}"
        );
        assert_eq!(plan.invalid, 5, "{plan:?}"); // two in m1, one m2, d3, d0
    }

    #[test]
    fn ids_that_look_alike_give_different_digests() {
        let digest = |from: &str, to: &str| {
            let edges = vec![(from.to_string(), "answers", to.to_string())];
            sha256::digest(serde_json::to_string(&edges.iter().collect::<Vec<_>>()).unwrap())
        };
        assert_ne!(digest("a answers b", "c"), digest("a", "b answers c"));
    }

    #[test]
    fn an_empty_store_has_an_empty_plan() {
        let db = Database::open_in_memory().unwrap();
        let plan = plan(&db.store()).unwrap();
        assert!(plan.would_add.is_empty() && plan.existing.is_empty());
        assert_eq!((plan.dangling, plan.ambiguous), (0, 0));
        assert_eq!(plan.digest, sha256::digest("[]"));
    }
}
