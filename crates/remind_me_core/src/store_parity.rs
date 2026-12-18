//! `store parity`: does a copied store answer as its source does? (R4, card
//! #1756, phase D gate "zero findings".)
//!
//! Read only, over two stores opened without start-up reconciliation
//! ([`crate::db::Database::open_unreconciled`]). It compares
//! - per table and group: row counts and a hash of every row, so vectors
//!   match bit for bit;
//! - every memory's effective vitality, within [`VITALITY_TOLERANCE`];
//! - each entity's linked memories, and the decision and question log keys;
//! - the same keyword, semantic and hybrid queries on both sides, read from
//!   the source's own memories so each is known to hit (the semantic query
//!   is a stored vector, so no embedder is needed).
//!
//! Keyword and hybrid: a query whose top ids differ is a finding; the same
//! ids in another order is reported only, as the dialog probe does. The
//! semantic probe is tie-aware ([`semantic_kind`]): equal-score memories have
//! no defined order, so which of them fill the last ranks is not a property of
//! the store. It agrees when scores match rank by rank and ids match at every
//! rank scoring strictly above the cutoff (rank 10); ids tied at the cutoff
//! are reported ([`Kind::Tied`]), not a finding. Every semantic probe that
//! differs is explained ([`Difference`]): scores at ranks 10 and 11 and
//! whether an ANN index narrowed either side's scan. The report holds counts,
//! scores and table names, never ids or query text: it is safe to share.

use crate::db::entities::Entities;
use crate::db::memories::Memories;
use crate::db::transfer::Group;
use crate::db::vectors::Vectors;
use crate::db::{Result, Store};
use crate::embedder::{EmbedError, EmbedRole, Embedder, EmbeddingIdentity};
use crate::models::{Memory, MemorySearchInput};
use crate::store_copy::{group_hashes, same_stored, stored_hashes};
use crate::testing::{self, Table};
use serde::Serialize;
use std::collections::HashSet;

/// Two similarity scores within this are a tie at the cutoff.
pub const TIE: f32 = 1e-6;
/// How far two effective vitalities may differ (plan: 1e-9).
pub const VITALITY_TOLERANCE: f64 = 1e-9;
/// Memories each kind of query is drawn from, spread over the id order.
pub const QUERIES: usize = 20;
/// Ids compared per query.
pub const TOP: usize = 10;
/// Memories read per batch when comparing vitality.
const BATCH: usize = 500;
/// The log keys whose holders are compared (D208).
const LOG_KEYS: [&str; 2] = ["decision_ref", "question_ref"];

/// One table or group on both sides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TableParity {
    pub table: String,
    pub source: usize,
    pub target: usize,
    /// Every row matches (by hash; for memories, by every stored column).
    pub same: bool,
}

/// One kind of query across the sample.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct Tally {
    pub run: usize,
    /// Both sides found nothing: a query that shows no parity.
    pub empty: usize,
    /// Same ids, other order: reported only.
    pub order_differs: usize,
    /// Semantic only: ids differ solely among memories tied at the cutoff:
    /// reported only.
    pub tied: usize,
    /// Different ids: a finding.
    pub differing: usize,
    /// The semantic stage was skipped, failed or never ran on either side,
    /// so the query compared keyword results only: a finding, never a match.
    pub unexercised: usize,
}

/// How a probe's two answers differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Kind {
    /// Different ids or scores: a finding.
    Ids,
    /// The same ids in another order: reported only.
    Order,
    /// Ids differ only among memories tied at the cutoff: reported only.
    Tied,
}

/// One side of a differing semantic probe.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Side {
    /// Score of the [`TOP`]th and the next memory (the cutoff), if any.
    pub rank10: Option<f32>,
    pub rank11: Option<f32>,
    /// An ANN index narrowed the scan (approximate candidates, exact
    /// scores); `false` is an exact scan of every chunk.
    pub index_used: bool,
    /// The index left out a memory the exact scan ranks strictly better
    /// (beyond [`TIE`]) than its own cutoff, or that exact check could not be
    /// read: approximation or unverified, never an excused tie.
    pub index_missed_better: bool,
}

/// Why one semantic probe's answers differ, without ids or text.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Difference {
    pub kind: Kind,
    /// Ids only one side returned (zero for [`Kind::Order`]).
    pub only_source: usize,
    pub only_target: usize,
    pub source: Side,
    pub target: Side,
    /// [`Kind::Tied`]: the differing ids are equal-score memories at the
    /// cutoff, whose membership of the top is arbitrary.
    pub tied: bool,
}

/// Stored groups [`compare`] does not read, each a finding. Empty since
/// cluster d joined [`Group::ALL`]; a group added to the stores without a
/// transfer group goes here until it has one. The dialog and artifact files
/// are separate SQLite files beside the store, not part of it: `dialogs
/// check` and the dialog parity probe cover them.
pub const NOT_COMPARED: [&str; 0] = [];

/// What [`compare`] found.
#[derive(Debug, Default, Clone, PartialEq, Serialize)]
pub struct Report {
    pub tables: Vec<TableParity>,
    pub embedding_identity_same: bool,
    pub vitality_checked: usize,
    pub vitality_off: usize,
    pub entities_checked: usize,
    pub entities_differing: usize,
    pub log_keys_differing: usize,
    pub keyword: Tally,
    pub semantic: Tally,
    pub hybrid: Tally,
    /// The semantic probes whose answers differed, explained.
    pub semantic_differences: Vec<Difference>,
}

impl Report {
    fn tallies(&self) -> [&Tally; 3] {
        [&self.keyword, &self.semantic, &self.hybrid]
    }

    /// Lanes that never ran or only ever found nothing, when the source
    /// holds memories: a lane that was not exercised is not parity. An empty
    /// source has nothing to exercise.
    pub fn lanes_unexercised(&self) -> usize {
        let held = self.tables.first().is_some_and(|t| t.source > 0);
        self.tallies()
            .iter()
            .filter(|t| held && t.run == t.empty)
            .count()
    }

    /// Everything that is not parity: the phase gate wants zero.
    pub fn findings(&self) -> usize {
        let lanes = self.lanes_unexercised();
        let tables = self
            .tables
            .iter()
            .filter(|t| !t.same || t.source != t.target)
            .count();
        tables
            + NOT_COMPARED.len()
            + lanes
            + usize::from(!self.embedding_identity_same)
            + self.vitality_off
            + self.entities_differing
            + self.log_keys_differing
            + self
                .tallies()
                .iter()
                .map(|t| t.differing + t.unexercised)
                .sum::<usize>()
    }
}

/// Compare `source` and `target`.
///
/// # Errors
///
/// A port's error while reading either side.
pub fn compare(source: &Store<'_>, target: &Store<'_>) -> Result<Report> {
    let mut report = Report {
        tables: tables(source, target)?,
        embedding_identity_same: Vectors::new(source).meta()? == Vectors::new(target).meta()?,
        ..Report::default()
    };
    vitality(source, target, &mut report)?;
    entities(source, target, &mut report)?;
    for key in LOG_KEYS {
        let ids = |s| -> Result<Vec<String>> {
            Ok(Memories::new(s)
                .ever_holding(key)?
                .into_iter()
                .map(|m| m.id)
                .collect())
        };
        report.log_keys_differing += usize::from(ids(source)? != ids(target)?);
    }
    queries(source, target, &mut report)?;
    Ok(report)
}

fn tables(source: &Store<'_>, target: &Store<'_>) -> Result<Vec<TableParity>> {
    let ids = (testing::memory_ids(source)?, testing::memory_ids(target)?);
    let mut same = ids.0 == ids.1;
    for id in &ids.0 {
        same = same && same_stored(source, target, id)?;
    }
    let mut out = vec![TableParity {
        table: "Memories".into(),
        source: ids.0.len(),
        target: ids.1.len(),
        same,
    }];
    for table in [
        Table::Entities,
        Table::MemoryEntities,
        Table::EntityRelations,
        Table::VecChunks,
        Table::MemoryReferences,
    ] {
        out.push(pair(
            format!("{table:?}"),
            stored_hashes(source, table)?,
            stored_hashes(target, table)?,
        ));
    }
    for group in Group::ALL {
        out.push(pair(
            format!("{group:?}"),
            group_hashes(source, group)?,
            group_hashes(target, group)?,
        ));
    }
    Ok(out)
}

fn pair(table: String, source: Vec<String>, target: Vec<String>) -> TableParity {
    TableParity {
        table,
        source: source.len(),
        target: target.len(),
        same: source == target,
    }
}

/// Effective vitality of every memory, as of one instant.
fn vitality(source: &Store<'_>, target: &Store<'_>, report: &mut Report) -> Result<()> {
    let now = chrono::Utc::now();
    for batch in testing::memory_ids(source)?.chunks(BATCH) {
        let from = Memories::new(source).get_many(batch)?;
        let to = Memories::new(target).get_many(batch)?;
        for memory in &from {
            report.vitality_checked += 1;
            let v = |m: &Memory| crate::vitality::effective_vitality(m, now);
            let matched = to.iter().find(|m| m.id == memory.id);
            if !matched.is_some_and(|m| (v(m) - v(memory)).abs() <= VITALITY_TOLERANCE) {
                report.vitality_off += 1;
            }
        }
    }
    Ok(())
}

/// Each entity's linked memories.
fn entities(source: &Store<'_>, target: &Store<'_>, report: &mut Report) -> Result<()> {
    for entity in Entities::new(source).all()? {
        report.entities_checked += 1;
        let linked = |s| Memories::new(s).linked_ids(&entity.id);
        report.entities_differing += usize::from(linked(source)? != linked(target)?);
    }
    Ok(())
}

/// What a query asked and what it found, on one side.
type Top = Vec<String>;

fn queries(source: &Store<'_>, target: &Store<'_>, report: &mut Report) -> Result<()> {
    for memory in sample(source)? {
        if let Some(query) = keyword_of(&memory.content) {
            let both = |s: &Store<'_>| search(s, &query, None);
            tally(&mut report.keyword, both(source)?, both(target)?);
        }
        let chunks = Vectors::new(source).chunks_for(&memory.id)?;
        let Some(first) = chunks.first() else {
            continue;
        };
        let vector = crate::vectors::le_bytes_to_f32(&first.embedding);
        let (a, b) = (
            ranked(source, &vector, TOP, true)?,
            ranked(target, &vector, TOP, true)?,
        );
        report.semantic.run += 1;
        report.semantic.empty += usize::from(a.0.is_empty() && b.0.is_empty());
        if let Some(kind) = semantic_kind(&a.0, &b.0) {
            // Counted only after the exact-scan evidence has settled it.
            let d = explain(source, target, &vector, kind, a, b)?;
            count(&mut report.semantic, d.kind);
            report.semantic_differences.push(d);
        }
        let replay = Replay(vector);
        let query = keyword_of(&memory.content).unwrap_or_else(|| "memory".into());
        let both = |s: &Store<'_>| hybrid(s, &query, &replay);
        match (both(source)?, both(target)?) {
            (Some(a), Some(b)) => {
                tally(&mut report.hybrid, a, b);
            }
            _ => {
                report.hybrid.run += 1;
                report.hybrid.unexercised += 1;
            }
        }
    }
    Ok(())
}

/// Live, ordinary memories spread over the id order, at most [`QUERIES`].
/// Sensitive, held and tombstoned rows are never a query.
fn sample(source: &Store<'_>) -> Result<Vec<Memory>> {
    let mut live: Vec<Memory> = Memories::new(source)
        .all_live()?
        .into_iter()
        .filter(|m| !m.sensitive && !crate::quarantine::is_quarantined(&m.metadata))
        .collect();
    live.sort_by(|a, b| a.id.cmp(&b.id));
    let step = live.len().div_ceil(QUERIES).max(1);
    Ok(live.into_iter().step_by(step).collect())
}

/// The first three words of four letters or more.
fn keyword_of(content: &str) -> Option<String> {
    let words: Vec<String> = crate::fts::query_phrases(content)
        .into_iter()
        .filter(|w| w.chars().count() >= 4)
        .take(3)
        .collect();
    (!words.is_empty()).then(|| words.join(" "))
}

fn search(store: &Store<'_>, query: &str, embedder: Option<&dyn Embedder>) -> Result<Top> {
    let input = MemorySearchInput {
        query: query.into(),
        limit: TOP,
        ..MemorySearchInput::default()
    };
    Ok(
        crate::db::queries::search_memories_with_embedder(store, &input, embedder)?
            .into_iter()
            .map(|r| r.memory.id)
            .collect(),
    )
}

/// A hybrid search's top ids, or `None` when its semantic stage did not
/// really run: skipped or failed, or no result carries a semantic score. A
/// search that fell back to keyword results would otherwise match on both
/// sides and pass for hybrid parity. The deadline is explicitly unbounded:
/// this is an offline check, and a slow store must not skip the stage.
fn hybrid(store: &Store<'_>, query: &str, embedder: &dyn Embedder) -> Result<Option<Top>> {
    let input = MemorySearchInput {
        query: query.into(),
        limit: TOP,
        ..MemorySearchInput::default()
    };
    let outcome = crate::db::queries::search_memories_deadlined(
        store,
        &input,
        Some(embedder),
        crate::retrieval::Deadline::unbounded(),
    )?;
    let ran = !outcome.timing.degraded() && outcome.results.iter().any(|r| r.vec_score.is_some());
    Ok(ran.then(|| outcome.results.into_iter().map(|r| r.memory.id).collect()))
}

fn tally(into: &mut Tally, source: Top, target: Top) -> Option<Kind> {
    into.run += 1;
    into.empty += usize::from(source.is_empty() && target.is_empty());
    let set = |t: &Top| t.iter().cloned().collect::<HashSet<_>>();
    if set(&source) != set(&target) {
        into.differing += 1;
        Some(Kind::Ids)
    } else if source != target {
        into.order_differs += 1;
        Some(Kind::Order)
    } else {
        None
    }
}

/// A side's ranked answer, and whether the ANN index narrowed it.
type Ranked = (Vec<(String, f32)>, bool);

fn ids(ranked: &[(String, f32)]) -> Top {
    ranked.iter().map(|(id, _)| id.clone()).collect()
}

fn ranked(store: &Store<'_>, vector: &[f32], limit: usize, index: bool) -> Result<Ranked> {
    let (found, used) =
        crate::vectors::nearest_traced(store, vector, limit, None, &|_| true, index)?;
    Ok((found.into_iter().map(|(m, s)| (m.id, s)).collect(), used))
}

/// Explain a differing semantic probe from what both sides returned.
fn explain(
    source: &Store<'_>,
    target: &Store<'_>,
    vector: &[f32],
    kind: Kind,
    a: Ranked,
    b: Ranked,
) -> Result<Difference> {
    let side = |store: &Store<'_>, answer: &Ranked| -> Result<Side> {
        let deep = ranked(store, vector, TOP + 1, true)?.0;
        let cutoff = answer.0.last().map(|(_, s)| *s);
        let top = ids(&answer.0);
        let missed = answer.1
            && cutoff.is_some_and(|c| {
                ranked(store, vector, TOP, false)
                    .map(|(exact, _)| {
                        exact
                            .iter()
                            .any(|(id, s)| !top.contains(id) && *s > c + TIE)
                    })
                    .unwrap_or(true)
            });
        Ok(Side {
            rank10: deep.get(TOP - 1).map(|d| d.1),
            rank11: deep.get(TOP).map(|d| d.1),
            index_used: answer.1,
            index_missed_better: missed,
        })
    };
    let only = |x: &Ranked, y: &Ranked| {
        x.0.iter()
            .filter(|(id, _)| !y.0.iter().any(|(o, _)| o == id))
            .count()
    };
    let (from, to) = (side(source, &a)?, side(target, &b)?);
    let kind = settle(kind, &from, &to);
    Ok(Difference {
        kind,
        only_source: only(&a, &b),
        only_target: only(&b, &a),
        source: from,
        target: to,
        tied: kind == Kind::Tied,
    })
}

/// A tie is excused only when the exact-scan evidence backs it: if either
/// side's index left out a strictly better match, or that evidence could not
/// be read, it stays a blocking mismatch, not a tie.
fn settle(kind: Kind, source: &Side, target: &Side) -> Kind {
    match kind {
        Kind::Tied if source.index_missed_better || target.index_missed_better => Kind::Ids,
        other => other,
    }
}

fn count(into: &mut Tally, kind: Kind) {
    match kind {
        Kind::Ids => into.differing += 1,
        Kind::Order => into.order_differs += 1,
        Kind::Tied => into.tied += 1,
    }
}

/// How two semantic answers differ, if they do; [`Kind::Tied`] is not a
/// finding. Agreement needs the same number of results, finite scores equal
/// rank by rank within [`TIE`], and the same ids at every rank scoring
/// strictly above the cutoff (the last score): equal-score memories have no
/// defined order. Ties are forgiven only in a full [`TOP`] list; a shorter
/// one must match in membership.
pub fn semantic_kind(a: &[(String, f32)], b: &[(String, f32)]) -> Option<Kind> {
    let ids = |x: &[(String, f32)]| x.iter().map(|(id, _)| id.clone()).collect::<HashSet<_>>();
    // A non-finite score is no evidence of a tie (NaN compares as "not far").
    let finite = |x: &[(String, f32)]| x.iter().all(|(_, s)| s.is_finite());
    let near = |x: f32, y: f32| (x - y).abs() <= TIE;
    if a.len() != b.len()
        || !finite(a)
        || !finite(b)
        || !a.iter().zip(b).all(|(x, y)| near(x.1, y.1))
    {
        return Some(Kind::Ids);
    }
    // Only a full top-[`TOP`] list has a cutoff that can hide members; a
    // short list holds every hit, so its membership must match exactly.
    if a.len() < TOP && ids(a) != ids(b) {
        return Some(Kind::Ids);
    }
    let above = |x: &[(String, f32)]| {
        let cutoff = x.last().map_or(0.0, |c| c.1);
        x.iter()
            .filter(|(_, s)| *s > cutoff + TIE)
            .map(|(id, _)| id.clone())
            .collect::<HashSet<_>>()
    };
    // Above the cutoff each id must also score the same on both sides.
    let moved = a.iter().any(|(id, s)| {
        let cutoff = a.last().map_or(0.0, |c| c.1);
        *s > cutoff + TIE
            && b.iter()
                .find(|(o, _)| o == id)
                .is_none_or(|(_, t)| (s - t).abs() > TIE)
    });
    if above(a) != above(b) || moved {
        return Some(Kind::Ids);
    }
    if ids(a) != ids(b) {
        return Some(Kind::Tied);
    }
    (a != b).then_some(Kind::Order)
}

/// An embedder that answers every text with one stored vector, so a hybrid
/// query runs the same on both sides with no model.
struct Replay(Vec<f32>);

impl Embedder for Replay {
    fn embed(
        &self,
        texts: &[String],
        _role: EmbedRole,
    ) -> std::result::Result<Vec<Vec<f32>>, EmbedError> {
        Ok(texts.iter().map(|_| self.0.clone()).collect())
    }

    fn dim(&self) -> usize {
        self.0.len()
    }

    fn identity(&self) -> EmbeddingIdentity {
        EmbeddingIdentity {
            backend: "replay".into(),
            model: "stored-vector".into(),
            dim: self.0.len(),
        }
    }
}

#[cfg(all(test, feature = "engine"))]
mod tests {
    use super::*;
    use crate::db::engine::EngineTables;
    use crate::db::sqlite::SqliteTables;
    use crate::db::transfer::Transfer;
    use crate::db::{queries, Database};
    use crate::models::MemoryAddInput;
    use crate::store_copy;

    fn engine() -> Database {
        Database::open_backend(Box::new(EngineTables::open_temporary().unwrap()), None).unwrap()
    }

    fn sqlite() -> Database {
        Database::open_backend(Box::new(SqliteTables::open_in_memory().unwrap()), None).unwrap()
    }

    fn vector(seed: f32) -> Vec<u8> {
        let v = [seed, 1.0 - seed, 0.5, 0.25];
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.iter().flat_map(|x| (x / norm).to_le_bytes()).collect()
    }

    /// Memories that share words, each with a chunk vector.
    fn seeded(db: &Database) -> Vec<String> {
        let store = db.store();
        let texts = [
            "rusty mill decision about storage engines",
            "storage engines compared by recall and latency",
            "latency budget for the memory server",
            "memory server deployment on the homelab host",
        ];
        let mut ids = Vec::new();
        for (i, text) in texts.iter().enumerate() {
            let input = MemoryAddInput {
                content: (*text).into(),
                ..Default::default()
            };
            let id = queries::add_memory(&store, input).unwrap().id;
            Vectors::new(&store)
                .put(&id, 0, &vector(i as f32 / 5.0))
                .unwrap();
            ids.push(id);
        }
        for group in Group::ALL {
            for row in crate::db::transfer::conformance::rows(group) {
                Transfer::new(&store).import_row(group, &row).unwrap();
            }
        }
        ids
    }

    fn copied() -> (Database, Database, Vec<String>) {
        let (source, target) = (engine(), sqlite());
        let ids = seeded(&source);
        store_copy::copy(&source.store(), &target.store()).unwrap();
        (source, target, ids)
    }

    #[test]
    fn a_faithful_copy_has_zero_findings_and_real_queries() {
        let (source, target, ids) = copied();
        let report = compare(&source.store(), &target.store()).unwrap();
        assert_eq!(report.findings(), NOT_COMPARED.len(), "{report:#?}");
        assert_eq!(report.tables[0].source, ids.len());
        assert_eq!(report.vitality_checked, ids.len());
        for tally in report.tallies() {
            assert_eq!(tally.run, ids.len());
            assert_eq!(tally.empty, 0, "every query hits its own memory");
        }
    }

    #[test]
    fn every_transfer_group_is_compared_and_a_change_in_one_is_a_finding() {
        let (source, target, _) = copied();
        let report = compare(&source.store(), &target.store()).unwrap();
        for group in Group::ALL {
            let name = format!("{group:?}");
            let row = report.tables.iter().find(|t| t.table == name).unwrap();
            assert!(row.source > 0, "{name} is seeded, so it is really compared");
        }
        let sync = crate::db::transfer::conformance::rows(Group::SyncFlags);
        let mut extra = sync[0].clone();
        extra.insert("key".into(), "stray".into());
        Transfer::new(&target.store())
            .import_row(Group::SyncFlags, &extra)
            .unwrap();
        let report = compare(&source.store(), &target.store()).unwrap();
        let row = report
            .tables
            .iter()
            .find(|t| t.table == "SyncFlags")
            .unwrap();
        assert!(!row.same && report.findings() >= 1);
    }

    /// An embedder that always fails, so the semantic stage fails and the
    /// search falls back to the same keyword results on both sides.
    struct Failing;

    impl Embedder for Failing {
        fn embed(
            &self,
            _: &[String],
            _: EmbedRole,
        ) -> std::result::Result<Vec<Vec<f32>>, EmbedError> {
            Err(EmbedError("down".into()))
        }
        fn dim(&self) -> usize {
            4
        }
        fn identity(&self) -> EmbeddingIdentity {
            Replay(vec![0.0; 4]).identity()
        }
    }

    #[test]
    fn a_hybrid_that_fell_back_to_equal_keyword_results_is_unexercised_not_a_match() {
        let (source, target, _) = copied();
        let query = "storage engines";
        // Keyword results are nonempty and equal on both sides...
        let keyword = |s: &Store<'_>| search(s, query, None).unwrap();
        assert!(!keyword(&source.store()).is_empty());
        assert_eq!(keyword(&source.store()), keyword(&target.store()));
        // ...but a failed semantic stage is not hybrid retrieval.
        assert_eq!(hybrid(&source.store(), query, &Failing).unwrap(), None);
        assert_eq!(hybrid(&target.store(), query, &Failing).unwrap(), None);
        // With a working embedder the same query is exercised on both sides.
        let ok = Replay(crate::vectors::le_bytes_to_f32(&vector(0.0)));
        assert!(hybrid(&source.store(), query, &ok).unwrap().is_some());
        assert!(hybrid(&target.store(), query, &ok).unwrap().is_some());
    }

    #[test]
    fn an_unexercised_hybrid_query_is_a_finding() {
        let report = Report {
            embedding_identity_same: true,
            hybrid: Tally {
                run: 1,
                unexercised: 1,
                ..Tally::default()
            },
            ..Report::default()
        };
        assert_eq!(report.findings(), 1);
    }

    #[test]
    fn it_works_in_both_directions() {
        let (source, target, _) = copied();
        let report = compare(&target.store(), &source.store()).unwrap();
        assert_eq!(report.findings(), NOT_COMPARED.len(), "{report:#?}");
    }

    #[test]
    fn a_changed_vector_row_or_vitality_is_a_finding() {
        let (source, target, ids) = copied();
        Vectors::new(&target.store())
            .put(&ids[0], 0, &vector(0.9))
            .unwrap();
        testing::set_memory_column(&target.store(), &ids[1], "base_weight", 99.0).unwrap();
        let report = compare(&source.store(), &target.store()).unwrap();
        let named = |t: &str| report.tables.iter().find(|x| x.table == t).unwrap();
        assert!(!named("VecChunks").same);
        assert!(!named("Memories").same);
        assert!(report.vitality_off >= 1, "{report:#?}");
        assert!(report.findings() >= 3);
    }

    #[test]
    fn a_missing_memory_and_a_changed_identity_are_findings() {
        let (source, target, ids) = copied();
        Memories::new(&target.store())
            .delete_live(&ids[2], None)
            .unwrap();
        Vectors::new(&target.store())
            .set_meta("model", "other", "2026-12-09T00:00:00+00:00")
            .unwrap();
        let report = compare(&source.store(), &target.store()).unwrap();
        assert!(report.tables[0].source != report.tables[0].target);
        assert!(!report.embedding_identity_same);
        assert!(report.findings() >= 2);
    }

    #[test]
    fn an_empty_pair_has_nothing_to_find_but_an_unexercised_lane_is_a_finding() {
        let (a, b) = (engine(), sqlite());
        assert_eq!(
            compare(&a.store(), &b.store()).unwrap().findings(),
            NOT_COMPARED.len()
        );

        // A store with memories whose lanes never ran: one finding per lane.
        let table = |n| TableParity {
            table: "Memories".into(),
            source: n,
            target: n,
            same: true,
        };
        let mut blind = Report {
            tables: vec![table(1)],
            embedding_identity_same: true,
            ..Report::default()
        };
        assert_eq!(blind.lanes_unexercised(), 3);
        blind.keyword.run = 2;
        blind.keyword.empty = 2;
        assert_eq!(
            blind.lanes_unexercised(),
            3,
            "all-empty is as blind as none"
        );
        blind.tables = vec![table(0)];
        assert_eq!(
            blind.lanes_unexercised(),
            0,
            "an empty source has nothing to run"
        );
    }

    fn r(ids: &[(&str, f32)]) -> Vec<(String, f32)> {
        ids.iter().map(|(i, s)| ((*i).into(), *s)).collect()
    }

    /// `n` memories whose vectors are `vector(seed(i))`.
    fn crowd(db: &Database, n: usize, seed: impl Fn(usize) -> f32) {
        let store = db.store();
        for i in 0..n {
            let input = MemoryAddInput {
                content: format!("crowd member {i}"),
                ..Default::default()
            };
            let id = queries::add_memory(&store, input).unwrap().id;
            Vectors::new(&store).put(&id, 0, &vector(seed(i))).unwrap();
        }
    }

    fn query() -> Vec<f32> {
        crate::vectors::le_bytes_to_f32(&vector(0.0))
    }

    #[test]
    fn duplicates_tying_at_the_cutoff_explain_a_differing_answer() {
        let db = engine();
        crowd(&db, TOP + 2, |_| 0.3);
        let store = db.store();
        let deep = ranked(&store, &query(), TOP + 2, true).unwrap();
        // The two sides cut a run of equal scores at different members.
        let (a, b) = (
            (deep.0[..TOP].to_vec(), false),
            (deep.0[2..].to_vec(), false),
        );
        assert_eq!(semantic_kind(&a.0, &b.0), Some(Kind::Tied));
        let d = explain(&store, &store, &query(), Kind::Tied, a, b).unwrap();
        assert_eq!((d.only_source, d.only_target), (2, 2));
        assert!(d.tied);
        assert_eq!(d.source.rank10, d.source.rank11);
        assert!(d.source.rank11.is_some());
        assert!(!d.source.index_used && !d.source.index_missed_better);
    }

    #[test]
    fn distinct_scores_are_not_a_tie() {
        let db = engine();
        crowd(&db, TOP + 2, |i| i as f32 / 20.0);
        let store = db.store();
        let deep = ranked(&store, &query(), TOP + 2, true).unwrap();
        let (a, b) = (
            (deep.0[..TOP].to_vec(), false),
            (deep.0[2..].to_vec(), false),
        );
        assert_eq!(semantic_kind(&a.0, &b.0), Some(Kind::Ids));
        let d = explain(&store, &store, &query(), Kind::Ids, a, b).unwrap();
        assert!(!d.tied, "{d:?}");
        assert!(d.source.rank10 > d.source.rank11);
    }

    #[test]
    fn a_short_answer_has_no_rank_10_or_11_score() {
        let db = engine();
        crowd(&db, 3, |_| 0.3);
        let store = db.store();
        let deep = ranked(&store, &query(), TOP + 1, true).unwrap();
        let d = explain(
            &store,
            &store,
            &query(),
            Kind::Tied,
            (deep.0[..2].to_vec(), false),
            (deep.0[1..].to_vec(), false),
        )
        .unwrap();
        assert_eq!((d.source.rank10, d.source.rank11), (None, None));
    }

    /// A full top-[`TOP`] answer: `head`, filler ids scoring 0.6 (the same
    /// on both sides), then `tail` as the cutoff.
    fn top(head: &[(&str, f32)], tail: (&str, f32)) -> Vec<(String, f32)> {
        let mut v = r(head);
        v.extend((0..TOP - 1 - head.len()).map(|i| (format!("f{i}"), 0.6)));
        v.push((tail.0.into(), tail.1));
        v
    }

    #[test]
    fn semantic_kind_forgives_only_ids_tied_at_the_cutoff() {
        let a = top(&[("p", 0.9), ("q", 0.8)], ("x", 0.5));
        // Same scores, a different id at the cutoff: a tie, not a finding.
        let tied = top(&[("p", 0.9), ("q", 0.8)], ("y", 0.5));
        assert_eq!(semantic_kind(&a, &tied), Some(Kind::Tied));
        // ...within TIE of the cutoff too.
        let near = top(&[("p", 0.9), ("q", 0.8)], ("y", 0.5 + TIE / 2.0));
        assert_eq!(semantic_kind(&a, &near), Some(Kind::Tied));
        // A different id strictly above the cutoff is real.
        let above = top(&[("p", 0.9), ("y", 0.8)], ("x", 0.5));
        assert_eq!(semantic_kind(&a, &above), Some(Kind::Ids));
        // A score that differs at any rank is real, even with equal ids.
        let score = top(&[("p", 0.9), ("q", 0.7)], ("x", 0.5));
        assert_eq!(semantic_kind(&a, &score), Some(Kind::Ids));
        let cut = top(&[("p", 0.9), ("q", 0.8)], ("y", 0.4));
        assert_eq!(semantic_kind(&a, &cut), Some(Kind::Ids));
        // A shorter answer is real.
        assert_eq!(semantic_kind(&a, &a[..TOP - 1]), Some(Kind::Ids));
        // An id scoring differently on the two sides is real.
        let swapped = top(&[("q", 0.9), ("p", 0.8)], ("x", 0.5));
        assert_eq!(semantic_kind(&a, &swapped), Some(Kind::Ids));
        // Equal-score ids in another order are reported only.
        let one = top(&[("p", 0.7), ("q", 0.7)], ("x", 0.1));
        let two = top(&[("q", 0.7), ("p", 0.7)], ("x", 0.1));
        assert_eq!(semantic_kind(&one, &two), Some(Kind::Order));
        assert_eq!(semantic_kind(&a, &a), None);
    }

    #[test]
    fn a_short_list_has_no_cutoff_so_equal_scores_do_not_excuse_other_members() {
        // Fewer than TOP hits hold every match: different members are real
        // even when the scores are equal.
        let one = r(&[("x", 0.5)]);
        let other = r(&[("y", 0.5)]);
        assert_eq!(semantic_kind(&one, &other), Some(Kind::Ids));
        let a = r(&[("p", 0.9), ("x", 0.5)]);
        assert_eq!(
            semantic_kind(&a, &r(&[("p", 0.9), ("y", 0.5)])),
            Some(Kind::Ids)
        );
        assert_eq!(semantic_kind(&a, &a), None);
        assert_eq!(semantic_kind(&[], &[]), None);
    }

    #[test]
    fn a_non_finite_score_is_never_a_tie() {
        let a = top(&[("p", 0.9)], ("x", 0.5));
        for bad in [f32::NAN, f32::INFINITY] {
            let b = top(&[("p", 0.9)], ("y", bad));
            assert_eq!(semantic_kind(&a, &b), Some(Kind::Ids));
            assert_eq!(semantic_kind(&b, &b), Some(Kind::Ids));
        }
    }

    fn side(index_used: bool, missed: bool) -> Side {
        Side {
            rank10: Some(0.5),
            rank11: Some(0.5),
            index_used,
            index_missed_better: missed,
        }
    }

    /// A probe as `queries` records it: classify, settle on the evidence,
    /// then count.
    fn recorded(a: &[(String, f32)], b: &[(String, f32)], s: &Side, t: &Side) -> Report {
        let mut semantic = Tally {
            run: 1,
            ..Tally::default()
        };
        if let Some(kind) = semantic_kind(a, b) {
            count(&mut semantic, settle(kind, s, t));
        }
        Report {
            embedding_identity_same: true,
            semantic,
            ..Report::default()
        }
    }

    #[test]
    fn a_tie_is_not_a_finding_but_a_real_mismatch_is() {
        let a = top(&[("p", 0.9)], ("x", 0.5));
        let tied = top(&[("p", 0.9)], ("y", 0.5));
        let ok = side(false, false);
        let report = recorded(&a, &tied, &ok, &ok);
        assert_eq!((report.semantic.tied, report.semantic.differing), (1, 0));
        assert_eq!(report.findings(), 0);
        let real = top(&[("y", 0.9)], ("x", 0.5));
        assert_eq!(recorded(&a, &real, &ok, &ok).findings(), 1);
        let (one, other) = (r(&[("x", 0.5)]), r(&[("y", 0.5)]));
        assert_eq!(recorded(&one, &other, &ok, &ok).findings(), 1);
    }

    #[test]
    fn a_tie_the_exact_scan_does_not_back_stays_blocking() {
        // ANN left out a strictly better match, or the exact check could not
        // be read (both set `index_missed_better`): never an excused tie.
        let a = top(&[("p", 0.9)], ("x", 0.5));
        let tied = top(&[("p", 0.9)], ("y", 0.5));
        for (s, t) in [
            (side(true, true), side(false, false)),
            (side(false, false), side(true, true)),
        ] {
            let report = recorded(&a, &tied, &s, &t);
            assert_eq!((report.semantic.tied, report.semantic.differing), (0, 1));
            assert_eq!(report.findings(), 1);
        }
        // An index that missed nothing leaves the tie excused.
        let report = recorded(&a, &tied, &side(true, false), &side(false, false));
        assert_eq!(report.findings(), 0);
        // The same evidence settles `explain` itself.
        let db = engine();
        crowd(&db, TOP + 2, |_| 0.3);
        let store = db.store();
        let deep = ranked(&store, &query(), TOP + 2, true).unwrap();
        let (x, y) = (
            (deep.0[..TOP].to_vec(), false),
            (deep.0[2..].to_vec(), false),
        );
        let d = explain(&store, &store, &query(), Kind::Tied, x, y).unwrap();
        assert_eq!(d.kind, Kind::Tied);
    }

    #[test]
    fn duplicate_vectors_rank_the_same_on_both_stores() {
        // More duplicates than TOP: only the (score, id) order picks the
        // members of the top, so two stores holding them agree.
        let (source, target) = (engine(), sqlite());
        crowd(&source, TOP + 5, |_| 0.3);
        store_copy::copy(&source.store(), &target.store()).unwrap();
        let top = |db: &Database| ids(&ranked(&db.store(), &query(), TOP, true).unwrap().0);
        assert_eq!(top(&source), top(&target));
        let sorted = {
            let mut t = top(&source);
            t.sort();
            t
        };
        assert_eq!(top(&source), sorted, "equal scores order by id");
    }

    #[test]
    fn an_explained_difference_is_still_a_finding() {
        let report = Report {
            embedding_identity_same: true,
            semantic: Tally {
                run: 1,
                differing: 1,
                ..Tally::default()
            },
            ..Report::default()
        };
        assert_eq!(report.findings(), 1);
    }

    #[test]
    fn a_faithful_copy_explains_nothing_and_names_no_id() {
        let (source, target, ids) = copied();
        let report = compare(&source.store(), &target.store()).unwrap();
        assert!(report.semantic_differences.is_empty());
        let d = explain(
            &source.store(),
            &target.store(),
            &query(),
            Kind::Order,
            (vec![], false),
            (vec![], false),
        )
        .unwrap();
        let json = serde_json::to_string(&d).unwrap();
        assert!(ids.iter().all(|id| !json.contains(id.as_str())));
    }

    #[test]
    fn the_report_names_no_id_or_text() {
        let (source, target, ids) = copied();
        let json =
            serde_json::to_string(&compare(&source.store(), &target.store()).unwrap()).unwrap();
        assert!(ids.iter().all(|id| !json.contains(id.as_str())));
        assert!(!json.contains("storage"));
    }

    #[test]
    fn a_sensitive_memory_is_never_a_query() {
        let source = engine();
        let ids = seeded(&source);
        testing::set_memory_column(&source.store(), &ids[0], "sensitive", 1).unwrap();
        let sampled = sample(&source.store()).unwrap();
        assert_eq!(sampled.len(), ids.len() - 1);
        assert!(sampled.iter().all(|m| m.id != ids[0]));
    }

    #[test]
    fn keywords_need_words_of_four_letters() {
        assert_eq!(keyword_of("a to of it"), None);
        assert_eq!(
            keyword_of("the quick brown fox jumps").as_deref(),
            Some("quick brown jumps")
        );
    }
}
