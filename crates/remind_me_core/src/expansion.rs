//! Search expansions: three ways to surface memories adjacent to a result set.
//!
//! | flag | source | what it finds |
//! |---|---|---|
//! | `expand_entities` | `memory_entities` | other memories mentioning the same entities |
//! | `include_neighbors` | `doc_id` / `chunk_index` | sibling chunks of the same document |
//! | `expand_co_retrieval` | `memory_associations` | memories retrieved alongside these before |
//!
//! # These sit outside the ranking
//!
//! Every expansion is returned in its own section, capped at
//! [`EXPANSION_CAP`] items with [`SNIPPET_CHARS`]-character snippets, and is
//! **never merged into the ranked results**. So they do not compete with
//! `limit`, and the caps plus the snippet length are what bound their cost —
//! they sit outside the token-budget envelope.
//!
//! For co-retrieval the one-way flow is the entire point: search results →
//! recorded associations → surfaced as *suggestions*, never as a ranking
//! input. Letting a recorded weight reach the ranking would build a feedback
//! loop where whatever was returned together once is returned together
//! forever. Keeping it out means no decay maths is needed to counteract one.
//!
//! Expanded hits are also deliberately **not** access-recorded: they are a
//! discovery aid surfaced by adjacency, not direct matches for the query, and
//! recording them would inflate the vitality of every neighbour on every
//! expanded search.

use crate::db::related::{CoRetrieved, EntityRelative, Related, Relative};
use crate::db::Result;
use crate::db::Store;
use crate::models::MemorySearchResult;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Maximum items any one expansion returns.
pub const EXPANSION_CAP: usize = 5;
/// Characters of content carried by an expansion item.
pub const SNIPPET_CHARS: usize = 300;
/// Chunk positions either side of a seed that count as neighbours.
pub const NEIGHBOR_WINDOW: i64 = 1;
/// How many of a result set's memories participate in co-retrieval pairing.
///
/// Pairing is quadratic, so this bounds the writes one search can produce at
/// `10 * 9 / 2 = 45`.
pub const CO_RETRIEVAL_PAIR_CAP: usize = 10;
/// Ceiling on an association's weight, so a pair retrieved together forever
/// does not run away.
pub const CO_RETRIEVAL_MAX_WEIGHT: i64 = 50;

/// One memory surfaced by an expansion, with the reason it was surfaced.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelatedMemory {
    pub id: String,
    pub content_snippet: String,
    pub category: String,
    pub created_at: String,
    /// Names of the entities linking this to a seed. `expand_entities` only.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub via_entities: Vec<String>,
    /// Source document and position. `include_neighbors` only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chunk_index: Option<i64>,
    /// How often this was retrieved alongside a seed. `expand_co_retrieval` only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub co_retrieval_weight: Option<i64>,
}

impl RelatedMemory {
    fn new(id: String, content: &str, category: String, created_at: String) -> Self {
        Self {
            id,
            // By characters, not bytes: a multi-byte character straddling the
            // boundary would panic a byte slice.
            content_snippet: content.chars().take(SNIPPET_CHARS).collect(),
            category,
            created_at,
            via_entities: Vec::new(),
            doc_id: None,
            chunk_index: None,
            co_retrieval_weight: None,
        }
    }
}

/// A search result set plus whichever expansions were requested.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemorySearchResponse {
    pub memories: Vec<MemorySearchResult>,
    // The token-budget envelope (#200). The trimming already happened; before
    // this, nothing said so, and a response cut in half was indistinguishable
    // from a complete one.
    /// How many candidates were ranked before the budget was applied.
    pub total_candidates: usize,
    /// How many survived it.
    pub returned: usize,
    /// How many were dropped — a count, as in the reference.
    pub trimmed: usize,
    /// Ids of the dropped candidates, in rank order (card #51).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trimmed_ids: Vec<String>,
    /// Estimated tokens across `memories`.
    pub tokens_used: usize,
    /// The budget that was in force. `0` means unlimited.
    pub budget: usize,
    /// What the wall-clock deadline did to this search (#257).
    ///
    /// Always present, unlike the expansions: "no deadline, nothing skipped"
    /// is a fact worth stating on every response, and a caller checking
    /// `degraded()` should not have to distinguish absent from clean.
    #[serde(default)]
    pub timing: crate::retrieval::SearchTiming,
    /// Nothing refined matched, so `memories` are raw session dialogs
    /// (ADR-0029).
    #[serde(default)]
    pub raw_fallback: bool,
    /// Dormant memories that matched but were left out because
    /// `include_dormant` was off (#230).
    #[serde(default)]
    pub dormant_excluded: usize,
    /// The L2/L3 persona bootstrap, when one was asked for (#255).
    ///
    /// `None` and `Some(empty)` are deliberately different answers: the first
    /// means the caller did not ask, the second that they asked and the
    /// persona had nothing to give. Collapsing them would make "the ladder is
    /// not producing anything" look identical to "the bootstrap is switched
    /// off", which is the confusion this field exists to end.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bootstrap: Option<crate::promotion::Bootstrap>,
    /// The window a date phrase in the query set, when inference is on and the
    /// caller gave none (card #63). The phrase was taken out of the query.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inferred_window: Option<crate::date_inference::InferredWindow>,
    /// How `as_of` / `valid_at` placed each hit (card #1724). Set only on a
    /// temporal search, which scans rather than ranks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temporal: Option<crate::temporal::TemporalReport>,
    /// Dead ends the query repeats, outside the ranking and `limit` (card
    /// #1484): at most three, within a quarter of the token budget.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<crate::dead_ends::Warning>,
    /// Matching dead ends left out by the cap or the budget.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub warnings_omitted: usize,
    /// Ids of hits a mute covers (card #1485). An explicit search still
    /// returns them; renderers mark each with `"muted": true`
    /// ([`crate::mute::mark_hits`]).
    #[serde(skip)]
    pub muted: std::collections::HashSet<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub related_via_entities: Option<Vec<RelatedMemory>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub related_via_neighbors: Option<Vec<RelatedMemory>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub related_via_co_retrieval: Option<Vec<RelatedMemory>>,
}

/// Reinforce the association between every pair of co-retrieved memories.
///
/// Called on **every** search that returns two or more results, whether or not
/// the caller asked to see associations — surfacing is opt-in, recording is
/// not. A graph that only filled when someone was already looking at it would
/// never have anything to show.
///
/// Pairs are **sorted before insert**, so `(a, b)` and `(b, a)` are one row.
/// Without that every weight would be split across two rows and read back at
/// half strength. The composite primary key does not impose an order, so this
/// is the write path's responsibility.
///
/// Returns the number of pairs touched.
pub fn record_co_retrieval(store: &Store<'_>, memory_ids: &[String]) -> Result<usize> {
    let ids = &memory_ids[..memory_ids.len().min(CO_RETRIEVAL_PAIR_CAP)];
    if ids.len() < 2 {
        return Ok(0);
    }

    let now = Utc::now().to_rfc3339();
    let related = Related::new(store);
    let mut touched = 0;
    for i in 0..ids.len() {
        for j in (i + 1)..ids.len() {
            let (a, b) = if ids[i] <= ids[j] {
                (&ids[i], &ids[j])
            } else {
                (&ids[j], &ids[i])
            };
            related.bump_pair(a, b, &now, CO_RETRIEVAL_MAX_WEIGHT)?;
            touched += 1;
        }
    }
    Ok(touched)
}

/// Other memories mentioning the same entities as the seeds, newest first.
///
/// Inner joins throughout, so a link whose endpoints have not arrived — sync
/// can deliver them out of order — stays invisible rather than producing a row
/// with holes in it.
///
/// `hidden` (quarantined memories, unless the search asked for them) never
/// appear and never take a place under the cap.
pub fn expand_via_entities(
    store: &Store<'_>,
    seed_ids: &[String],
    hidden: &HashSet<String>,
) -> Result<Vec<RelatedMemory>> {
    let rows = Related::new(store).via_entities(seed_ids)?;

    // One row per (memory, entity) pair, so the entity names are gathered onto
    // a single item rather than producing the same memory five times.
    let mut order: Vec<String> = Vec::new();
    let mut items: std::collections::HashMap<String, RelatedMemory> =
        std::collections::HashMap::new();
    for EntityRelative {
        memory:
            Relative {
                id,
                content,
                category,
                created_at,
            },
        entity_name,
    } in rows
    {
        if hidden.contains(&id) {
            continue;
        }
        if !items.contains_key(&id) {
            if order.len() >= EXPANSION_CAP {
                continue;
            }
            order.push(id.clone());
            items.insert(
                id.clone(),
                RelatedMemory::new(id.clone(), &content, category, created_at),
            );
        }
        let item = items.get_mut(&id).expect("just inserted");
        if !item.via_entities.contains(&entity_name) {
            item.via_entities.push(entity_name);
        }
    }

    Ok(order
        .into_iter()
        .filter_map(|id| items.remove(&id))
        .collect())
}

/// Sibling chunks of the same source document, within [`NEIGHBOR_WINDOW`]
/// positions of a seed.
///
/// Skips any seed without a `doc_id` — a manually added memory is not part of
/// a document, so it has no siblings. On a store with no importers this
/// returns nothing at all.
pub fn expand_via_neighbors(
    store: &Store<'_>,
    seeds: &[MemorySearchResult],
    hidden: &HashSet<String>,
) -> Result<Vec<RelatedMemory>> {
    let seed_ids: std::collections::HashSet<&str> =
        seeds.iter().map(|s| s.memory.id.as_str()).collect();
    let mut seen = std::collections::HashSet::new();
    let mut items = Vec::new();

    for seed in seeds {
        if items.len() >= EXPANSION_CAP {
            break;
        }
        let (doc_id, chunk_index) = match (&seed.memory.doc_id, seed.memory.chunk_index) {
            (Some(doc), Some(chunk)) => (doc, chunk),
            _ => continue,
        };

        let rows = Related::new(store).document_window(
            doc_id,
            chunk_index - NEIGHBOR_WINDOW,
            chunk_index + NEIGHBOR_WINDOW,
        )?;

        for row in rows {
            let memory = row.memory;
            if seed_ids.contains(memory.id.as_str())
                || hidden.contains(&memory.id)
                || !seen.insert(memory.id.clone())
            {
                continue;
            }
            if items.len() >= EXPANSION_CAP {
                break;
            }
            let mut item = RelatedMemory::new(
                memory.id.clone(),
                &memory.content,
                memory.category,
                memory.created_at,
            );
            item.doc_id = row.doc_id;
            item.chunk_index = row.chunk_index;
            items.push(item);
        }
    }

    Ok(items)
}

/// Memories most strongly co-retrieved with the seeds, strongest first.
///
/// Reads both sides of each association, since a pair is stored once under a
/// canonical order and either endpoint could be the seed.
pub fn expand_via_co_retrieval(
    store: &Store<'_>,
    seed_ids: &[String],
    hidden: &HashSet<String>,
) -> Result<Vec<RelatedMemory>> {
    let rows = Related::new(store).co_retrieved(seed_ids)?;

    let seeds: std::collections::HashSet<&str> = seed_ids.iter().map(String::as_str).collect();
    let mut seen = std::collections::HashSet::new();
    let mut items = Vec::new();
    for CoRetrieved {
        memory:
            Relative {
                id,
                content,
                category,
                created_at,
            },
        weight,
    } in rows
    {
        if seeds.contains(id.as_str()) || hidden.contains(&id) || !seen.insert(id.clone()) {
            continue;
        }
        if items.len() >= EXPANSION_CAP {
            break;
        }
        let mut item = RelatedMemory::new(id, &content, category, created_at);
        item.co_retrieval_weight = Some(weight);
        items.push(item);
    }

    Ok(items)
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}
