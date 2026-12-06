//! Parity probe for the dialog store switch (#1655, D228, D240). Read only.
//!
//! Before the host moves to `primary`, each query is run against dialogs on
//! both read paths: the `memories` keyword index (what `shadow` ranks) and
//! what `primary` ranks (D81, D212, D239): the dialogs `memories` matches by
//! their tags or category, then the dialog store's keyword index hits, the
//! two alternating. Both sides see every dialog row whose text the store
//! keeps ([`crate::dialog::is_store_dialog`]), sensitive and quarantined
//! ones included, so the comparison is about the indexes, not about
//! visibility.
//!
//! The pass rule (D240): the same dialog ids in each side's top `limit`. A
//! different order inside the top is reported, not a finding, because the
//! two indexes score over different corpora. When the tops hold different
//! ids, both sides filled `limit`, and each side's top is found in the other
//! side's hits to [`depth`], the query is `ranked_apart`: reported, not a
//! finding, since a broad query's tops differ by ranking only. Anything else
//! is `differing`, a finding.
//!
//! The paths are called directly, whatever `REMIND_ME_DIALOG_STORE` says, so
//! the probe runs in `shadow` before the switch.
//!
//! A pass needs queries known to hit: the operator checks that their
//! expected dialogs appear, and reads `empty` beside `differing`. A run where
//! every query is empty is a finding. The per-query lists name dialog ids,
//! sensitive and quarantined ones included, and carry the query text: they
//! stay with the operator, and only the counts are shared.
//!
//! Read only means no dialog data and no index schema is written: the index
//! is opened with read-only flags and never created. Its shared lock file
//! and SQLite's own sidecar files (`-wal`, `-shm`) may still be touched.

use crate::db::dialogs::DialogStore;
use crate::db::memories::{matches_fields, KeywordFilter, Memories};
use crate::db::sqlite::{SqliteDialogIndex, SqliteDialogs};
use crate::db::{Result, Store, StoreError};
use crate::models::{Memory, DIALOG_CATEGORY};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};

/// The design's top: 20 ids per query.
pub const DEFAULT_LIMIT: usize = 20;

/// The most ids per query the probe compares.
pub const MAX_LIMIT: usize = 100;

/// One query on both paths.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryParity {
    pub query: String,
    /// Dialog ids from the `memories` index, best first.
    pub memories: Vec<String>,
    /// Dialog ids as `primary` ranks them, best first.
    pub store: Vec<String>,
    /// Both sides hold the same ids.
    pub same_ids: bool,
    /// Both sides hold the same ids in the same order.
    pub same_order: bool,
    /// The ids differ, but both sides filled the top and each side's top is
    /// found in the other side's hits to [`depth`].
    #[serde(default)]
    pub ranked_apart: bool,
}

/// What [`probe`] found.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    pub limit: usize,
    pub queries: Vec<QueryParity>,
    /// Queries with no hit on either side: a pass that shows nothing.
    pub empty: u64,
    /// Queries whose sides hold different ids: findings.
    pub differing: u64,
    /// Queries with the same ids in another order: reported only.
    pub order_differs: u64,
    /// Queries whose full tops differ by ranking only: reported only.
    #[serde(default)]
    pub ranked_apart: u64,
}

impl Report {
    /// Queries whose two sides differ, plus one when every query found
    /// nothing on either side: such a run shows no parity at all.
    pub fn findings(&self) -> usize {
        let all_empty = !self.queries.is_empty() && self.empty as usize == self.queries.len();
        self.differing as usize + usize::from(all_empty)
    }
}

/// Run each of `queries` on both paths and compare the top `limit` ids.
///
/// # Errors
///
/// [`StoreError::Invalid`] for no queries or a `limit` outside
/// 1..=[`MAX_LIMIT`], when there is no dialog store beside the database, and
/// when the store has no built index (`dialogs reindex` builds it; the
/// probe opens it read only and never creates it): a path that
/// cannot be compared is never a pass. The store's error when either index
/// cannot be read.
pub fn probe(store: &Store<'_>, queries: &[String], limit: usize) -> Result<Report> {
    if queries.is_empty() {
        return Err(StoreError::Invalid(
            "the parity probe needs at least one query".into(),
        ));
    }
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(StoreError::Invalid(format!(
            "the parity limit must be 1 to {MAX_LIMIT}, not {limit}"
        )));
    }
    let Some(file) = crate::dialog_reconcile::store_file(store) else {
        return Err(StoreError::Invalid(
            "the parity probe needs the dialog store beside the database, and there is none".into(),
        ));
    };
    let dialogs = SqliteDialogs::open_read_only(&file)?;
    // Read only: an absent or unbuilt index is an error, never created here.
    let index = crate::dialog_index::open_built(store)?;
    let mut report = Report {
        limit,
        ..Report::default()
    };
    for query in queries {
        let parity = compare(&index, &dialogs, store, query, limit)?;
        match (parity.same_ids, parity.same_order, parity.ranked_apart) {
            (false, _, true) => report.ranked_apart += 1,
            (false, _, false) => report.differing += 1,
            (true, false, _) => report.order_differs += 1,
            (true, true, _) => {}
        }
        if parity.memories.is_empty() && parity.store.is_empty() {
            report.empty += 1;
        }
        report.queries.push(parity);
    }
    Ok(report)
}

/// How deep each side is read when the tops differ: ten tops, at most
/// 1000 ids (D240).
pub fn depth(limit: usize) -> usize {
    (limit * 10).min(1000)
}

/// `query` on both paths.
fn compare(
    index: &SqliteDialogIndex,
    dialogs: &SqliteDialogs,
    store: &Store<'_>,
    query: &str,
    limit: usize,
) -> Result<QueryParity> {
    let deep = depth(limit).max(limit);
    let phrases = crate::fts::query_phrases(query);
    let any = |_: &Memory| true;
    let shadow = from_memories(store, &phrases, deep, &any)?;
    // Primary's `memories` lane, filtered before its depth as search does.
    let by_fields = |m: &Memory| matches_fields(m, &phrases);
    let fields = held(dialogs, from_memories(store, &phrases, deep, &by_fields)?)?;
    let taken: HashSet<&String> = fields.iter().collect();
    let not_taken = |m: &Memory| !taken.contains(&m.id);
    let ranked = crate::dialog_index::ranked_in(index, store, query, deep, &not_taken)?;
    let indexed = held(dialogs, ranked.into_iter().map(|(m, _)| m.id).collect())?;
    let primary = alternate(fields, indexed, deep);
    Ok(classify(query, &shadow, &primary, limit))
}

/// The `ids` the dialog store holds, in order. Primary search cannot read
/// a dialog's text without its store row, so a hit from either lane whose
/// row is gone (a `memories` match never moved, or a stale index entry) is
/// not a primary hit, and the query differs.
fn held(dialogs: &SqliteDialogs, ids: Vec<String>) -> Result<Vec<String>> {
    let mut kept = Vec::with_capacity(ids.len());
    for id in ids {
        if dialogs.get(&id)?.is_some() {
            kept.push(id);
        }
    }
    Ok(kept)
}

/// `first` and `second` in turn, `first` leading, as primary search merges
/// `memories`' matches with the dialog index's hits; at most `limit`.
fn alternate(first: Vec<String>, second: Vec<String>, limit: usize) -> Vec<String> {
    let mut merged = Vec::with_capacity(first.len() + second.len());
    let (mut a, mut b) = (first.into_iter(), second.into_iter());
    loop {
        let (x, y) = (a.next(), b.next());
        if x.is_none() && y.is_none() {
            break;
        }
        merged.extend(x);
        merged.extend(y);
    }
    merged.truncate(limit);
    merged
}

/// The parity of two ranked id lists read past `limit` (D240).
fn classify(query: &str, shadow: &[String], primary: &[String], limit: usize) -> QueryParity {
    let top = |ids: &[String]| ids.iter().take(limit).cloned().collect::<Vec<_>>();
    let (memories, store_ids) = (top(shadow), top(primary));
    let set = |ids: &[String]| ids.iter().cloned().collect::<BTreeSet<_>>();
    let same_ids = set(&memories) == set(&store_ids);
    let within = |ids: &[String], deep: &[String]| {
        let deep = set(deep);
        ids.iter().all(|id| deep.contains(id))
    };
    let ranked_apart = !same_ids
        && memories.len() == limit
        && store_ids.len() == limit
        && within(&memories, primary)
        && within(&store_ids, shadow);
    QueryParity {
        query: query.to_string(),
        same_order: memories == store_ids,
        same_ids,
        ranked_apart,
        memories,
        store: store_ids,
    }
}

/// The best `limit` store-kept dialog ids for `phrases` from `memories`
/// that `keep` admits, filtered before the limit.
fn from_memories(
    store: &Store<'_>,
    phrases: &[String],
    limit: usize,
    keep: &dyn Fn(&Memory) -> bool,
) -> Result<Vec<String>> {
    if phrases.is_empty() {
        return Ok(Vec::new());
    }
    let filter = KeywordFilter {
        category: Some(DIALOG_CATEGORY.to_string()),
        include_sensitive: true,
        ..KeywordFilter::default()
    };
    let skip = |m: &Memory| !crate::dialog::is_store_dialog(m) || !keep(m);
    Ok(Memories::new(store)
        .keyword_hits_skipping(phrases, &filter, limit, &skip)?
        .into_iter()
        .map(|(m, _)| m.id)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::{alternate, classify, depth};

    fn ids(n: std::ops::Range<usize>) -> Vec<String> {
        n.map(|i| format!("d{i:03}")).collect()
    }

    #[test]
    fn tops_that_differ_by_rank_only_are_ranked_apart() {
        assert_eq!((depth(20), depth(100), depth(500)), (200, 1000, 1000));
        let shadow = ids(0..30);
        let mut primary = ids(0..30);
        primary.swap(0, 25);
        let parity = classify("q", &shadow, &primary, 20);
        assert!(!parity.same_ids && parity.ranked_apart, "{parity:?}");
        assert_eq!(parity.memories.len(), 20);
    }

    #[test]
    fn a_missing_dialog_differs_however_broad_the_query() {
        let shadow = ids(0..30);
        let mut primary = ids(0..30);
        primary.remove(3);
        let parity = classify("q", &shadow, &primary, 20);
        assert!(!parity.same_ids && !parity.ranked_apart, "{parity:?}");
        let short = classify("q", &ids(0..5), &ids(0..4), 20);
        assert!(
            !short.ranked_apart,
            "a side under the limit is compared whole"
        );
        let same = classify("q", &ids(0..5), &ids(0..5), 20);
        assert!(same.same_ids && same.same_order && !same.ranked_apart);
    }

    #[test]
    fn primary_alternates_field_matches_with_index_hits() {
        let merged = alternate(ids(0..1), ids(5..8), 3);
        assert_eq!(merged, ["d000", "d005", "d006"]);
    }
}
