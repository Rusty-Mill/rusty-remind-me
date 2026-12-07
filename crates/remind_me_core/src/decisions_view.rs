//! The dashboard's Decisions screen (card #1692): every decision in one of
//! four groups, with its review state and the standing decisions it may
//! contradict. Read-only; `GET /api/decisions` serves it (#764 API decision,
//! 2026-12-04).
//!
//! # Groups
//!
//! Each decision is in exactly one, first match wins:
//! 1. `resolved`: an `outcome` is set, or `superseded_by` is. Nothing is left
//!    to decide.
//! 2. `contradicted`: it conflicts with another standing decision by the rule
//!    [`contradictions::decision_conflicts`] uses on save.
//! 3. `due`: its review date has passed ([`review::ReviewState::Due`]).
//! 4. `open`: the rest.
//!
//! # Contradictions in one pass
//!
//! `decision_conflicts` answers for one decision; asked of every decision on
//! one request it would scan the links once per decision. Here the pairs come
//! from one call to the contradiction queue's pairing
//! ([`Curation::contradiction_pairs`]: memories sharing a non-hub entity),
//! narrowed to standing decision pairs in one project, plus same-claim
//! pairs among standing decisions, each checked by the same `conflict` rule.
//!
//! Sensitive and quarantined decisions are left out, as from the decisions
//! log: the screen is a list nobody asked for row by row.

use crate::contradictions::{self, MAX_ENTITY_FANOUT};
use crate::db::curation::Curation;
use crate::db::memories::Memories;
use crate::db::{Result, Store};
use crate::decisions_log::{event_day, metadata_str};
use crate::models::Memory;
use crate::review::{self, ReviewState};
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

const DECISION: &str = "decision";

/// Where a decision sits on the screen. Ordered as the screen shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionGroup {
    Open,
    Due,
    Contradicted,
    Resolved,
}

/// How many decisions each group holds. Every group is present, zero or not.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct GroupCounts {
    pub open: usize,
    pub due: usize,
    pub contradicted: usize,
    pub resolved: usize,
}

impl GroupCounts {
    fn add(&mut self, group: DecisionGroup) {
        match group {
            DecisionGroup::Open => self.open += 1,
            DecisionGroup::Due => self.due += 1,
            DecisionGroup::Contradicted => self.contradicted += 1,
            DecisionGroup::Resolved => self.resolved += 1,
        }
    }
}

/// One decision as the screen shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DecisionEntry {
    pub id: String,
    /// The statement: the whole `content`, as the decisions log keeps it.
    pub content: String,
    pub rationale: Option<String>,
    /// `metadata.decision_ref`, such as `D1007`.
    pub decision_ref: Option<String>,
    /// `metadata.tag`: `stated`, `default` or `agreed` as written.
    pub tag: Option<String>,
    pub project: Option<String>,
    /// The decision's day, `YYYY-MM-DD`, as the decisions log dates it.
    pub date: Option<String>,
    pub created_at: String,
    pub group: DecisionGroup,
    pub review_state: ReviewState,
    /// `metadata.review.due`, as stored.
    pub review_due: Option<String>,
    pub outcome: Option<String>,
    /// The decision that replaced this one, when that is a listed decision
    /// too; a hidden or non-decision successor is left out (the decision
    /// still counts as resolved).
    pub superseded_by: Option<String>,
    /// The decisions this one replaced, by id.
    pub supersedes: Vec<String>,
    /// The standing decisions this one may contradict, by id. Empty unless
    /// the decision is standing itself.
    pub conflicts: Vec<String>,
    /// The questions this decision answers (its `metadata.answers`, matched
    /// as the questions log matches them), by id and number (#1714, D244).
    pub answers: Vec<crate::questions_view::RefLink>,
}

/// The whole screen: counts, then every decision newest first.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DecisionsView {
    pub counts: GroupCounts,
    pub decisions: Vec<DecisionEntry>,
}

/// Which decisions a view lists.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ViewQuery {
    /// Case-insensitive; `None` or blank is every project.
    pub project: Option<String>,
    /// Also list decisions no longer live ([`crate::decisions_log::is_live`]):
    /// superseded, reverted or abandoned. Off lists the live ones (D232).
    pub include_resolved: bool,
}

/// The screen `query` asks for as of now, read from `store`.
pub fn view(store: &Store<'_>, query: &ViewQuery) -> Result<DecisionsView> {
    view_at(store, query, Utc::now())
}

/// [`view`] as of `now`.
pub fn view_at(store: &Store<'_>, query: &ViewQuery, now: DateTime<Utc>) -> Result<DecisionsView> {
    let decisions: Vec<Memory> = Memories::new(store)
        .live_of_type(DECISION)?
        .into_iter()
        .filter(shown)
        .collect();
    let pairs = Curation::new(store).contradiction_pairs(MAX_ENTITY_FANOUT, None, usize::MAX)?;
    let questions = Memories::new(store).live_of_type(crate::decision_ref::Log::Question.kind())?;
    let mut view = view_of(&decisions, &pairs, query, now);
    attach_answers(&mut view, &decisions, &questions);
    Ok(view)
}

/// Fill each entry's `answers` from `questions`. Decisions with no
/// `answers` metadata are skipped without scanning the questions.
pub fn attach_answers(view: &mut DecisionsView, decisions: &[Memory], questions: &[Memory]) {
    let by_id: HashMap<&str, &Memory> = decisions.iter().map(|d| (d.id.as_str(), d)).collect();
    for entry in &mut view.decisions {
        let Some(decision) = by_id.get(entry.id.as_str()) else {
            continue;
        };
        if decision.metadata.get("answers").is_some() {
            entry.answers = crate::questions_view::answered_by(decision, questions);
        }
    }
}

/// [`view`] over `decisions` and the entity-sharing `pairs` already read.
/// Pairs naming anything but two of `decisions` are ignored, so the queue's
/// pairs over every memory can be passed as they are.
pub fn view_of(
    decisions: &[Memory],
    pairs: &[(String, String)],
    query: &ViewQuery,
    now: DateTime<Utc>,
) -> DecisionsView {
    let shown: Vec<&Memory> = decisions.iter().filter(|m| shown(m)).collect();
    let conflicts = conflicts(&shown, pairs);
    let mut supersedes: HashMap<&str, Vec<String>> = HashMap::new();
    for m in &shown {
        if let Some(by) = m.superseded_by.as_deref() {
            supersedes.entry(by).or_default().push(m.id.clone());
        }
    }
    // A replacement is named only when it is itself a listed decision: a
    // sensitive, quarantined or deleted successor stays unmentioned.
    let visible: HashSet<&str> = shown.iter().map(|m| m.id.as_str()).collect();
    let wanted = |m: &&&Memory| {
        (query.include_resolved || crate::decisions_log::is_live(m))
            && query.project.as_deref().is_none_or(|p| in_project(m, p))
    };
    let mut entries: Vec<DecisionEntry> = shown
        .iter()
        .filter(wanted)
        .map(|m| {
            let mut replaced = supersedes.remove(m.id.as_str()).unwrap_or_default();
            replaced.sort();
            let mut e = entry(m, now, replaced, conflicts.get(m.id.as_str()));
            e.superseded_by = e.superseded_by.filter(|by| visible.contains(by.as_str()));
            e
        })
        .collect();
    entries.sort_by(|a, b| (&b.date, &b.created_at, &b.id).cmp(&(&a.date, &a.created_at, &a.id)));
    let mut counts = GroupCounts::default();
    for e in &entries {
        counts.add(e.group);
    }
    DecisionsView {
        counts,
        decisions: entries,
    }
}

/// Whether a decision may appear at all: a decision, not deleted, sensitive
/// or quarantined.
fn shown(memory: &Memory) -> bool {
    memory.memory_type.as_deref() == Some(DECISION)
        && memory.deleted_at.is_none()
        && !memory.sensitive
        && !crate::quarantine::is_quarantined(&memory.metadata)
}

fn in_project(memory: &Memory, project: &str) -> bool {
    let project = project.trim();
    project.is_empty()
        || memory
            .project
            .as_deref()
            .is_some_and(|p| p.trim().eq_ignore_ascii_case(project))
}

/// Closed out: any outcome (`carded` and `done` included: carried out), a
/// replacement, or a review that found it reverted (D232).
fn is_resolved(memory: &Memory, review_state: ReviewState) -> bool {
    memory.outcome.is_some()
        || memory.superseded_by.is_some()
        || review_state == ReviewState::Reverted
}

/// Still in force: neither superseded nor resolved as reverted, abandoned or
/// superseded. The rule `decision_neighbours` holds a neighbour to.
fn standing(memory: &Memory) -> bool {
    memory.superseded_by.is_none()
        && !matches!(
            memory.outcome.as_deref(),
            Some("reverted" | "abandoned" | "superseded")
        )
}

fn same_project(a: &Memory, b: &Memory) -> bool {
    match (&a.project, &b.project) {
        (Some(pa), Some(pb)) => pa.eq_ignore_ascii_case(pb),
        (None, None) => true,
        _ => false,
    }
}

fn folded(s: &Option<String>) -> Option<String> {
    s.as_deref().map(|s| s.trim().to_lowercase())
}

/// For each standing decision, the standing decisions in its project it
/// conflicts with, in id order.
fn conflicts<'m>(
    shown: &[&'m Memory],
    pairs: &[(String, String)],
) -> HashMap<&'m str, BTreeSet<String>> {
    let standing: HashMap<&str, &Memory> = shown
        .iter()
        .filter(|m| standing(m))
        .map(|m| (m.id.as_str(), *m))
        .collect();
    let mut candidates: BTreeMap<(&str, &str), bool> = BTreeMap::new();
    for (a, b) in pairs {
        if let (Some((a, _)), Some((b, _))) = (
            standing.get_key_value(a.as_str()),
            standing.get_key_value(b.as_str()),
        ) {
            candidates.insert(ordered(a, b), true);
        }
    }
    // Same claim with no shared entity: grouped by folded subject and
    // predicate, so only rows that can conflict are paired.
    let mut by_claim: HashMap<(String, String), Vec<&str>> = HashMap::new();
    for (id, m) in &standing {
        if let (Some(s), Some(p)) = (folded(&m.subject), folded(&m.predicate)) {
            by_claim.entry((s, p)).or_default().push(id);
        }
    }
    for ids in by_claim.values() {
        for (i, a) in ids.iter().enumerate() {
            for b in &ids[i + 1..] {
                candidates.entry(ordered(a, b)).or_insert(false);
            }
        }
    }
    let mut found: HashMap<&str, BTreeSet<String>> = HashMap::new();
    for ((a, b), shares_entity) in candidates {
        let (ma, mb) = (standing[a], standing[b]);
        if !same_project(ma, mb) || contradictions::conflict(ma, mb, shares_entity).is_none() {
            continue;
        }
        found
            .entry(ma.id.as_str())
            .or_default()
            .insert(b.to_string());
        found
            .entry(mb.id.as_str())
            .or_default()
            .insert(a.to_string());
    }
    found
}

fn ordered<'a>(a: &'a str, b: &'a str) -> (&'a str, &'a str) {
    if a <= b {
        (a, b)
    } else {
        (b, a)
    }
}

fn entry(
    m: &Memory,
    now: DateTime<Utc>,
    supersedes: Vec<String>,
    conflicts: Option<&BTreeSet<String>>,
) -> DecisionEntry {
    let conflicts: Vec<String> = conflicts
        .map(|c| c.iter().cloned().collect())
        .unwrap_or_default();
    let review_state = review::state(m, now);
    let group = if is_resolved(m, review_state) {
        DecisionGroup::Resolved
    } else if !conflicts.is_empty() {
        DecisionGroup::Contradicted
    } else if review_state == ReviewState::Due {
        DecisionGroup::Due
    } else {
        DecisionGroup::Open
    };
    let text = |key: &str| metadata_str(m, key).map(str::to_string);
    DecisionEntry {
        id: m.id.clone(),
        content: m.content.clone(),
        rationale: text("rationale"),
        decision_ref: text("decision_ref"),
        tag: text("tag"),
        project: m.project.clone(),
        date: event_day(m),
        created_at: m.created_at.clone(),
        group,
        review_state,
        review_due: review::review_due(m).map(str::to_string),
        outcome: m.outcome.clone(),
        superseded_by: m.superseded_by.clone(),
        supersedes,
        conflicts,
        answers: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::engine::memories::MemoryRow;
    use crate::db::memories::NewMemory;
    use serde_json::json;

    fn now() -> DateTime<Utc> {
        "2026-12-06T00:00:00Z".parse().expect("valid instant")
    }

    fn decision(id: &str, content: &str) -> Memory {
        let mut row = NewMemory::new(id, content, "2026-12-01T10:00:00Z");
        row.memory_type = DECISION.into();
        row.project = Some("remind-me".to_string());
        MemoryRow::from_new(&row).to_memory()
    }

    fn all_of() -> ViewQuery {
        ViewQuery {
            project: None,
            include_resolved: true,
        }
    }

    #[test]
    fn a_hidden_successor_is_never_named() {
        let mut old = decision("old", "x");
        old.superseded_by = Some("secret".into());
        let mut secret = decision("secret", "y");
        secret.sensitive = true;
        let mut kept = decision("kept", "z");
        kept.superseded_by = Some("new".into());
        let view = view_of(
            &[old, secret, kept, decision("new", "w")],
            &[],
            &all_of(),
            now(),
        );
        let old = view
            .decisions
            .iter()
            .find(|d| d.id == "old")
            .expect("listed");
        assert_eq!(old.superseded_by, None);
        assert_eq!(old.group, DecisionGroup::Resolved, "still resolved");
        let kept = view
            .decisions
            .iter()
            .find(|d| d.id == "kept")
            .expect("listed");
        assert_eq!(kept.superseded_by.as_deref(), Some("new"));
    }

    #[test]
    fn without_include_resolved_only_live_decisions_are_listed() {
        let mut done = decision("done", "x");
        done.outcome = Some("done".into());
        let mut gone = decision("gone", "y");
        gone.outcome = Some("abandoned".into());
        let mut old = decision("old", "z");
        old.superseded_by = Some("done".into());
        let view = view_of(&[done, gone, old], &[], &ViewQuery::default(), now());
        let listed: Vec<&str> = view.decisions.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(listed, ["done"], "done stays live");
        assert_eq!(view.counts.resolved, 1);
    }

    fn ids(view: &DecisionsView, group: DecisionGroup) -> Vec<&str> {
        view.decisions
            .iter()
            .filter(|d| d.group == group)
            .map(|d| d.id.as_str())
            .collect()
    }

    #[test]
    fn groups_by_resolved_then_contradicted_then_due_then_open() {
        let mut due = decision("due", "use sqlite for the store");
        due.metadata = json!({ "review": { "due": "2026-12-01T00:00:00Z" } });
        let mut done = decision("done", "ship the dashboard");
        done.outcome = Some("done".into());
        let mut replaced = decision("old", "use the engine for the store");
        replaced.superseded_by = Some("new".into());
        let new = decision("new", "use sqlite as the store backend");
        let open = decision("open", "keep plain js");
        let mut a = decision("a", "the dashboard theme follows the os scheme");
        let mut b = decision("b", "the dashboard theme ignores the os scheme");
        for m in [&mut a, &mut b] {
            m.metadata = json!({ "review": { "due": "2026-12-01T00:00:00Z" } });
        }
        let pairs = vec![("a".to_string(), "b".to_string())];
        let all = [due, done, replaced, new, open, a, b];
        let view = view_of(&all, &pairs, &all_of(), now());

        assert_eq!(ids(&view, DecisionGroup::Resolved).len(), 2);
        let mut contradicted = ids(&view, DecisionGroup::Contradicted);
        contradicted.sort_unstable();
        assert_eq!(contradicted, ["a", "b"], "contradiction outranks due");
        assert_eq!(ids(&view, DecisionGroup::Due), ["due"]);
        let mut open = ids(&view, DecisionGroup::Open);
        open.sort_unstable();
        assert_eq!(open, ["new", "open"]);
        assert_eq!(
            view.counts,
            GroupCounts {
                open: 2,
                due: 1,
                contradicted: 2,
                resolved: 2
            }
        );
        let new = view
            .decisions
            .iter()
            .find(|d| d.id == "new")
            .expect("listed");
        assert_eq!(new.supersedes, ["old"]);
    }

    #[test]
    fn a_shared_entity_alone_is_no_contradiction() {
        let a = decision("a", "remind-me stores memories in sqlite");
        let b = decision("b", "mill board deploys on friday");
        let pairs = vec![("a".to_string(), "b".to_string())];
        let view = view_of(&[a, b], &pairs, &all_of(), now());
        assert_eq!(view.counts.contradicted, 0);
    }

    #[test]
    fn same_claim_conflicts_without_a_shared_entity() {
        let mut a = decision("a", "store backend");
        let mut b = decision("b", "store backend");
        for (m, object) in [(&mut a, "sqlite"), (&mut b, "engine")] {
            m.subject = Some("Store".into());
            m.predicate = Some("backend".into());
            m.object = Some(object.into());
        }
        let view = view_of(&[a, b], &[], &all_of(), now());
        assert_eq!(view.counts.contradicted, 2);
        assert_eq!(view.decisions[0].conflicts.len(), 1);
    }

    #[test]
    fn pairs_across_projects_or_with_resolved_decisions_do_not_count() {
        let a = decision("a", "the dashboard theme follows the os scheme");
        let mut b = decision("b", "the dashboard theme ignores the os scheme");
        b.project = Some("mill-board".into());
        let mut c = decision("c", "the dashboard theme ignores the os scheme");
        c.outcome = Some("abandoned".into());
        let pairs = vec![
            ("a".to_string(), "b".to_string()),
            ("a".to_string(), "c".to_string()),
        ];
        let view = view_of(&[a, b, c], &pairs, &all_of(), now());
        assert_eq!(view.counts.contradicted, 0);
    }

    #[test]
    fn sensitive_quarantined_and_other_kinds_are_left_out() {
        let mut secret = decision("s", "x");
        secret.sensitive = true;
        let mut held = decision("q", "y");
        held.metadata = json!({ "quarantined": true });
        let mut fact = decision("f", "z");
        fact.memory_type = Some("fact".into());
        let view = view_of(
            &[secret, held, fact, decision("ok", "w")],
            &[],
            &all_of(),
            now(),
        );
        let listed: Vec<&str> = view.decisions.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(listed, ["ok"]);
    }

    #[test]
    fn project_filter_is_case_insensitive() {
        let mut other = decision("o", "elsewhere");
        other.project = Some("Mill-Board".into());
        let view = view_of(
            &[decision("r", "here"), other],
            &[],
            &ViewQuery {
                project: Some("mill-board".into()),
                include_resolved: true,
            },
            now(),
        );
        let listed: Vec<&str> = view.decisions.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(listed, ["o"]);
        assert_eq!(view.counts.open, 1);
    }

    #[test]
    fn newest_first_with_fields_from_metadata() {
        let mut old = decision("old", "first");
        old.created_at = "2026-11-01T00:00:00Z".into();
        let mut new = decision("new", "second");
        new.metadata = json!({ "decision_ref": "D1007", "rationale": " why ", "tag": "stated" });
        let view = view_of(&[old, new], &[], &all_of(), now());
        let first = &view.decisions[0];
        assert_eq!(first.id, "new");
        assert_eq!(first.decision_ref.as_deref(), Some("D1007"));
        assert_eq!(first.rationale.as_deref(), Some("why"));
        assert_eq!(first.date.as_deref(), Some("2026-12-01"));
    }
}
