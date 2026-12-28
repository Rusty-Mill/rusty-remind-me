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
    pub from: String,
    pub rel: &'static str,
    /// What it named.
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
    /// The first few of each, for the report.
    pub dangling_examples: Vec<Skipped>,
    pub ambiguous_examples: Vec<Skipped>,
    /// sha256 over the sorted edges that would be inserted: an apply names
    /// it, so it cannot run against a plan that has since changed.
    pub digest: String,
}

type Edge = (String, &'static str, String);

fn entries(decision: &Memory) -> Vec<String> {
    decision
        .metadata
        .get("answers")
        .and_then(|v| v.as_array())
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str())
        .map(String::from)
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

/// Resolve one `answers` entry of `decision`: the question ids it names.
fn resolve(
    decision: &Memory,
    entry: &str,
    questions: &[&Memory],
    text_refs: &TextRefs,
) -> Vec<String> {
    // The same reading as the readers: a probe holding only this entry.
    let probe = Memory {
        metadata: json!({ "answers": [entry] }),
        ..decision.clone()
    };
    questions
        .iter()
        .filter(|q| questions_log::answers(&probe, q, text_refs))
        .map(|q| q.id.clone())
        .collect()
}

/// What a backfill would do to this store. Reads only.
///
/// # Errors
///
/// The store's error if a read fails.
pub fn plan(store: &Store<'_>) -> Result<Plan> {
    let all = Memories::new(store).all_live()?;
    let by_id: BTreeMap<&str, &Memory> = all.iter().map(|m| (m.id.as_str(), m)).collect();
    let questions: Vec<&Memory> = all
        .iter()
        .filter(|m| m.memory_type.as_deref() == Some(Log::Question.kind()))
        .collect();
    let text_refs =
        TextRefs::ambiguous(&questions.iter().map(|m| (*m).clone()).collect::<Vec<_>>());
    let mut dialogs: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for m in all.iter().filter(|m| crate::dialog::is_store_dialog(m)) {
        if let Some(capture) = m.capture_id.as_deref() {
            dialogs.entry(capture).or_default().push(&m.id);
        }
    }

    let mut edges: BTreeSet<Edge> = BTreeSet::new();
    let mut plan = Plan::default();
    let skip = |plan: &mut Plan, dangling: bool, from: &str, rel: &'static str, entry: &str| {
        let (count, examples) = if dangling {
            (&mut plan.dangling, &mut plan.dangling_examples)
        } else {
            (&mut plan.ambiguous, &mut plan.ambiguous_examples)
        };
        *count += 1;
        if examples.len() < EXAMPLES {
            examples.push(Skipped {
                from: from.into(),
                rel,
                entry: entry.into(),
            });
        }
    };

    for m in &all {
        if m.memory_type.as_deref() == Some(Log::Decision.kind()) {
            for entry in entries(m) {
                let hits = resolve(m, &entry, &questions, &text_refs);
                match hits.as_slice() {
                    [] => skip(&mut plan, true, &m.id, Rel::Answers.as_str(), &entry),
                    [one] => {
                        edges.insert((m.id.clone(), Rel::Answers.as_str(), one.clone()));
                    }
                    _ => skip(&mut plan, false, &m.id, Rel::Answers.as_str(), &entry),
                }
            }
        }
        if let Some(by) = m.superseded_by.as_deref() {
            if by_id.contains_key(by) {
                edges.insert((by.to_string(), Rel::Supersedes.as_str(), m.id.clone()));
            } else {
                skip(&mut plan, true, &m.id, Rel::Supersedes.as_str(), by);
            }
        }
        let capture = m.source_capture_id.as_deref().or_else(|| {
            // A capture's summary names its capture in `capture_id`.
            (text(m, "type") == Some("summary"))
                .then_some(m.capture_id.as_deref())
                .flatten()
        });
        if let Some(capture) = capture {
            match dialogs.get(capture) {
                Some(ids) => ids.iter().filter(|id| **id != m.id).for_each(|id| {
                    edges.insert((m.id.clone(), Rel::FromDialog.as_str(), (*id).to_string()));
                }),
                None => skip(&mut plan, true, &m.id, Rel::FromDialog.as_str(), capture),
            }
        }
    }

    let held: BTreeSet<Edge> = Links::new(store)
        .all()?
        .into_iter()
        .filter_map(|l| Some((l.from_id, Rel::parse(&l.rel)?.as_str(), l.to_id)))
        .collect();
    let fresh: Vec<&Edge> = edges.iter().filter(|e| !held.contains(*e)).collect();
    for e in &edges {
        let counts = if held.contains(e) {
            &mut plan.existing
        } else {
            &mut plan.would_add
        };
        *counts.entry(e.1).or_default() += 1;
    }
    let lines: String = fresh
        .iter()
        .map(|(f, r, t)| format!("{f} {r} {t}\n"))
        .collect();
    plan.digest = sha256::digest(lines);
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
        assert_eq!(plan.dangling_examples[0].entry, "Q1999");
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
            .dangling_examples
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
        assert_eq!(plan.ambiguous_examples[0].from, "d2");
        assert_eq!(plan.would_add.get("answers"), Some(&2));
    }

    #[test]
    fn an_empty_store_has_an_empty_plan() {
        let db = Database::open_in_memory().unwrap();
        let plan = plan(&db.store()).unwrap();
        assert!(plan.would_add.is_empty() && plan.existing.is_empty());
        assert_eq!((plan.dangling, plan.ambiguous), (0, 0));
        assert_eq!(plan.digest, sha256::digest(""));
    }
}
