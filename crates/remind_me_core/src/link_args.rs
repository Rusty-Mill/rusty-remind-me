//! The link arguments of `remind_me_add` and `remind_me_update` (card #1910,
//! D1292): `links: [{rel, to}]`, `answers: ["Q1048"]`, `source_dialog: id`,
//! and the `linked_to` / `linked_from` search filters.
//!
//! [`LinkArgs::resolve`] runs before the memory is written, so a number that
//! names no live record, or two, refuses the call with nothing stored.
//! [`Plan::add`] and [`Plan::replace`] then write each edge through
//! [`crate::link_write`], inside the memory's own transaction
//! ([`crate::db::queries::add_memory_linked`], `update_memory_linked`), so a
//! refused edge leaves no memory, edge or mirror behind. Every far end is
//! checked there against the same visibility a reader has: a hidden record
//! answers like an unknown one.

use crate::context::ScopeFilter;
use crate::db::links::Links;
use crate::db::memories::Memories;
use crate::db::{Result, Store, StoreError};
use crate::decision_ref::Log;
use crate::link_view::{self, End, Gate};
use crate::link_write::{self, LinkError, Request};
use crate::links::Rel;
use crate::models::{Memory, SearchFilters, DIALOG_CATEGORY};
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
    /// Present but empty names the relation: on update it clears it.
    #[serde(default)]
    pub answers: Option<Vec<String>>,
    /// The dialog record this memory came from.
    #[serde(default)]
    pub source_dialog: Option<String>,
}

/// Edges resolved to record ids, and the relations the call names (an
/// empty `answers` names one with no edge).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    edges: Vec<(Rel, String)>,
    named: Vec<Rel>,
}

fn invalid(why: String) -> StoreError {
    StoreError::Invalid(why)
}

/// One message for a record that is missing and one the caller may not
/// read, so neither answer reveals which it was.
fn unreachable(to: &str) -> StoreError {
    invalid(format!("{to} names no live record"))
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
        [] => Err(unreachable(number)),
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
        self.links.is_empty() && self.answers.is_none() && self.source_dialog.is_none()
    }

    /// Whether `answers` names any question.
    #[must_use]
    pub fn answers_any(&self) -> bool {
        self.answers.as_ref().is_some_and(|a| !a.is_empty())
    }

    /// Resolve every number to a record id and check each relation's shape.
    /// Reads only; whether each end may be linked is checked when it is
    /// written.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] naming the first entry that cannot be written:
    /// an unknown relation, a number held by none or by several, a
    /// `source_dialog` that is not a dialog.
    pub fn resolve(&self, store: &Store<'_>) -> Result<Plan> {
        let mut plan = Plan::default();
        for l in &self.links {
            let rel = Rel::parse(&l.rel)
                .ok_or_else(|| invalid(format!("links: unknown relation {:?}", l.rel)))?;
            plan.named.push(rel);
            plan.edges.push((rel, target(store, &l.to)?));
        }
        if let Some(answers) = &self.answers {
            plan.named.push(Rel::Answers);
            for q in answers {
                if !Log::Question.is_global(q) {
                    return Err(invalid(format!("answers: {q:?} is not a global Q number")));
                }
                plan.edges
                    .push((Rel::Answers, by_number(store, Log::Question, q.trim())?));
            }
        }
        if let Some(id) = self.source_dialog.as_deref() {
            plan.named.push(Rel::FromDialog);
            let id = id.trim();
            let dialog = Memories::new(store)
                .get_live(id)?
                .filter(|d| d.category == DIALOG_CATEGORY && Gate::default().admits(d));
            match dialog {
                Some(d) => plan.edges.push((Rel::FromDialog, d.id)),
                None => {
                    return Err(invalid(format!(
                        "source_dialog: {id:?} is not a live dialog"
                    )))
                }
            }
        }
        let mut seen = Vec::new();
        plan.named.retain(|r| {
            !seen.contains(r) && {
                seen.push(*r);
                true
            }
        });
        Ok(plan)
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
        self.edges.is_empty() && self.named.is_empty()
    }

    /// Write every edge from `from`; one already there is left as it is.
    /// Each far end must be a record `from` may link to: live, not
    /// quarantined, and not sensitive unless `from` is. A `supersedes` edge
    /// keeps the protections a `supersedes` argument has (a record already
    /// superseded, a dialog or a claim is refused, contested partners are
    /// released).
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] naming the first edge refused. Call it inside
    /// the memory's transaction (`add_memory_linked`) and the error rolls
    /// back that memory with every edge before it.
    pub fn add(&self, store: &Store<'_>, from: &Memory) -> Result<()> {
        let at = chrono::Utc::now().to_rfc3339();
        let gate = Gate {
            include_sensitive: from.sensitive,
            ..Gate::default()
        };
        for (rel, to) in &self.edges {
            let far = Memories::new(store)
                .get_live(to)?
                .filter(|m| gate.admits(m))
                .ok_or_else(|| unreachable(to))?;
            // Provenance names a dialog, however the edge was spelled.
            if *rel == Rel::FromDialog && far.category != DIALOG_CATEGORY {
                return Err(invalid(format!("{to:?} is not a live dialog")));
            }
            let held = Links::new(store).from(&from.id, Some(rel.as_str()))?;
            let new = !held.iter().any(|l| l.to_id == far.id);
            if *rel == Rel::Supersedes && new {
                crate::db::queries::retire(store, &far.id, &from.id, &at)?;
            }
            let req = Request {
                from: &from.id,
                rel: rel.as_str(),
                to: &far.id,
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
        for rel in self.named.iter().filter(|r| **r != Rel::Supersedes) {
            let keep: Vec<&str> = self
                .edges
                .iter()
                .filter(|(r, _)| r == rel)
                .map(|(_, to)| to.as_str())
                .collect();
            for old in Links::new(store).from(&from.id, Some(rel.as_str()))? {
                if !keep.contains(&old.to_id.as_str()) {
                    link_write::remove(store, &from.id, rel.as_str(), &old.to_id, &at)
                        .map_err(written)?;
                }
            }
        }
        self.add(store, from)?;
        if self.named.contains(&Rel::Answers) {
            // The relation is replaced whole: entries no link backs yet go too.
            let keep: Vec<String> = self
                .edges
                .iter()
                .filter(|(r, _)| *r == Rel::Answers)
                .map(|(_, to)| to.clone())
                .collect();
            link_write::set_answers(store, &from.id, &keep, &at).map_err(written)?;
        }
        Ok(())
    }
}

/// The records a `linked_to` (the named record links to them) or
/// `linked_from` (they link to it) filter admits, each end read through the
/// caller's own scope and sensitivity ([`link_view::linked_ids`]). `None`
/// when the search has no such filter; an empty set matches nothing, as an
/// unknown or hidden anchor does.
///
/// # Errors
///
/// [`StoreError::Invalid`] for an unknown `link_rel` or a number held by
/// several records.
pub fn linked_members(
    store: &Store<'_>,
    filters: &SearchFilters,
    scope: &ScopeFilter,
    include_sensitive: bool,
) -> Result<Option<HashSet<String>>> {
    let Some(links) = filters.links.as_deref() else {
        return Ok(None);
    };
    let ends = [
        (links.linked_to.as_deref(), End::From),
        (links.linked_from.as_deref(), End::To),
    ];
    if ends.iter().all(|(named, _)| named.is_none()) {
        return Ok(None);
    }
    let rel = match links
        .link_rel
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty())
    {
        None => None,
        Some(r) => Some(
            Rel::parse(r).ok_or_else(|| invalid(format!("link_rel: unknown relation {r:?}")))?,
        ),
    };
    let gate = Gate {
        include_sensitive,
        scope: scope.resolve(store)?,
    };
    let mut sets: Vec<HashSet<String>> = Vec::new();
    for (named, end) in ends {
        let Some(named) = named.map(str::trim).filter(|n| !n.is_empty()) else {
            continue;
        };
        // An unknown number is an empty answer, like an unknown id.
        let ids = match target(store, named) {
            Ok(id) => link_view::linked_ids(store, &id, end, rel, &gate)?,
            Err(StoreError::Invalid(why)) if why.ends_with("names no live record") => vec![],
            Err(e) => return Err(e),
        };
        sets.push(ids.into_iter().collect());
    }
    let first = sets.pop().unwrap_or_default();
    Ok(Some(sets.iter().fold(first, |a, b| &a & b)))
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
        let ids = |v: Value| {
            let filters: SearchFilters = serde_json::from_value(v).unwrap();
            linked_members(&s, &filters, &ScopeFilter::default(), false).map(|o| {
                o.map(|set| {
                    let mut v: Vec<_> = set.into_iter().collect();
                    v.sort();
                    v
                })
            })
        };
        assert_eq!(ids(json!({})).unwrap(), None);
        assert_eq!(
            ids(json!({ "linked_from": "Q1048" })).unwrap(),
            Some(vec!["d1".to_string()])
        );
        assert_eq!(
            ids(json!({ "linked_to": "d1", "link_rel": "answers" })).unwrap(),
            Some(vec!["q1".to_string()])
        );
        assert_eq!(ids(json!({ "linked_to": "nope" })).unwrap(), Some(vec![]));
        assert_eq!(ids(json!({ "linked_to": "Q9999" })).unwrap(), Some(vec![]));
        assert!(ids(json!({ "linked_to": "d1", "link_rel": "x" })).is_err());
        // Out of the caller's scope the anchor answers like an unknown record.
        let other = ScopeFilter {
            project: Some("elsewhere".into()),
            ..ScopeFilter::default()
        };
        let filters: SearchFilters =
            serde_json::from_value(json!({ "linked_from": "Q1048" })).unwrap();
        Memories::new(&s).get_live("q1").unwrap().unwrap();
        let hidden = linked_members(&s, &filters, &other, false)
            .unwrap()
            .unwrap();
        assert!(hidden.is_empty() || hidden.iter().all(|id| id != "q1"));
    }

    #[test]
    fn a_hidden_or_protected_end_is_refused_like_a_missing_one() {
        let db = fixture();
        let s = db.store();
        let quiet = put(&s, "sx", "fact", "general", json!({}));
        let _ = quiet;
        let mut row = NewMemory::new("hid", "hidden", T);
        row.sensitive = true;
        Memories::new(&s).insert(&row).unwrap();
        let mut held = NewMemory::new("qd", "quarantined", T);
        held.metadata = json!({ "quarantined": true });
        Memories::new(&s).insert(&held).unwrap();
        let from = put(&s, "n1", "fact", "general", json!({}));
        let text = |to: &str| {
            args(json!({ "links": [{ "rel": "relates_to", "to": to }] }))
                .resolve(&s)
                .and_then(|p| p.add(&s, &from))
                .unwrap_err()
                .to_string()
        };
        let missing = text("ghost").replace("ghost", "X");
        assert_eq!(text("hid").replace("hid", "X"), missing);
        assert_eq!(text("qd").replace("qd", "X"), missing);
        let r = args(json!({ "source_dialog": "hid" }))
            .resolve(&s)
            .unwrap_err()
            .to_string();
        assert_eq!(
            r.replace("hid", "X"),
            args(json!({ "source_dialog": "ghost" }))
                .resolve(&s)
                .unwrap_err()
                .to_string()
                .replace("ghost", "X")
        );
        // A sensitive record may link to a sensitive one.
        let sens = {
            let mut r = NewMemory::new("s2", "sensitive source", T);
            r.sensitive = true;
            Memories::new(&s).insert(&r).unwrap();
            Memories::new(&s).get_live("s2").unwrap().unwrap()
        };
        args(json!({ "links": [{ "rel": "relates_to", "to": "hid" }] }))
            .resolve(&s)
            .unwrap()
            .add(&s, &sens)
            .unwrap();
    }

    #[test]
    fn a_supersedes_edge_keeps_the_retirement_protections() {
        let db = fixture();
        let s = db.store();
        let new = put(&s, "n1", "fact", "general", json!({}));
        let again = put(&s, "n2", "fact", "general", json!({}));
        let plan = |to: &str| {
            args(json!({ "links": [{ "rel": "supersedes", "to": to }] }))
                .resolve(&s)
                .unwrap()
        };
        plan("f1").add(&s, &new).unwrap();
        // A repeat by the same record is a no-op; another cannot take it over.
        plan("f1").add(&s, &new).unwrap();
        assert!(plan("f1").add(&s, &again).is_err());
        // A dialog is never retired.
        assert!(plan("g1").add(&s, &new).is_err());
        assert_eq!(
            Memories::new(&s)
                .get_live("f1")
                .unwrap()
                .unwrap()
                .superseded_by
                .as_deref(),
            Some("n1")
        );
    }

    #[test]
    fn an_empty_answers_clears_and_a_metadata_edit_keeps_the_mirror() {
        use crate::db::queries::update_memory_linked;
        use crate::kinds::StructuredFields;
        use crate::models::MemoryUpdateInput;
        let db = fixture();
        let s = db.store();
        let d = put(&s, "d1", "decision", "general", json!({ "rationale": "r" }));
        args(json!({ "answers": ["Q1048"] }))
            .resolve(&s)
            .unwrap()
            .add(&s, &d)
            .unwrap();
        let update = |v: Value, plan: &Plan| {
            let input: MemoryUpdateInput = serde_json::from_value(v).unwrap();
            update_memory_linked(&s, &input, &StructuredFields::default(), plan).unwrap()
        };
        // New metadata without `answers` must not drop what the edge says.
        update(
            json!({ "memory_id": "d1", "metadata": { "rationale": "r2" } }),
            &Plan::default(),
        );
        let m = Memories::new(&s).get_live("d1").unwrap().unwrap();
        assert_eq!(m.metadata["answers"], json!(["Q1048"]));
        // `answers: []` names the relation and clears it.
        let clear = args(json!({ "answers": [] })).resolve(&s).unwrap();
        assert!(!clear.is_empty());
        update(json!({ "memory_id": "d1" }), &clear);
        assert!(Links::new(&s)
            .from("d1", Some("answers"))
            .unwrap()
            .is_empty());
        let m = Memories::new(&s).get_live("d1").unwrap().unwrap();
        assert_eq!(m.metadata["answers"], json!([]));
    }

    #[test]
    fn replacing_answers_also_replaces_entries_no_link_backs_yet() {
        use crate::db::queries::update_memory_linked;
        use crate::kinds::StructuredFields;
        use crate::models::MemoryUpdateInput;
        let db = fixture();
        let s = db.store();
        // Before backfill: the metadata answers Q1048, with no link row.
        let d = put(
            &s,
            "d1",
            "decision",
            "general",
            json!({ "rationale": "r", "answers": ["Q1048"] }),
        );
        assert!(Links::new(&s).from("d1", None).unwrap().is_empty());
        let update = |plan: Plan| {
            let input: MemoryUpdateInput =
                serde_json::from_value(json!({ "memory_id": "d1" })).unwrap();
            update_memory_linked(&s, &input, &StructuredFields::default(), &plan).unwrap();
            Memories::new(&s).get_live("d1").unwrap().unwrap().metadata["answers"].clone()
        };
        let _ = d;
        assert_eq!(
            update(args(json!({ "answers": ["Q1049"] })).resolve(&s).unwrap()),
            json!(["Q1049"])
        );
        assert_eq!(
            update(args(json!({ "answers": [] })).resolve(&s).unwrap()),
            json!([])
        );
    }

    #[test]
    fn replacing_links_changes_the_version_a_stale_writer_holds() {
        use crate::db::queries::{update_memory_linked, version_of};
        use crate::kinds::StructuredFields;
        use crate::models::MemoryUpdateInput;
        let db = fixture();
        let s = db.store();
        let n = put(&s, "n1", "fact", "general", json!({}));
        let none = version_of(&s, &n).unwrap();
        assert_eq!(none, crate::version::of_memory(&n));
        let set = |to: &str, v: Option<&str>| {
            let plan = args(json!({ "links": [{ "rel": "relates_to", "to": to }] }))
                .resolve(&s)
                .unwrap();
            let input: MemoryUpdateInput =
                serde_json::from_value(json!({ "memory_id": "n1", "if_version": v })).unwrap();
            update_memory_linked(&s, &input, &StructuredFields::default(), &plan)
        };
        set("f1", Some(&none)).unwrap();
        let after = version_of(&s, &Memories::new(&s).get_live("n1").unwrap().unwrap()).unwrap();
        assert_ne!(after, none);
        // The second client still holds the first version.
        assert!(set("q1", Some(&none)).is_err());
        assert_eq!(Links::new(&s).from("n1", None).unwrap()[0].to_id, "f1");
        set("q1", Some(&after)).unwrap();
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
