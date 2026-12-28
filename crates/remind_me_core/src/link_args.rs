//! The link arguments of `remind_me_add` and `remind_me_update` (card #1910,
//! D1292): `links: [{rel, to}]`, `answers: ["Q1048"]`, `source_dialog: id`.
//!
//! [`LinkArgs::resolve`] runs before the memory is written, so a number that
//! names no live record, or two, refuses the call with nothing stored.
//! [`Plan::add`] and [`Plan::replace`] then write each edge through
//! [`crate::link_write`], inside the memory's own transaction
//! ([`crate::db::queries::add_memory_linked`], `update_memory_linked`), so a
//! refused edge leaves no memory, edge or mirror behind. Additive: no existing record is rewritten except the
//! mirrors `link_write` owns.

use crate::db::links::Links;
use crate::db::memories::Memories;
use crate::db::{Result, Store, StoreError};
use crate::decision_ref::Log;
use crate::expansion::MemorySearchResponse;
use crate::link_view::{self, End, Gate};
use crate::link_write::{self, LinkError, Request};
use crate::links::Rel;
use crate::models::{Memory, DIALOG_CATEGORY};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashSet;

/// One `links` entry: a relation and the record at its far end, by id or
/// by global number (`D1292`, `Q1048`).
#[derive(Debug, Clone, Deserialize)]
pub struct LinkArg {
    pub rel: String,
    pub to: String,
}

/// The link arguments of one call. Unknown fields are ignored: the call's
/// other arguments share the object.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct LinkArgs {
    #[serde(default)]
    pub links: Vec<LinkArg>,
    /// Global question numbers (`Q1048`) the new or updated decision answers.
    #[serde(default)]
    pub answers: Vec<String>,
    /// The dialog record this memory came from.
    #[serde(default)]
    pub source_dialog: Option<String>,
}

/// Edges resolved to record ids, ready to write.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    edges: Vec<(Rel, String)>,
}

fn invalid(why: String) -> StoreError {
    StoreError::Invalid(why)
}

/// The one live record holding global `number` in `log`.
fn by_number(store: &Store<'_>, log: Log, number: &str) -> Result<String> {
    let held: Vec<Memory> = Memories::new(store)
        .ever_holding(log.key())?
        .into_iter()
        .filter(|m| m.deleted_at.is_none())
        .filter(|m| log.global_in(&m.metadata) == Some(number))
        .collect();
    match held.as_slice() {
        [one] => Ok(one.id.clone()),
        [] => Err(invalid(format!("{number} names no live record"))),
        _ => Err(invalid(format!("{number} is held by more than one record"))),
    }
}

/// An id, or a global `D`/`Q` number resolved to one.
fn target(store: &Store<'_>, to: &str) -> Result<String> {
    let to = to.trim();
    match Log::ALL.iter().find(|l| l.parse(to).is_some()) {
        Some(log) if log.is_global(to) => by_number(store, *log, to),
        Some(_) => Err(invalid(format!(
            "{to} is a legacy number; name the record by id"
        ))),
        None => Ok(to.to_string()),
    }
}

impl LinkArgs {
    /// The link arguments in `args`; none given is the empty set.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] if a present field has the wrong shape.
    pub fn parse(args: &Value) -> Result<Self> {
        Self::deserialize(args).map_err(|e| invalid(format!("links: {e}")))
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.links.is_empty() && self.answers.is_empty() && self.source_dialog.is_none()
    }

    /// Resolve every number to a live record id and check each relation.
    /// Reads only.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] naming the first entry that cannot be written:
    /// an unknown relation, a number held by none or by several, a
    /// `source_dialog` that is not a dialog.
    pub fn resolve(&self, store: &Store<'_>) -> Result<Plan> {
        let mut edges = Vec::new();
        for l in &self.links {
            let rel = Rel::parse(&l.rel)
                .ok_or_else(|| invalid(format!("links: unknown relation {:?}", l.rel)))?;
            edges.push((rel, target(store, &l.to)?));
        }
        for q in &self.answers {
            if !Log::Question.is_global(q) {
                return Err(invalid(format!("answers: {q:?} is not a global Q number")));
            }
            edges.push((Rel::Answers, by_number(store, Log::Question, q.trim())?));
        }
        if let Some(id) = self.source_dialog.as_deref() {
            let dialog = Memories::new(store).get_live(id.trim())?;
            match dialog {
                Some(d) if d.category == DIALOG_CATEGORY => {
                    edges.push((Rel::FromDialog, d.id));
                }
                _ => {
                    return Err(invalid(format!(
                        "source_dialog: {id:?} is not a live dialog"
                    )))
                }
            }
        }
        Ok(Plan { edges })
    }
}

fn written(e: LinkError) -> StoreError {
    match e {
        LinkError::Store(e) => e,
        other => invalid(other.to_string()),
    }
}

impl Plan {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.edges.is_empty()
    }

    /// Write every edge from `from`; one already there is left as it is.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] naming the first edge `link_write` refuses.
    /// Call it inside the memory's transaction (`add_memory_linked`) and the
    /// error rolls back that memory with every edge before it.
    pub fn add(&self, store: &Store<'_>, from: &Memory) -> Result<()> {
        let at = chrono::Utc::now().to_rfc3339();
        for (rel, to) in &self.edges {
            let req = Request {
                from: &from.id,
                rel: rel.as_str(),
                to,
                written_by: &from.written_by,
                note: None,
                at: &at,
            };
            link_write::add(store, &req).map_err(written)?;
        }
        Ok(())
    }

    /// Make `from`'s links of each relation this plan names exactly the plan's
    /// own, and leave every other relation alone. `supersedes` is never
    /// removed (undoing it is the update's `clear_superseded`).
    ///
    /// # Errors
    ///
    /// As [`Plan::add`].
    pub fn replace(&self, store: &Store<'_>, from: &Memory) -> Result<()> {
        let at = chrono::Utc::now().to_rfc3339();
        let mut named: Vec<Rel> = self.edges.iter().map(|(r, _)| *r).collect();
        named.dedup();
        for rel in named.into_iter().filter(|r| *r != Rel::Supersedes) {
            let keep: Vec<&str> = self
                .edges
                .iter()
                .filter(|(r, _)| *r == rel)
                .map(|(_, to)| to.as_str())
                .collect();
            for old in Links::new(store).from(&from.id, Some(rel.as_str()))? {
                if !keep.contains(&old.to_id.as_str()) {
                    link_write::remove(store, &from.id, rel.as_str(), &old.to_id, &at)
                        .map_err(written)?;
                }
            }
        }
        self.add(store, from)
    }
}

/// The search filters `linked_to` (results the named record links to) and
/// `linked_from` (results that link to it), each a record id or global number,
/// narrowed by `link_rel`. Hidden records answer like unknown ones
/// ([`link_view::linked_ids`]).
#[derive(Debug, Clone)]
pub struct SearchFilter {
    ids: HashSet<String>,
    limit: usize,
}

/// A search wide enough that the filter, not the page, decides what is left.
const FETCH: usize = 100;

impl SearchFilter {
    /// Take the filter arguments out of `args`; `None` when none was given.
    /// A filtered search fetches a full page, so [`SearchFilter::apply`] can
    /// cut it back to the caller's `limit`.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] for an unknown `link_rel` or a number held by
    /// several records.
    pub fn take(store: &Store<'_>, args: &mut Value) -> Result<Option<Self>> {
        let Some(object) = args.as_object_mut() else {
            return Ok(None);
        };
        let to = object.remove("linked_to");
        let from = object.remove("linked_from");
        let rel = object.remove("link_rel");
        if to.is_none() && from.is_none() {
            return Ok(None);
        }
        let rel = match rel.as_ref().and_then(Value::as_str) {
            None => None,
            Some(r) => Some(
                Rel::parse(r)
                    .ok_or_else(|| invalid(format!("link_rel: unknown relation {r:?}")))?,
            ),
        };
        let gate = Gate {
            include_sensitive: object
                .get("include_sensitive")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            ..Gate::default()
        };
        let mut sets = Vec::new();
        for (value, end) in [(to, End::From), (from, End::To)] {
            let Some(value) = value else { continue };
            let named = value.as_str().ok_or_else(|| {
                invalid("linked_to / linked_from take a record id or number".into())
            })?;
            // An unknown number is an empty answer, like an unknown id.
            let ids = match target(store, named) {
                Ok(id) => link_view::linked_ids(store, &id, end, rel, &gate)?,
                Err(StoreError::Invalid(why)) if why.ends_with("names no live record") => vec![],
                Err(e) => return Err(e),
            };
            sets.push(ids.into_iter().collect::<HashSet<_>>());
        }
        let limit = object
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(20, |n| usize::try_from(n).unwrap_or(FETCH));
        object.insert("limit".into(), FETCH.into());
        let first = sets.remove(0);
        let ids = sets.iter().fold(first, |a, b| &a & b);
        Ok(Some(Self { ids, limit }))
    }

    /// Keep the results the filter admits, at most the caller's `limit`.
    pub fn apply(&self, res: &mut MemorySearchResponse) {
        res.memories.retain(|r| self.ids.contains(&r.memory.id));
        res.memories.truncate(self.limit);
        res.returned = res.memories.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::memories::NewMemory;
    use crate::db::Database;
    use serde_json::json;

    const T: &str = "2026-12-28T00:00:00+00:00";

    fn put(store: &Store<'_>, id: &str, kind: &str, category: &str, meta: Value) -> Memory {
        let mut row = NewMemory::new(id, format!("{id} text"), T);
        row.memory_type = kind.to_string();
        row.category = category.to_string();
        row.metadata = meta;
        Memories::new(store).insert(&row).unwrap();
        Memories::new(store).get_live(id).unwrap().unwrap()
    }

    fn fixture() -> Database {
        let db = Database::open_in_memory().unwrap();
        {
            let s = db.store();
            put(
                &s,
                "q1",
                "question",
                "general",
                json!({ "question_ref": "Q1048" }),
            );
            put(
                &s,
                "q2",
                "question",
                "general",
                json!({ "question_ref": "Q1049" }),
            );
            put(&s, "f1", "fact", "general", json!({}));
            put(&s, "g1", "fact", "dialog", json!({}));
        }
        db
    }

    fn args(v: Value) -> LinkArgs {
        LinkArgs::parse(&v).unwrap()
    }

    #[test]
    fn numbers_and_ids_resolve_and_a_decision_gets_its_links() {
        let db = fixture();
        let s = db.store();
        let d = put(&s, "d1", "decision", "general", json!({}));
        let plan = args(json!({
            "answers": ["Q1048"],
            "links": [{ "rel": "relates_to", "to": "f1" }],
            "source_dialog": "g1",
            "content": "ignored"
        }))
        .resolve(&s)
        .unwrap();
        plan.add(&s, &d).unwrap();
        let held = Links::new(&s).from("d1", None).unwrap();
        assert_eq!(held.len(), 3);
        let d = Memories::new(&s).get_live("d1").unwrap().unwrap();
        assert_eq!(d.metadata["answers"], json!(["Q1048"]));
    }

    #[test]
    fn a_bad_entry_refuses_with_its_reason_before_anything_is_written() {
        let db = fixture();
        let s = db.store();
        for (v, why) in [
            (json!({ "answers": ["Q9999"] }), "names no live record"),
            (json!({ "answers": ["Q49"] }), "not a global Q number"),
            (
                json!({ "links": [{ "rel": "likes", "to": "f1" }] }),
                "unknown relation",
            ),
            (
                json!({ "links": [{ "rel": "relates_to", "to": "D49" }] }),
                "legacy number",
            ),
            (json!({ "source_dialog": "f1" }), "not a live dialog"),
            (json!({ "links": "f1" }), "links:"),
        ] {
            let e = LinkArgs::parse(&v)
                .and_then(|a| a.resolve(&s))
                .unwrap_err()
                .to_string();
            assert!(e.contains(why), "{v}: {e}");
        }
    }

    #[test]
    fn a_number_held_twice_is_ambiguous() {
        let db = fixture();
        let s = db.store();
        put(
            &s,
            "q3",
            "question",
            "general",
            json!({ "question_ref": "Q1048" }),
        );
        let e = args(json!({ "answers": ["Q1048"] }))
            .resolve(&s)
            .unwrap_err();
        assert!(e.to_string().contains("more than one"), "{e}");
    }

    #[test]
    fn the_search_filters_name_the_far_end_by_number_and_hide_an_unknown_one() {
        let db = fixture();
        let s = db.store();
        let d = put(&s, "d1", "decision", "general", json!({}));
        args(json!({ "answers": ["Q1048"], "links": [{ "rel": "relates_to", "to": "f1" }] }))
            .resolve(&s)
            .unwrap()
            .add(&s, &d)
            .unwrap();
        let ids = |mut a: Value| {
            SearchFilter::take(&s, &mut a)
                .unwrap()
                .map(|f| (f.ids.into_iter().collect::<Vec<_>>(), a["limit"].clone()))
        };
        assert_eq!(ids(json!({ "query": "x" })), None);
        assert_eq!(
            ids(json!({ "linked_from": "Q1048", "limit": 5 })),
            Some((vec!["d1".to_string()], json!(100)))
        );
        assert_eq!(
            ids(json!({ "linked_to": "d1", "link_rel": "answers" }))
                .unwrap()
                .0,
            vec!["q1".to_string()]
        );
        assert!(ids(json!({ "linked_to": "nope" })).unwrap().0.is_empty());
        assert!(ids(json!({ "linked_to": "Q9999" })).unwrap().0.is_empty());
        assert!(
            SearchFilter::take(&s, &mut json!({ "linked_to": "d1", "link_rel": "x" })).is_err()
        );
    }

    #[test]
    fn a_late_failure_rolls_back_the_edit_the_edges_and_the_mirror() {
        use crate::db::queries::update_memory_linked;
        use crate::kinds::StructuredFields;
        use crate::models::{MemoryUpdateInput, UpdateOutcome};
        let db = fixture();
        let s = db.store();
        let d = put(&s, "d1", "decision", "general", json!({ "rationale": "r" }));
        args(json!({ "answers": ["Q1048"] }))
            .resolve(&s)
            .unwrap()
            .add(&s, &d)
            .unwrap();
        let edges = |s: &Store<'_>| Links::new(s).from("d1", None).unwrap().len();
        let before = Memories::new(&s).get_live("d1").unwrap().unwrap();
        // Q1049 is valid and would replace Q1048; the ghost then fails.
        let plan = args(
            json!({ "answers": ["Q1049"], "links": [{ "rel": "relates_to", "to": "ghost" }] }),
        )
        .resolve(&s)
        .unwrap();
        let input: MemoryUpdateInput =
            serde_json::from_value(json!({ "memory_id": "d1", "content": "changed" })).unwrap();
        let out = update_memory_linked(&s, &input, &StructuredFields::default(), &plan);
        assert!(
            out.is_err(),
            "{:?}",
            matches!(out, Ok(UpdateOutcome::Updated(_)))
        );
        let after = Memories::new(&s).get_live("d1").unwrap().unwrap();
        assert_eq!(
            (after.content, after.metadata),
            (before.content, before.metadata)
        );
        assert_eq!(edges(&s), 1);
        assert_eq!(
            Links::new(&s).from("d1", Some("answers")).unwrap()[0].to_id,
            "q1"
        );
    }

    #[test]
    fn replace_changes_only_the_relations_it_names() {
        let db = fixture();
        let s = db.store();
        let d = put(&s, "d1", "decision", "general", json!({}));
        args(json!({ "answers": ["Q1048"], "links": [{ "rel": "relates_to", "to": "f1" }] }))
            .resolve(&s)
            .unwrap()
            .add(&s, &d)
            .unwrap();
        args(json!({ "answers": ["Q1049"] }))
            .resolve(&s)
            .unwrap()
            .replace(&s, &d)
            .unwrap();
        let links = Links::new(&s).from("d1", None).unwrap();
        let mut got: Vec<_> = links
            .iter()
            .map(|l| (l.rel.as_str(), l.to_id.as_str()))
            .collect();
        got.sort();
        assert_eq!(got, [("answers", "q2"), ("relates_to", "f1")]);
        let d = Memories::new(&s).get_live("d1").unwrap().unwrap();
        assert_eq!(d.metadata["answers"], json!(["Q1049"]));
    }
}
