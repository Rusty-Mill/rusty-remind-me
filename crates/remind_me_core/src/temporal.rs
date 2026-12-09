//! Search across time (card #1724): what was recorded by T (`as_of`, record
//! time) and what held at T in the world (`valid_at`, world time).
//!
//! A superseded memory is not in the keyword or vector index, so this is a
//! scan over every undeleted row, scored by query-term overlap. It is a
//! different tool from the ranked search, not a filter on it.

use crate::db::memories::Memories;
use crate::db::{Result, Store, StoreError};
use crate::kinds::OccurredAt;
use crate::models::{Memory, MemorySearchInput};
use crate::time_window::{parse_rfc3339, resolve_instant};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Most hops followed along a supersede chain before giving up.
const CHAIN_HOPS: usize = 32;

/// The two instants a search asks about, resolved at the boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemporalQuery {
    pub as_of: Option<DateTime<Utc>>,
    pub valid_at: Option<DateTime<Utc>>,
}

impl TemporalQuery {
    /// `None` when neither argument is set; an error naming a bad one.
    pub fn of(input: &MemorySearchInput, now: DateTime<Utc>) -> Result<Option<Self>> {
        let at = |name: &str, v: &Option<String>| {
            v.as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(|v| resolve_instant(name, v, now).map_err(StoreError::Invalid))
                .transpose()
        };
        let query = Self {
            as_of: at("as_of", &input.as_of)?,
            valid_at: at("valid_at", &input.valid_at)?,
        };
        Ok((query.as_of.is_some() || query.valid_at.is_some()).then_some(query))
    }
}

/// How one hit was placed in time, reported beside it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemporalNote {
    pub id: String,
    /// The memory now at the end of this one's supersede chain; `None` when
    /// this one is current.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_id: Option<String>,
    /// When it stopped being believed, as stamped (`metadata.superseded_at`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub superseded_at: Option<String>,
    /// The time came from a fallback: `superseded_at` was missing so
    /// `updated_at` stood in, or no validity or `occurred_at` was set so
    /// record time stood in for world time.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub approximate: bool,
}

/// What a temporal search found.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemporalReport {
    pub as_of: Option<String>,
    pub valid_at: Option<String>,
    pub notes: Vec<TemporalNote>,
}

/// When `m` stopped being believed, and whether that is a fallback.
/// `None` for a memory that is still current.
pub fn superseded_at(m: &Memory) -> Option<(DateTime<Utc>, bool)> {
    m.superseded_by.as_ref()?;
    let stamped = m
        .metadata
        .get("superseded_at")
        .and_then(|v| v.as_str())
        .and_then(parse_rfc3339);
    match stamped {
        Some(at) => Some((at, false)),
        None => parse_rfc3339(&m.updated_at).map(|at| (at, true)),
    }
}

/// The id at the end of `id`'s supersede chain, over `by_id`'s memories.
/// `None` when `id` is current, unknown, or the chain loops or is too long.
pub fn chain_end(by_id: &HashMap<&str, &Memory>, id: &str) -> Option<String> {
    let mut at = *by_id.get(id)?;
    for _ in 0..CHAIN_HOPS {
        let next = at.superseded_by.as_deref()?;
        match by_id.get(next) {
            Some(m) if m.superseded_by.is_some() => at = m,
            Some(_) => return Some(next.to_string()),
            // The target is deleted or gone: the last known id still points
            // at what replaced it.
            None => return Some(next.to_string()),
        }
    }
    None
}

/// The end of `memory`'s supersede chain, read from the store; for `get`.
pub fn current_id(store: &Store<'_>, memory: &Memory) -> Result<Option<String>> {
    let mut at = memory.clone();
    for _ in 0..CHAIN_HOPS {
        let Some(next) = at.superseded_by.clone() else {
            return Ok((at.id != memory.id).then_some(at.id));
        };
        match Memories::new(store).get_live(&next)? {
            Some(m) if m.id != memory.id => at = m,
            Some(_) => return Ok(None),
            None => return Ok(Some(next)),
        }
    }
    Ok(None)
}

/// Whether `m` was recorded and still believed at `t`; the bool is set when
/// the supersede time is a fallback.
fn recorded_by(m: &Memory, t: DateTime<Utc>) -> Option<bool> {
    if parse_rfc3339(&m.created_at)? > t {
        return None;
    }
    match superseded_at(m) {
        Some((at, approx)) => (at > t).then_some(approx),
        None => Some(false),
    }
}

/// Whether `m` held in the world at `t`; the bool is set when no validity or
/// `occurred_at` was recorded and record time stood in.
fn held_at(m: &Memory, t: DateTime<Utc>) -> Option<bool> {
    let from = m.valid_from.as_deref().and_then(parse_rfc3339);
    let until = m.valid_until.as_deref().and_then(parse_rfc3339);
    if from.is_some() || until.is_some() {
        let ok = from.is_none_or(|f| f <= t) && until.is_none_or(|u| t < u);
        return ok.then_some(false);
    }
    match OccurredAt::of(&m.metadata) {
        Some(OccurredAt::At(at)) => (at.date_naive() == t.date_naive()).then_some(false),
        Some(OccurredAt::Span { from, to }) => (from <= t && t <= to).then_some(false),
        None => recorded_by(m, t).map(|_| true),
    }
}

fn terms(query: &str) -> Vec<String> {
    query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.chars().count() > 1)
        .map(str::to_lowercase)
        .collect()
}

/// Share of `terms` found in `m`'s content, 0.0..=1.0.
fn overlap(m: &Memory, terms: &[String]) -> f64 {
    let text = m.content.to_lowercase();
    let hit = terms.iter().filter(|t| text.contains(t.as_str())).count();
    hit as f64 / terms.len() as f64
}

/// Memories matching `input` at the instants in `query`, best first, with a
/// note for each. Filters beyond time: category, scope, sensitivity,
/// quarantine and raw dialogs follow the ranked search.
pub fn search(
    store: &Store<'_>,
    input: &MemorySearchInput,
    query: &TemporalQuery,
) -> Result<(Vec<(Memory, f64)>, TemporalReport)> {
    let all = Memories::new(store).all_live()?;
    let by_id: HashMap<&str, &Memory> = all.iter().map(|m| (m.id.as_str(), m)).collect();
    let scope = input.scope.resolve(store)?;
    let narrowing = crate::db::queries::resolve_narrowing(store, input)?;
    let words = terms(&input.query);
    let now = Utc::now();
    let mut report = TemporalReport {
        as_of: query.as_of.map(|t| t.to_rfc3339()),
        valid_at: query.valid_at.map(|t| t.to_rfc3339()),
        notes: Vec::new(),
    };
    let mut hits: Vec<(Memory, f64, TemporalNote)> = Vec::new();
    for m in &all {
        let Some(narrowing) = narrowing.as_ref() else {
            break;
        };
        let admitted = (input.include_sensitive || !m.sensitive)
            && (input.include_quarantined || !crate::quarantine::is_quarantined(&m.metadata))
            && input.category.as_ref().is_none_or(|c| &m.category == c)
            && (input.ranks_raw() || !crate::db::memories::is_raw_category(&m.category))
            && scope.matches_memory(m)
            && narrowing.admits(m)
            && input.window.contains_memory(m)
            && m.confidence >= input.min_confidence
            && (input.min_vitality <= 0.0
                || crate::vitality::effective_vitality(m, now) >= input.min_vitality);
        if !admitted {
            continue;
        }
        let mut approximate = false;
        if let Some(t) = query.as_of {
            match recorded_by(m, t) {
                Some(approx) => approximate |= approx,
                None => continue,
            }
        }
        if let Some(t) = query.valid_at {
            match held_at(m, t) {
                Some(approx) => approximate |= approx,
                None => continue,
            }
        }
        let score = if words.is_empty() {
            1.0
        } else {
            overlap(m, &words)
        };
        if score <= 0.0 {
            continue;
        }
        let note = TemporalNote {
            id: m.id.clone(),
            current_id: chain_end(&by_id, &m.id),
            superseded_at: m
                .metadata
                .get("superseded_at")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            approximate: approximate || superseded_at(m).is_some_and(|(_, a)| a),
        };
        hits.push((m.clone(), score, note));
    }
    hits.sort_by(|a, b| {
        b.1.total_cmp(&a.1)
            .then_with(|| b.0.created_at.cmp(&a.0.created_at))
            .then_with(|| a.0.id.cmp(&b.0.id))
    });
    hits.truncate(input.limit);
    let mut found = Vec::with_capacity(hits.len());
    for (m, score, note) in hits {
        report.notes.push(note);
        found.push((m, score));
    }
    Ok((found, report))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem(id: &str, created: &str) -> Memory {
        let new = crate::db::memories::NewMemory::new(id, id, created);
        crate::db::engine::memories::MemoryRow::from_new(&new).to_memory()
    }

    fn t(s: &str) -> DateTime<Utc> {
        parse_rfc3339(s).unwrap()
    }

    #[test]
    fn a_superseded_row_without_a_stamp_falls_back_to_updated_at() {
        let mut m = mem("a", "2026-01-01T00:00:00Z");
        m.updated_at = "2026-02-01T00:00:00Z".into();
        m.superseded_by = Some("b".into());
        let (at, approx) = superseded_at(&m).unwrap();
        assert_eq!(at, t("2026-02-01T00:00:00Z"));
        assert!(approx);
        m.metadata = serde_json::json!({"superseded_at": "2026-01-15T00:00:00Z"});
        let (at, approx) = superseded_at(&m).unwrap();
        assert_eq!(at, t("2026-01-15T00:00:00Z"));
        assert!(!approx);
    }

    #[test]
    fn record_time_keeps_what_was_not_yet_superseded() {
        let mut m = mem("a", "2026-01-01T00:00:00Z");
        m.superseded_by = Some("b".into());
        m.metadata = serde_json::json!({"superseded_at": "2026-03-01T00:00:00Z"});
        assert_eq!(recorded_by(&m, t("2026-02-01T00:00:00Z")), Some(false));
        assert_eq!(recorded_by(&m, t("2026-04-01T00:00:00Z")), None);
        assert_eq!(
            recorded_by(&m, t("2025-12-01T00:00:00Z")),
            None,
            "not yet created"
        );
    }

    #[test]
    fn world_time_reads_validity_then_occurred_at_then_record_time() {
        let mut m = mem("a", "2026-01-01T00:00:00Z");
        m.valid_from = Some("2026-02-01T00:00:00Z".into());
        m.valid_until = Some("2026-03-01T00:00:00Z".into());
        assert_eq!(held_at(&m, t("2026-02-10T00:00:00Z")), Some(false));
        assert_eq!(
            held_at(&m, t("2026-03-01T00:00:00Z")),
            None,
            "until is exclusive"
        );
        let mut o = mem("o", "2026-05-01T00:00:00Z");
        o.metadata = serde_json::json!({"occurred_at": "2026-01-10T09:00:00Z"});
        assert_eq!(held_at(&o, t("2026-01-10T20:00:00Z")), Some(false));
        assert_eq!(held_at(&o, t("2026-01-11T00:00:00Z")), None);
        let r = mem("r", "2026-01-01T00:00:00Z");
        assert_eq!(
            held_at(&r, t("2026-02-01T00:00:00Z")),
            Some(true),
            "approximate"
        );
    }

    #[test]
    fn chain_end_follows_links_and_survives_a_loop() {
        let mut a = mem("a", "2026-01-01T00:00:00Z");
        let mut b = mem("b", "2026-01-02T00:00:00Z");
        let c = mem("c", "2026-01-03T00:00:00Z");
        a.superseded_by = Some("b".into());
        b.superseded_by = Some("c".into());
        let map: HashMap<&str, &Memory> =
            [&a, &b, &c].iter().map(|m| (m.id.as_str(), *m)).collect();
        assert_eq!(chain_end(&map, "a").as_deref(), Some("c"));
        assert_eq!(chain_end(&map, "c"), None);
        let mut c2 = c.clone();
        c2.superseded_by = Some("a".into());
        let looped: HashMap<&str, &Memory> =
            [&a, &b, &c2].iter().map(|m| (m.id.as_str(), *m)).collect();
        assert_eq!(chain_end(&looped, "a"), None);
    }
}
