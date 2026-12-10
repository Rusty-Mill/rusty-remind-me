//! Approximate nearest-neighbour index over the stored chunk embeddings.
//!
//! # This is a scale improvement, never a source of truth
//!
//! Brute-force search already works and already returns exact answers. The
//! index exists only to stop vector recall being a full scan of every chunk.
//! So every failure mode here — no index, a stale one, an unreadable one, a
//! dimension that no longer matches — resolves to **fall back to brute force**
//! rather than to an error or a wrong answer. A search must never fail because
//! an optimisation was unavailable.
//!
//! # The index narrows candidates; it does not score them
//!
//! ANN returns approximate neighbours. Rather than trusting its distances,
//! this over-fetches candidates and hands the caller their memory ids, and the
//! caller then computes the **exact** dot product over that much smaller set.
//! Two things fall out, both wanted:
//!
//! - scores are identical to the brute-force ones, so nothing downstream
//!   (RRF fusion in particular) has to know whether the index was used;
//! - a category filter can be applied during exact scoring, which the index
//!   itself cannot express.
//!
//! Over-fetching is what makes the filter safe: after filtering, if fewer than
//! `limit` candidates survive, the caller falls back rather than returning a
//! short list. An ANN path that silently returns fewer results than brute
//! force would be a retrieval regression nobody would notice.
//!
//! # Staleness is detected, not assumed away
//!
//! The index records how many vectors it was built from. If the live count
//! differs, the index is stale and is ignored. A stale index quietly returning
//! deleted memories is the specific failure this guards against — it is worse
//! than no index at all, because the results look plausible.
//!
//! Building is always explicit. A search must not silently pay for an index
//! build; that would turn one slow query into a pathologically slow one at
//! exactly the moment someone is waiting.

use crate::db::Result as SqlResult;
use crate::db::Store;

/// How many extra candidates to pull before filtering and exact scoring.
///
/// Enough that a category filter removing most hits still leaves a full page,
/// small enough that exact scoring stays cheap.
pub const OVERFETCH: usize = 8;

/// The first word of the manifest beside a built index. It names the key
/// format: `v2` keys each vector by memory id. The rowid-keyed manifests
/// written before schema v30 had no such word, so they read as unusable.
#[cfg_attr(not(feature = "ann"), allow(dead_code))]
const MANIFEST_FORMAT: &str = "v2";

/// Whether this build has an index at all.
pub fn available() -> bool {
    cfg!(feature = "ann")
}

/// Where the index for a given database lives.
pub fn index_path(store: &Store<'_>) -> Option<std::path::PathBuf> {
    // In-memory: nowhere to persist, so no index.
    let db = store.path()?;
    Some(std::path::PathBuf::from(format!("{}.ann", db.display())))
}

/// How many embeddings the store currently holds, and at what dimension.
///
/// The pair is the staleness key: either changing means an index built from
/// the old state cannot be trusted.
pub fn live_signature(store: &Store<'_>) -> SqlResult<(usize, usize)> {
    let vectors = crate::db::vectors::Vectors::new(store);
    let count = vectors.count()?;
    let dimension = vectors
        .any_embedding()?
        .map(|bytes| crate::vectors::dimension_of(&bytes))
        .unwrap_or(0);
    Ok((count, dimension))
}

#[cfg(feature = "ann")]
mod backend {
    use super::*;
    use usearch::ffi::{IndexOptions, MetricKind, ScalarKind};

    fn options(dimensions: usize) -> IndexOptions {
        IndexOptions {
            dimensions,
            // Cosine, matching what the brute-force path's dot product means
            // for the normalised vectors this store writes. A different metric
            // here would make the candidate set disagree with the scoring.
            metric: MetricKind::Cos,
            quantization: ScalarKind::F32,
            ..Default::default()
        }
    }

    /// Build the index from every stored embedding and persist it.
    ///
    /// Explicit: nothing calls this from a search path.
    pub fn build(store: &Store<'_>) -> Result<usize, String> {
        if store.is_read_only() {
            return Err(crate::db::node_mode::refusal().to_string());
        }
        let Some(path) = index_path(store) else {
            return Err(
                "this database is in-memory, so there is nowhere to persist an index".into(),
            );
        };
        let (count, dimension) = live_signature(store).map_err(|e| e.to_string())?;
        if count == 0 || dimension == 0 {
            return Err("no embeddings to index yet — run a reindex first".into());
        }

        let index = usearch::new_index(&options(dimension)).map_err(|e| e.to_string())?;
        index.reserve(count).map_err(|e| e.to_string())?;

        let chunks = crate::db::vectors::Vectors::new(store)
            .all()
            .map_err(|e| e.to_string())?;

        let mut added = 0usize;
        // Persisted alongside the index, not held in memory. An in-process map
        // would make the index work only in the process that built it and fall
        // back silently everywhere else — a feature that looks enabled and
        // never actually runs.
        let mut keys: Vec<String> = Vec::with_capacity(count);
        for (position, chunk) in chunks.into_iter().enumerate() {
            let vector = crate::vectors::le_bytes_to_f32(&chunk.embedding);
            if vector.len() != dimension {
                // A stale vector from a dimension this store no longer embeds
                // at. Skipped rather than allowed to poison the index.
                continue;
            }
            // Keyed by position, not by memory id: several chunks share one
            // memory, and a keyed-by-memory index would silently keep only the
            // last chunk of each.
            index
                .add(position as u64, &vector)
                .map_err(|e| e.to_string())?;
            keys.push(chunk.memory_id);
            added += 1;
        }

        index
            .save(&path.to_string_lossy())
            .map_err(|e| e.to_string())?;
        let manifest = std::iter::once(format!("{MANIFEST_FORMAT} {count} {dimension}"))
            .chain(keys.iter().cloned())
            .collect::<Vec<_>>()
            .join("\n");
        std::fs::write(sidecar(&path), manifest).map_err(|e| e.to_string())?;
        Ok(added)
    }

    fn sidecar(path: &std::path::Path) -> std::path::PathBuf {
        path.with_extension("ann.meta")
    }

    /// Candidate memory ids for a query, or `None` to fall back. With
    /// `allow_stale`, an index built before the latest vectors still answers.
    pub fn candidates(
        store: &Store<'_>,
        query: &[f32],
        want: usize,
        allow_stale: bool,
    ) -> Option<Vec<String>> {
        let path = index_path(store)?;
        if !path.exists() {
            return None;
        }

        let (live_count, live_dimension) = live_signature(store).ok()?;
        let recorded = std::fs::read_to_string(sidecar(&path)).ok()?;
        let mut lines = recorded.lines();
        let mut header = lines.next()?.split_whitespace();
        // A manifest from before chunks were keyed by memory id holds rowids.
        // It reads as unusable, so search falls back until a rebuild.
        if header.next()? != MANIFEST_FORMAT {
            return None;
        }
        let built_count: usize = header.next()?.parse().ok()?;
        let built_dimension: usize = header.next()?.parse().ok()?;
        // Position → memory id, in the order they were added.
        let keys: Vec<&str> = lines.map(str::trim).collect();

        // Stale, or built at a dimension this query is not in. Either way the
        // answers would be wrong in a way that still looks plausible.
        if (!allow_stale && built_count != live_count) || built_dimension != live_dimension {
            return None;
        }
        if query.len() != live_dimension {
            return None;
        }

        let index = usearch::new_index(&options(built_dimension)).ok()?;
        index.load(&path.to_string_lossy()).ok()?;

        let matches = index
            .search(query, want.saturating_mul(OVERFETCH).max(want))
            .ok()?;
        let mut ids: Vec<String> = Vec::with_capacity(matches.keys.len());
        for key in matches.keys {
            // Several chunks map to one memory, so the same id can come back
            // more than once — deduplicated here rather than left for the SQL
            // `IN` list to absorb.
            if let Some(id) = keys.get(key as usize) {
                if !ids.iter().any(|seen| seen == id) {
                    ids.push((*id).to_string());
                }
            }
        }
        // An empty candidate set is indistinguishable from "the index is not
        // usable", and falling back costs one scan rather than silently
        // returning nothing.
        if ids.is_empty() {
            return None;
        }
        Some(ids)
    }
}

#[cfg(not(feature = "ann"))]
mod backend {
    use super::*;

    pub fn build(_conn: &Store<'_>) -> Result<usize, String> {
        Err(
            "ANN indexing is not available in this build: rebuild with the \
             `ann` feature (cargo build --features ann)."
                .into(),
        )
    }

    pub fn candidates(
        _conn: &Store<'_>,
        _query: &[f32],
        _want: usize,
        _allow_stale: bool,
    ) -> Option<Vec<String>> {
        None
    }
}

/// Build and persist the index. Explicit; never called from a search.
pub fn build(store: &Store<'_>) -> Result<usize, String> {
    backend::build(store)
}

/// Candidate memory ids to score exactly, or `None` when the caller should
/// fall back to a full scan.
pub fn candidates(store: &Store<'_>, query: &[f32], want: usize) -> Option<Vec<String>> {
    backend::candidates(store, query, want, false)
}

/// [`candidates`] from the last built index even when vectors were added
/// since, so memories embedded after the build are never proposed. For a
/// best-effort check that scores the proposals exactly against live chunks
/// (deleted memories drop out there), never for a search: a write makes the
/// index stale at once, and a check on that write must still stay bounded.
pub fn stale_candidates(store: &Store<'_>, query: &[f32], want: usize) -> Option<Vec<String>> {
    backend::candidates(store, query, want, true)
}
