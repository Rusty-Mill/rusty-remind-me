//! One memory's trail: its revisions and what it names (Mill Board #1691).
//!
//! The read behind `GET /api/memories/{id}/history`, which Nano approved on
//! #764 (2026-12-04, "Approve all") as a read-only route "for revisions and
//! provenance". Revisions come from [`crate::history`]; provenance here is
//! what the store already links to the memory: its entities, the topics it
//! sits under (topic entities, `topic:<Label>`) and the references it names.
//! Who wrote it, from which client and session, rides on the memory row
//! itself and is not repeated.
//!
//! Nothing here writes, and nothing is computed that a store does not hold.

use crate::db::entities::Entities;
use crate::db::references::{MemoryReference, References};
use crate::db::{Result, Store};
use crate::history;
use crate::models::MemoryRevision;
use crate::topic::{is_topic_name, TopicName};
use serde::Serialize;

/// The most revisions one read returns.
pub const REVISIONS_MAX: usize = 50;

/// An entity the memory is linked to, as the dashboard links to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LinkedEntity {
    pub id: String,
    pub name: String,
    pub kind: Option<String>,
}

/// A memory's revisions, newest first, and what it names.
#[derive(Debug, Clone, Serialize)]
pub struct Trail {
    pub memory_id: String,
    pub revisions: Vec<MemoryRevision>,
    /// Entities other than topics, by name.
    pub entities: Vec<LinkedEntity>,
    /// Topic labels, without the `topic:` prefix, sorted.
    pub topics: Vec<String>,
    pub references: Vec<MemoryReference>,
}

/// The trail of live memory `memory_id`, with at most `limit` revisions
/// (capped at [`REVISIONS_MAX`]). `None` when there is no such live memory.
pub fn trail(store: &Store<'_>, memory_id: &str, limit: usize) -> Result<Option<Trail>> {
    if !history::memory_is_live(store, memory_id)? {
        return Ok(None);
    }
    let revisions = history::history(store, memory_id, limit.min(REVISIONS_MAX))?;
    let (topics, entities) = linked(store, memory_id)?;
    let references = References::new(store).for_memory(memory_id)?;
    Ok(Some(Trail {
        memory_id: memory_id.to_string(),
        revisions,
        entities,
        topics,
        references,
    }))
}

/// The memory's topics and its other entities, each sorted. A link whose
/// entity row is gone is skipped: it names nothing a reader can open.
fn linked(store: &Store<'_>, memory_id: &str) -> Result<(Vec<String>, Vec<LinkedEntity>)> {
    let entities = Entities::new(store);
    let mut topics = Vec::new();
    let mut others = Vec::new();
    for id in entities.entities_of(&[memory_id.to_string()])? {
        let Some(entity) = entities.get(&id)? else {
            continue;
        };
        if is_topic_name(&entity.name) {
            if let Ok(topic) = TopicName::parse(&entity.name) {
                topics.push(topic.label().to_string());
            }
            continue;
        }
        others.push(LinkedEntity {
            id: entity.id,
            name: entity.name,
            kind: entity.kind,
        });
    }
    topics.sort_by_key(|t| t.to_lowercase());
    others.sort_by_key(|e| e.name.to_lowercase());
    Ok((topics, others))
}
