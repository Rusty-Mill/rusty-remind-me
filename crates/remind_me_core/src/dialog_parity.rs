//! Parity probe for the dialog store switch (#1655, D228). Read only.
//!
//! Before the host moves to `primary`, each query is run against dialogs on
//! both read paths: the `memories` keyword index (what `shadow` ranks) and
//! the dialog store's keyword index (what `primary` ranks, D81, D212). Both
//! sides see every dialog row whose text the store keeps
//! ([`crate::dialog::is_store_dialog`]), sensitive and quarantined ones
//! included, so the comparison is about the indexes, not about visibility.
//! The pass rule is the design's: the same dialog ids in each side's top
//! `limit`. A different order inside the top is reported, not a finding,
//! because the two indexes score over different corpora.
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

use crate::db::memories::{KeywordFilter, Memories};
use crate::db::sqlite::SqliteDialogIndex;
use crate::db::{Result, Store, StoreError};
use crate::models::{Memory, DIALOG_CATEGORY};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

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
    /// Dialog ids from the dialog store's index, best first.
    pub store: Vec<String>,
    /// Both sides hold the same ids.
    pub same_ids: bool,
    /// Both sides hold the same ids in the same order.
    pub same_order: bool,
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
    if crate::dialog_reconcile::store_file(store).is_none() {
        return Err(StoreError::Invalid(
            "the parity probe needs the dialog store beside the database, and there is none".into(),
        ));
    }
    // Read only: an absent or unbuilt index is an error, never created here.
    let index = crate::dialog_index::open_built(store)?;
    let mut report = Report {
        limit,
        ..Report::default()
    };
    for query in queries {
        let parity = compare(&index, store, query, limit)?;
        match (parity.same_ids, parity.same_order) {
            (false, _) => report.differing += 1,
            (true, false) => report.order_differs += 1,
            (true, true) => {}
        }
        if parity.memories.is_empty() && parity.store.is_empty() {
            report.empty += 1;
        }
        report.queries.push(parity);
    }
    Ok(report)
}

/// `query` on both paths.
fn compare(
    index: &SqliteDialogIndex,
    store: &Store<'_>,
    query: &str,
    limit: usize,
) -> Result<QueryParity> {
    let memories = from_memories(store, query, limit)?;
    let all = |_: &Memory| true;
    let store_ids: Vec<String> = crate::dialog_index::ranked_in(index, store, query, limit, &all)?
        .into_iter()
        .map(|(m, _)| m.id)
        .collect();
    let same_ids = memories.iter().collect::<BTreeSet<_>>() == store_ids.iter().collect();
    Ok(QueryParity {
        query: query.to_string(),
        same_order: memories == store_ids,
        same_ids,
        memories,
        store: store_ids,
    })
}

/// The best `limit` store-kept dialog ids for `query` from `memories`.
fn from_memories(store: &Store<'_>, query: &str, limit: usize) -> Result<Vec<String>> {
    let phrases = crate::fts::query_phrases(query);
    if phrases.is_empty() {
        return Ok(Vec::new());
    }
    let filter = KeywordFilter {
        category: Some(DIALOG_CATEGORY.to_string()),
        include_sensitive: true,
        ..KeywordFilter::default()
    };
    let skip = |m: &Memory| !crate::dialog::is_store_dialog(m);
    Ok(Memories::new(store)
        .keyword_hits_skipping(&phrases, &filter, limit, &skip)?
        .into_iter()
        .map(|(m, _)| m.id)
        .collect())
}
