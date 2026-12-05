//! The two capped, read-only graph reads behind the dashboard's Explore view
//! (card #1315; approved with the #764 redesign, pack D223).
//!
//! - [`topic_members`] pages the memories in one topic (or its whole
//!   subtree), newest first, read by `GET /api/topics/members`.
//! - [`focus_graph`] is the neighbourhood of one focus node (the topic root,
//!   a topic, an entity or a memory) as nodes and edges, read by
//!   `GET /api/graph`. The view starts from a focus and expands outward, so
//!   nothing here ever returns the whole graph: every answer is capped and
//!   says when it was cut.
//!
//! Both leave out what an ordinary listing leaves out: deleted, superseded,
//! sensitive and quarantined memories, and the topic tree's own claims.

use crate::db::entities::Entities;
use crate::db::memories::Memories;
use crate::db::Store;
use crate::entity::resolve_entity;
use crate::models::Memory;
use crate::time_window::TimeWindow;
use crate::topic::{self, Parent, Status, TopicName, TopicTree};
use crate::topic_curate::subtree_ids;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fmt;

/// Most members one [`topic_members`] page returns.
pub const MEMBERS_LIMIT_MAX: usize = 200;
/// Nodes a [`focus_graph`] returns when the caller names no cap.
pub const GRAPH_CAP_DEFAULT: usize = 100;
/// Most nodes a [`focus_graph`] returns, whatever the caller asks.
pub const GRAPH_CAP_MAX: usize = 500;
/// Deepest expansion a [`focus_graph`] makes.
pub const GRAPH_DEPTH_MAX: u32 = 2;
/// Characters of a memory's content used as its node label.
const LABEL_CHARS: usize = 120;

/// Why a graph read failed; each maps to one HTTP status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphError {
    /// A malformed argument (400).
    Invalid(String),
    /// The focus names nothing visible (404).
    UnknownFocus(String),
    /// The store failed (500).
    Store(String),
}

impl fmt::Display for GraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(m) | Self::UnknownFocus(m) | Self::Store(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for GraphError {}

fn store_err(e: impl fmt::Display) -> GraphError {
    GraphError::Store(e.to_string())
}

/// Filters on the memories a graph read returns. Counts on topic and entity
/// nodes are not filtered: they say how big a node is, not what this view
/// shows of it.
#[derive(Debug, Clone, Default)]
pub struct MemberFilter {
    pub project: Option<String>,
    pub category: Option<String>,
    pub source: Option<String>,
    /// On `created_at`, as search reads it.
    pub window: TimeWindow,
}

impl MemberFilter {
    /// Whether `m` is visible and passes every set filter.
    pub fn admits(&self, m: &Memory) -> bool {
        let eq = |want: &Option<String>, got: Option<&str>| {
            want.as_deref()
                .is_none_or(|w| got.is_some_and(|g| g.eq_ignore_ascii_case(w)))
        };
        visible(m)
            && eq(&self.project, m.project.as_deref())
            && eq(&self.category, Some(&m.category))
            && eq(&self.source, Some(&m.source))
            && self.window.contains_memory(m)
    }
}

/// Live, unsuperseded, not sensitive, not quarantined, not a topic claim.
fn visible(m: &Memory) -> bool {
    m.deleted_at.is_none()
        && m.superseded_by.is_none()
        && !m.sensitive
        && !crate::quarantine::is_quarantined(&m.metadata)
        && m.source != topic::SOURCE
}

/// One memory, trimmed for a list or a node.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MemberSummary {
    pub id: String,
    pub snippet: String,
    pub category: String,
    pub memory_type: Option<String>,
    pub project: Option<String>,
    pub source: String,
    pub created_at: String,
}

impl MemberSummary {
    fn of(m: &Memory) -> Self {
        Self {
            id: m.id.clone(),
            snippet: snippet(&m.content),
            category: m.category.clone(),
            memory_type: m.memory_type.clone(),
            project: m.project.clone(),
            source: m.source.clone(),
            created_at: m.created_at.clone(),
        }
    }
}

fn snippet(content: &str) -> String {
    let flat = content.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(LABEL_CHARS) {
        Some((cut, _)) => format!("{}…", &flat[..cut]),
        None => flat,
    }
}

/// A page of [`topic_members`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MembersPage {
    pub topic: String,
    /// Whether members of topics below were included.
    pub below: bool,
    /// Members passing the filter, across all pages.
    pub total: usize,
    pub count: usize,
    pub offset: usize,
    pub limit: usize,
    pub has_more: bool,
    pub members: Vec<MemberSummary>,
}

/// The memories in `topic` (and, with `below`, every topic under it) that
/// `filter` admits, newest first, `limit` (1 to [`MEMBERS_LIMIT_MAX`],
/// clamped) from `offset`.
pub fn topic_members(
    store: &Store<'_>,
    topic: &str,
    below: bool,
    filter: &MemberFilter,
    limit: usize,
    offset: usize,
) -> Result<MembersPage, GraphError> {
    let tree = topic::tree(store).map_err(store_err)?;
    let name = known_topic(&tree, topic)?;
    let memories = Memories::new(store);
    let ids = if below {
        subtree_ids(&tree, &memories, &name).map_err(GraphError::Store)?
    } else {
        let entity_id = tree
            .get(&name)
            .map(|t| t.entity_id.clone())
            .unwrap_or_default();
        memories.linked_ids(&entity_id).map_err(store_err)?
    };
    let admitted = newest_admitted(&memories, ids, filter)?;
    let limit = limit.clamp(1, MEMBERS_LIMIT_MAX);
    let mut page: Vec<Memory> = admitted.iter().skip(offset).take(limit).cloned().collect();
    // A dialog's text comes from the dialog store in primary (#1655, S2a).
    crate::dialog_read::bodies_from_store(store, page.iter_mut()).map_err(store_err)?;
    let members: Vec<MemberSummary> = page.iter().map(MemberSummary::of).collect();
    Ok(MembersPage {
        topic: name.as_str().to_string(),
        below,
        total: admitted.len(),
        count: members.len(),
        offset,
        limit,
        has_more: admitted.len() > offset + members.len(),
        members,
    })
}

/// `raw` parsed as a topic that exists in `tree`.
fn known_topic(tree: &TopicTree, raw: &str) -> Result<TopicName, GraphError> {
    let name = TopicName::parse(raw).map_err(|e| GraphError::Invalid(e.to_string()))?;
    match tree.get(&name) {
        Some(t) => Ok(t.name.clone()),
        None => Err(GraphError::UnknownFocus(format!(
            "'{name}' is not a valid topic"
        ))),
    }
}

/// The memories `ids` names that `filter` admits, newest first.
fn newest_admitted(
    memories: &Memories<'_>,
    ids: HashSet<String>,
    filter: &MemberFilter,
) -> Result<Vec<Memory>, GraphError> {
    let ids: Vec<String> = ids.into_iter().collect();
    let mut found: Vec<Memory> = memories
        .get_many(&ids)
        .map_err(store_err)?
        .into_iter()
        .filter(|m| filter.admits(m))
        .collect();
    found.sort_by(|a, b| {
        b.created_at
            .cmp(&a.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(found)
}

// --- the focus graph ---------------------------------------------------------

/// Where a [`focus_graph`] starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Focus {
    /// The top of the topic tree: the zoomed-out view.
    Root,
    /// A topic, by name (`MBSE` or `topic:MBSE`).
    Topic(String),
    /// An entity, by name, alias or id.
    Entity(String),
    /// A memory, by id.
    Memory(String),
}

impl Focus {
    /// `kind` (`root`, `topic`, `entity` or `memory`; `root` when absent)
    /// and its `id`, which every kind but `root` needs.
    pub fn parse(kind: Option<&str>, id: Option<&str>) -> Result<Self, GraphError> {
        let id = id.map(str::trim).filter(|v| !v.is_empty());
        let kind = kind
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .unwrap_or("root");
        let need = |make: fn(String) -> Focus| {
            id.map(|v| make(v.to_string()))
                .ok_or_else(|| GraphError::Invalid(format!("focus kind '{kind}' needs an id")))
        };
        match kind {
            "root" => Ok(Self::Root),
            "topic" => need(Self::Topic),
            "entity" => need(Self::Entity),
            "memory" => need(Self::Memory),
            other => Err(GraphError::Invalid(format!(
                "unknown focus kind '{other}' (root, topic, entity or memory)"
            ))),
        }
    }
}

/// What a [`Node`] stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeKind {
    Root,
    Topic,
    Entity,
    Memory,
}

/// One node. `id` is the name the matching route takes: a topic's
/// `topic:<Label>`, an entity's id, a memory's id, or `root`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Node {
    pub id: String,
    pub kind: NodeKind,
    pub label: String,
    /// Its size: memories in a topic's subtree, memories linked to an entity,
    /// 1 for a memory, top-level topics for the root.
    pub count: usize,
    /// Hops from the focus, which is 0.
    pub depth: u32,
    /// A memory node's details; absent for every other kind.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory: Option<MemberSummary>,
}

/// One edge between two returned nodes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Edge {
    pub from: String,
    pub to: String,
    /// `contains` (topic to subtopic), `member` (topic to memory), `mentions`
    /// (memory to entity) or an entity relation's own label.
    pub relation: String,
}

/// The answer of [`focus_graph`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Graph {
    /// The focus node's id.
    pub focus: String,
    pub depth: u32,
    pub cap: usize,
    /// The focus first, then in discovery order.
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// Whether the cap left nodes out.
    pub truncated: bool,
}

/// Nodes and edges collected under a cap; an edge is kept only when both of
/// its ends were.
struct Builder {
    cap: usize,
    nodes: Vec<Node>,
    seen: HashSet<String>,
    edges: Vec<Edge>,
    edge_keys: HashSet<(String, String, String)>,
    truncated: bool,
}

impl Builder {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            nodes: Vec::new(),
            seen: HashSet::new(),
            edges: Vec::new(),
            edge_keys: HashSet::new(),
            truncated: false,
        }
    }

    fn has(&self, id: &str) -> bool {
        self.seen.contains(id)
    }

    fn full(&self) -> bool {
        self.nodes.len() >= self.cap
    }

    /// Add memory `m` as a node at `at` hops, like [`Self::node`], reading
    /// its text ([`memory_node`]) only when it will be shown: a memory the
    /// cap leaves out is never read, so it cannot fail the graph.
    fn memory(&mut self, store: &Store<'_>, m: &Memory, at: u32) -> Result<bool, GraphError> {
        if self.has(&m.id) {
            return Ok(true);
        }
        if self.full() {
            self.truncated = true;
            return Ok(false);
        }
        Ok(self.node(memory_node(store, m, at)?))
    }

    /// Add `node` unless it is already there; `false` when the cap refused it.
    fn node(&mut self, node: Node) -> bool {
        if self.has(&node.id) {
            return true;
        }
        if self.full() {
            self.truncated = true;
            return false;
        }
        self.seen.insert(node.id.clone());
        self.nodes.push(node);
        true
    }

    fn edge(&mut self, from: &str, to: &str, relation: &str) {
        if !self.has(from) || !self.has(to) {
            return;
        }
        let key = (from.to_string(), to.to_string(), relation.to_string());
        if self.edge_keys.insert(key) {
            self.edges.push(Edge {
                from: from.to_string(),
                to: to.to_string(),
                relation: relation.to_string(),
            });
        }
    }

    fn finish(self, focus: String, depth: u32) -> Graph {
        Graph {
            focus,
            depth,
            cap: self.cap,
            nodes: self.nodes,
            edges: self.edges,
            truncated: self.truncated,
        }
    }
}

/// The neighbourhood of `focus`, `depth` hops out (1 to
/// [`GRAPH_DEPTH_MAX`], clamped), at most `cap` nodes (1 to
/// [`GRAPH_CAP_MAX`], clamped). Memory nodes pass `filter`; the focus memory
/// must too.
///
/// - Root: the top-level topics, and at depth 2 their subtopics.
/// - Topic: its subtopics (depth 2: theirs too), then its own members.
/// - Entity: the entities related to it within `depth` hops, then the
///   memories linked to it.
/// - Memory: the topics and entities it is linked to, and at depth 2 the
///   entities related to those.
pub fn focus_graph(
    store: &Store<'_>,
    focus: &Focus,
    depth: u32,
    cap: usize,
    filter: &MemberFilter,
) -> Result<Graph, GraphError> {
    let depth = depth.clamp(1, GRAPH_DEPTH_MAX);
    let mut b = Builder::new(cap.clamp(1, GRAPH_CAP_MAX));
    let tree = topic::tree(store).map_err(store_err)?;
    let ctx = Ctx {
        store,
        tree: &tree,
        topics_by_entity: tree
            .topics
            .iter()
            .filter(|t| t.status != Status::Retired)
            .map(|t| (t.entity_id.clone(), t.name.clone()))
            .collect(),
        memories: Memories::new(store),
        filter,
    };
    let focus_id = match focus {
        Focus::Root => ctx.root(&mut b, depth)?,
        Focus::Topic(raw) => ctx.topic(&mut b, raw, depth)?,
        Focus::Entity(raw) => ctx.entity(&mut b, raw, depth)?,
        Focus::Memory(raw) => ctx.memory(&mut b, raw, depth)?,
    };
    Ok(b.finish(focus_id, depth))
}

/// What every expansion reads.
struct Ctx<'a, 's> {
    store: &'a Store<'s>,
    tree: &'a TopicTree,
    /// Live topics by their entity id.
    topics_by_entity: HashMap<String, TopicName>,
    memories: Memories<'a>,
    filter: &'a MemberFilter,
}

impl Ctx<'_, '_> {
    fn root(&self, b: &mut Builder, depth: u32) -> Result<String, GraphError> {
        let top = self
            .tree
            .children(&Parent::Root)
            .filter(|t| t.status != Status::Retired)
            .count();
        b.node(Node {
            id: topic::ROOT.to_string(),
            kind: NodeKind::Root,
            label: "All topics".to_string(),
            count: top,
            depth: 0,
            memory: None,
        });
        self.subtopics(b, topic::ROOT, &Parent::Root, 1, depth)?;
        Ok(topic::ROOT.to_string())
    }

    /// Topics under `parent`, as nodes at `at` hops joined to `from`, and
    /// below them until `depth`.
    fn subtopics(
        &self,
        b: &mut Builder,
        from: &str,
        parent: &Parent,
        at: u32,
        depth: u32,
    ) -> Result<(), GraphError> {
        if at > depth {
            return Ok(());
        }
        let mut rows = Vec::new();
        for t in self.tree.children(parent) {
            if t.status != Status::Retired {
                rows.push(self.topic_node(&t.name, at)?);
            }
        }
        rows.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.label.cmp(&b.label)));
        let mut added = Vec::new();
        for node in rows {
            let id = node.id.clone();
            if !b.node(node) {
                break;
            }
            b.edge(from, &id, "contains");
            added.push(id);
        }
        for id in added {
            let name = TopicName::parse(&id).map_err(store_err)?;
            self.subtopics(b, &id, &Parent::Topic(name), at + 1, depth)?;
        }
        Ok(())
    }

    fn topic(&self, b: &mut Builder, raw: &str, depth: u32) -> Result<String, GraphError> {
        let name = known_topic(self.tree, raw)?;
        let id = name.as_str().to_string();
        b.node(self.topic_node(&name, 0)?);
        self.subtopics(b, &id, &Parent::Topic(name.clone()), 1, depth)?;
        let entity_id = self
            .tree
            .get(&name)
            .map(|t| t.entity_id.clone())
            .unwrap_or_default();
        let members = self.memories.linked_ids(&entity_id).map_err(store_err)?;
        self.memory_nodes(b, &id, members, Link::Member, 1)?;
        Ok(id)
    }

    fn entity(&self, b: &mut Builder, raw: &str, depth: u32) -> Result<String, GraphError> {
        let entity = resolve_entity(self.store, raw)
            .map_err(store_err)?
            .ok_or_else(|| GraphError::UnknownFocus(format!("No entity found matching {raw:?}")))?;
        if self.topic_of(&entity.id).is_some() {
            return self.topic(b, &entity.name, depth);
        }
        b.node(self.entity_node(&entity.id, &entity.name, 0)?);
        self.relations_from(b, std::slice::from_ref(&entity.id), 0, depth)?;
        let linked = self.memories.linked_ids(&entity.id).map_err(store_err)?;
        self.memory_nodes(b, &entity.id, linked, Link::Mentions, 1)?;
        Ok(entity.id)
    }

    fn memory(&self, b: &mut Builder, raw: &str, depth: u32) -> Result<String, GraphError> {
        let unknown = || GraphError::UnknownFocus(format!("No memory {raw:?}"));
        let memory = self
            .memories
            .get_live(raw.trim())
            .map_err(store_err)?
            .filter(|m| self.filter.admits(m))
            .ok_or_else(unknown)?;
        b.memory(self.store, &memory, 0)?;
        let linked = Entities::new(self.store)
            .entities_of(std::slice::from_ref(&memory.id))
            .map_err(store_err)?;
        let mut plain = Vec::new();
        for entity_id in linked {
            let added = match self.topic_of(&entity_id) {
                Some(t) => {
                    let id = t.as_str().to_string();
                    let added = b.node(self.topic_node(&t, 1)?);
                    Link::Member.join(b, &id, &memory.id);
                    added
                }
                None => {
                    let Some(e) = Entities::new(self.store)
                        .get(&entity_id)
                        .map_err(store_err)?
                    else {
                        continue;
                    };
                    let added = b.node(self.entity_node(&e.id, &e.name, 1)?);
                    Link::Mentions.join(b, &e.id, &memory.id);
                    plain.push(e.id);
                    added
                }
            };
            if !added {
                break;
            }
        }
        if depth > 1 && !plain.is_empty() {
            self.relations_from(b, &plain, 1, 2)?;
        }
        Ok(memory.id)
    }

    /// Entities related to `seeds`, which sit `base` hops from the focus,
    /// as nodes and edges, walking until `depth`.
    fn relations_from(
        &self,
        b: &mut Builder,
        seeds: &[String],
        base: u32,
        depth: u32,
    ) -> Result<(), GraphError> {
        let hops = depth.saturating_sub(base);
        if hops == 0 {
            return Ok(());
        }
        let mut frontier = seeds.to_vec();
        for hop in 1..=hops {
            if frontier.is_empty() {
                break;
            }
            let found = Entities::new(self.store)
                .relations_touching(&frontier, None, hop)
                .map_err(store_err)?;
            let mut next = Vec::new();
            for (_, edge) in found {
                let at = base + hop;
                let from = self.end(
                    b,
                    &edge.subject_entity_id,
                    &edge.subject_name,
                    at,
                    &mut next,
                )?;
                let to = self.end(b, &edge.object_entity_id, &edge.object_name, at, &mut next)?;
                if let (Some(from), Some(to)) = (from, to) {
                    b.edge(&from, &to, &edge.relation);
                }
            }
            frontier = next;
        }
        Ok(())
    }

    /// One end of a relation as a node id, adding its node when new: a
    /// topic as its topic node (never walked through), any other entity as
    /// an entity node that joins `next`. `None` when the cap refused it.
    fn end(
        &self,
        b: &mut Builder,
        entity_id: &str,
        name: &str,
        at: u32,
        next: &mut Vec<String>,
    ) -> Result<Option<String>, GraphError> {
        if let Some(t) = self.topic_of(entity_id) {
            let id = t.as_str().to_string();
            let kept = b.has(&id) || b.node(self.topic_node(&t, at)?);
            return Ok(kept.then_some(id));
        }
        if b.has(entity_id) {
            return Ok(Some(entity_id.to_string()));
        }
        if !b.node(self.entity_node(entity_id, name, at)?) {
            return Ok(None);
        }
        next.push(entity_id.to_string());
        Ok(Some(entity_id.to_string()))
    }

    /// The memories `ids` names that the filter admits, newest first, as
    /// nodes at `at` hops, each joined to `anchor` by `link`.
    fn memory_nodes(
        &self,
        b: &mut Builder,
        anchor: &str,
        ids: HashSet<String>,
        link: Link,
        at: u32,
    ) -> Result<(), GraphError> {
        for m in newest_admitted(&self.memories, ids, self.filter)? {
            if !b.memory(self.store, &m, at)? {
                break;
            }
            link.join(b, anchor, &m.id);
        }
        Ok(())
    }

    fn entity_node(&self, id: &str, name: &str, at: u32) -> Result<Node, GraphError> {
        let count = self.visible_count(self.memories.linked_ids(id).map_err(store_err)?)?;
        Ok(Node {
            id: id.to_string(),
            kind: NodeKind::Entity,
            label: name.to_string(),
            count,
            depth: at,
            memory: None,
        })
    }

    /// A topic's node; its count is the visible memories in its subtree.
    fn topic_node(&self, name: &TopicName, at: u32) -> Result<Node, GraphError> {
        let ids = subtree_ids(self.tree, &self.memories, name).map_err(GraphError::Store)?;
        Ok(Node {
            id: name.as_str().to_string(),
            kind: NodeKind::Topic,
            label: name.label().to_string(),
            count: self.visible_count(ids)?,
            depth: at,
            memory: None,
        })
    }

    /// How many of `ids` an ordinary listing shows: the same exclusions as
    /// every memory node, but none of the caller's filters.
    fn visible_count(&self, ids: HashSet<String>) -> Result<usize, GraphError> {
        let ids: Vec<String> = ids.into_iter().collect();
        let found = self.memories.get_many(&ids).map_err(store_err)?;
        Ok(found.iter().filter(|m| visible(m)).count())
    }

    /// The live topic whose entity is `entity_id`, if any.
    fn topic_of(&self, entity_id: &str) -> Option<TopicName> {
        self.topics_by_entity.get(entity_id).cloned()
    }
}

/// How a memory node joins the node it was found from.
#[derive(Debug, Clone, Copy)]
enum Link {
    /// topic → memory
    Member,
    /// memory → entity
    Mentions,
}

impl Link {
    fn join(self, b: &mut Builder, anchor: &str, memory_id: &str) {
        match self {
            Self::Member => b.edge(anchor, memory_id, "member"),
            Self::Mentions => b.edge(memory_id, anchor, "mentions"),
        }
    }
}

/// `m` as a node, its label from the text a reader is shown: a dialog's
/// from the dialog store in primary (#1655, S2a).
fn memory_node(store: &Store<'_>, m: &Memory, at: u32) -> Result<Node, GraphError> {
    let mut shown = m.clone();
    crate::dialog_read::body_from_store(store, &mut shown).map_err(store_err)?;
    let summary = MemberSummary::of(&shown);
    Ok(Node {
        id: m.id.clone(),
        kind: NodeKind::Memory,
        label: summary.snippet.clone(),
        count: 1,
        depth: at,
        memory: Some(summary),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::memories::NewMemory;
    use crate::db::Database;
    use crate::entity::{link_memory_entity, upsert_entity, upsert_entity_relation};
    use crate::models::EntityInput;
    use crate::topic::SetInput;

    fn make(store: &Store<'_>, label: &str, parent: &str) {
        topic::set(
            store,
            &SetInput {
                topic: TopicName::parse(label).unwrap(),
                parent: Some(Parent::parse(parent).unwrap()),
                status: Some(Status::Active),
                evidence: Vec::new(),
                because: Some("test".into()),
                confirmed_by: "human".into(),
            },
        )
        .unwrap();
    }

    /// A memory created at `at` (an hour of 2026-12-01), in `category`.
    fn memory(store: &Store<'_>, at: u32, category: &str) -> String {
        let id = format!("mem_{}", uuid::Uuid::new_v4().simple());
        let when = format!("2026-12-01T{at:02}:00:00+00:00");
        let mut row = NewMemory::new(id.clone(), format!("memory at {at}"), &when);
        row.category = category.into();
        Memories::new(store).insert(&row).unwrap();
        id
    }

    fn member(store: &Store<'_>, label: &str, at: u32) -> String {
        let id = memory(store, at, "fact");
        topic::assign(store, &id, &TopicName::parse(label).unwrap()).unwrap();
        id
    }

    fn entity(store: &Store<'_>, name: &str) -> String {
        upsert_entity(
            store,
            &EntityInput {
                name: name.into(),
                kind: Some("tool".into()),
                aliases: Vec::new(),
            },
        )
        .unwrap()
        .id
    }

    fn ids(graph: &Graph) -> Vec<(&str, NodeKind, u32)> {
        graph
            .nodes
            .iter()
            .map(|n| (n.label.as_str(), n.kind, n.depth))
            .collect()
    }

    fn all() -> MemberFilter {
        MemberFilter::default()
    }

    /// Engineering > Systems, and Cooking, with members in each.
    fn seeded(store: &Store<'_>) -> (String, String, String) {
        make(store, "Engineering", "root");
        make(store, "Systems", "Engineering");
        make(store, "Cooking", "root");
        let eng = member(store, "Engineering", 1);
        let sys = member(store, "Systems", 2);
        let cook = member(store, "Cooking", 3);
        (eng, sys, cook)
    }

    #[test]
    fn members_page_newest_first_and_can_include_subtopics() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        let (eng, sys, _) = seeded(&store);

        let direct = topic_members(&store, "Engineering", false, &all(), 50, 0).unwrap();
        assert_eq!(direct.topic, "topic:Engineering");
        assert_eq!((direct.total, direct.has_more), (1, false));
        assert_eq!(direct.members[0].id, eng);

        let below = topic_members(&store, "topic:Engineering", true, &all(), 1, 0).unwrap();
        assert_eq!((below.total, below.count, below.has_more), (2, 1, true));
        assert_eq!(below.members[0].id, sys, "newest first");
        let next = topic_members(&store, "Engineering", true, &all(), 1, 1).unwrap();
        assert_eq!(
            (next.members[0].id.as_str(), next.has_more),
            (eng.as_str(), false)
        );
    }

    #[test]
    fn members_clamp_the_limit_and_apply_filters() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        make(&store, "Engineering", "root");
        for at in 0..3 {
            member(&store, "Engineering", at);
        }
        let decision = memory(&store, 5, "decision");
        topic::assign(&store, &decision, &TopicName::parse("Engineering").unwrap()).unwrap();

        let page = topic_members(&store, "Engineering", false, &all(), 0, 0).unwrap();
        assert_eq!((page.limit, page.count, page.total), (1, 1, 4));
        let page = topic_members(&store, "Engineering", false, &all(), 10_000, 0).unwrap();
        assert_eq!(page.limit, MEMBERS_LIMIT_MAX);

        let only = MemberFilter {
            category: Some("DECISION".into()),
            ..all()
        };
        let page = topic_members(&store, "Engineering", false, &only, 50, 0).unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.members[0].id, decision);

        let window = MemberFilter {
            window: crate::dialog_browse::window(Some("2026-12-01T02:00:00Z"), None).unwrap(),
            ..all()
        };
        let page = topic_members(&store, "Engineering", false, &window, 50, 0).unwrap();
        assert_eq!(page.total, 2, "02:00 and 05:00");
    }

    #[test]
    fn members_refuse_an_unknown_or_malformed_topic() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        assert!(matches!(
            topic_members(&store, "Nowhere", false, &all(), 10, 0),
            Err(GraphError::UnknownFocus(_))
        ));
        assert!(matches!(
            topic_members(&store, "  ", false, &all(), 10, 0),
            Err(GraphError::Invalid(_))
        ));
    }

    #[test]
    fn members_hide_sensitive_and_superseded_memories() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        make(&store, "Engineering", "root");
        for (n, hidden) in [(0, "sensitive"), (1, "superseded"), (2, "")] {
            let id = format!("mem_hidden_{n}");
            let mut row = NewMemory::new(id.clone(), "x", "2026-12-01T00:00:00+00:00");
            row.sensitive = hidden == "sensitive";
            if hidden == "superseded" {
                row.superseded_by = Some("mem_other".into());
            }
            Memories::new(&store).insert(&row).unwrap();
            link_memory_entity(
                &store,
                &id,
                &TopicName::parse("Engineering").unwrap().entity_id(),
            )
            .unwrap();
        }
        let page = topic_members(&store, "Engineering", false, &all(), 50, 0).unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.members[0].id, "mem_hidden_2");
    }

    #[test]
    fn an_empty_store_has_only_the_root() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        let g = focus_graph(&store, &Focus::Root, 2, 50, &all()).unwrap();
        assert_eq!(g.focus, "root");
        assert_eq!(ids(&g), [("All topics", NodeKind::Root, 0)]);
        assert!(g.edges.is_empty() && !g.truncated);
    }

    #[test]
    fn the_root_rolls_up_top_topics_and_depth_two_opens_subtopics() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        seeded(&store);

        let one = focus_graph(&store, &Focus::Root, 1, 50, &all()).unwrap();
        let counts: Vec<(&str, usize)> = one
            .nodes
            .iter()
            .map(|n| (n.label.as_str(), n.count))
            .collect();
        assert_eq!(
            counts,
            [("All topics", 2), ("Engineering", 2), ("Cooking", 1)]
        );
        assert_eq!(one.edges.len(), 2);

        let two = focus_graph(&store, &Focus::Root, 9, 50, &all()).unwrap();
        assert_eq!(two.depth, GRAPH_DEPTH_MAX, "depth is clamped");
        assert!(ids(&two).contains(&("Systems", NodeKind::Topic, 2)));
        assert!(two.edges.contains(&Edge {
            from: "topic:Engineering".into(),
            to: "topic:Systems".into(),
            relation: "contains".into(),
        }));
    }

    #[test]
    fn the_cap_cuts_the_graph_and_says_so() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        seeded(&store);
        let g = focus_graph(&store, &Focus::Root, 2, 2, &all()).unwrap();
        assert_eq!(g.nodes.len(), 2);
        assert!(g.truncated);
        assert!(g.edges.iter().all(|e| g.nodes.iter().any(|n| n.id == e.to)));
        let floor = focus_graph(&store, &Focus::Root, 1, 0, &all()).unwrap();
        assert_eq!((floor.cap, floor.nodes.len()), (1, 1));
        let ceiling = focus_graph(&store, &Focus::Root, 1, usize::MAX, &all()).unwrap();
        assert_eq!(ceiling.cap, GRAPH_CAP_MAX);
    }

    #[test]
    fn a_topic_focus_shows_subtopics_then_its_own_members() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        let (eng, sys, _) = seeded(&store);
        let g = focus_graph(&store, &Focus::Topic("Engineering".into()), 1, 50, &all()).unwrap();
        assert_eq!(g.focus, "topic:Engineering");
        assert_eq!(g.nodes[0].count, 2, "the whole subtree");
        assert_eq!(g.nodes[1].label, "Systems");
        assert_eq!(g.nodes[2].id, eng);
        assert!(
            g.nodes.iter().all(|n| n.id != sys),
            "a subtopic's members wait for its own focus"
        );
        assert!(g.edges.contains(&Edge {
            from: "topic:Engineering".into(),
            to: eng.clone(),
            relation: "member".into(),
        }));
        assert!(matches!(
            focus_graph(&store, &Focus::Topic("Nowhere".into()), 1, 50, &all()),
            Err(GraphError::UnknownFocus(_))
        ));
    }

    #[test]
    fn an_entity_focus_walks_relations_and_lists_its_memories() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        let rust = entity(&store, "Rust");
        let cargo = entity(&store, "Cargo");
        let crates = entity(&store, "crates.io");
        upsert_entity_relation(&store, &cargo, "builds", &rust).unwrap();
        upsert_entity_relation(&store, &cargo, "pulls from", &crates).unwrap();
        let m = memory(&store, 1, "fact");
        link_memory_entity(&store, &m, &rust).unwrap();

        let one = focus_graph(&store, &Focus::Entity("rust".into()), 1, 50, &all()).unwrap();
        assert_eq!(
            ids(&one),
            [
                ("Rust", NodeKind::Entity, 0),
                ("Cargo", NodeKind::Entity, 1),
                ("memory at 1", NodeKind::Memory, 1),
            ]
        );
        assert_eq!(one.nodes[0].count, 1);
        assert!(one.edges.contains(&Edge {
            from: m.clone(),
            to: rust.clone(),
            relation: "mentions".into(),
        }));

        let two = focus_graph(&store, &Focus::Entity("Rust".into()), 2, 50, &all()).unwrap();
        assert!(ids(&two).contains(&("crates.io", NodeKind::Entity, 2)));
        assert!(matches!(
            focus_graph(&store, &Focus::Entity("Nobody".into()), 1, 50, &all()),
            Err(GraphError::UnknownFocus(_))
        ));
    }

    #[test]
    fn a_memory_focus_shows_its_topics_and_entities() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        seeded(&store);
        let rust = entity(&store, "Rust");
        let cargo = entity(&store, "Cargo");
        upsert_entity_relation(&store, &cargo, "builds", &rust).unwrap();
        let m = member(&store, "Systems", 4);
        link_memory_entity(&store, &m, &rust).unwrap();

        let one = focus_graph(&store, &Focus::Memory(m.clone()), 1, 50, &all()).unwrap();
        let mut got = ids(&one);
        got.sort_by_key(|n| n.0);
        assert_eq!(
            got,
            [
                ("Rust", NodeKind::Entity, 1),
                ("Systems", NodeKind::Topic, 1),
                ("memory at 4", NodeKind::Memory, 0),
            ]
        );
        let two = focus_graph(&store, &Focus::Memory(m.clone()), 2, 50, &all()).unwrap();
        assert!(ids(&two).contains(&("Cargo", NodeKind::Entity, 2)));

        let hidden = MemberFilter {
            category: Some("decision".into()),
            ..all()
        };
        assert!(matches!(
            focus_graph(&store, &Focus::Memory(m), 1, 50, &hidden),
            Err(GraphError::UnknownFocus(_))
        ));
        assert!(matches!(
            focus_graph(&store, &Focus::Memory("mem_missing".into()), 1, 50, &all()),
            Err(GraphError::UnknownFocus(_))
        ));
    }

    #[test]
    fn a_relation_walk_cut_by_the_cap_says_so() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        let a = entity(&store, "A");
        for other in ["B", "C"] {
            let id = entity(&store, other);
            upsert_entity_relation(&store, &a, "knows", &id).unwrap();
        }
        let g = focus_graph(&store, &Focus::Entity("A".into()), 1, 2, &all()).unwrap();
        assert_eq!(g.nodes.len(), 2);
        assert!(g.truncated, "C was left out");
        let whole = focus_graph(&store, &Focus::Entity("A".into()), 1, 3, &all()).unwrap();
        assert!(!whole.truncated);
    }

    #[test]
    fn counts_leave_out_hidden_memories() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        make(&store, "Engineering", "root");
        let tool = entity(&store, "Rust");
        for (n, sensitive) in [(0, true), (1, false)] {
            let id = format!("mem_count_{n}");
            let mut row = NewMemory::new(id.clone(), "x", "2026-12-01T00:00:00+00:00");
            row.sensitive = sensitive;
            Memories::new(&store).insert(&row).unwrap();
            link_memory_entity(
                &store,
                &id,
                &TopicName::parse("Engineering").unwrap().entity_id(),
            )
            .unwrap();
            link_memory_entity(&store, &id, &tool).unwrap();
        }
        let root = focus_graph(&store, &Focus::Root, 1, 50, &all()).unwrap();
        assert_eq!(root.nodes[1].count, 1);
        let topic =
            focus_graph(&store, &Focus::Topic("Engineering".into()), 1, 50, &all()).unwrap();
        assert_eq!(topic.nodes[0].count, 1);
        let rust = focus_graph(&store, &Focus::Entity("Rust".into()), 1, 50, &all()).unwrap();
        assert_eq!(rust.nodes[0].count, 1);
    }

    #[test]
    fn a_relation_to_a_topic_shows_the_topic_and_stops_there() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        make(&store, "Systems", "root");
        let topic_entity = TopicName::parse("Systems").unwrap().entity_id();
        let a = entity(&store, "A");
        let b = entity(&store, "B");
        upsert_entity_relation(&store, &a, "studies", &topic_entity).unwrap();
        upsert_entity_relation(&store, &topic_entity, "includes", &b).unwrap();

        let g = focus_graph(&store, &Focus::Entity("A".into()), 2, 50, &all()).unwrap();
        assert_eq!(
            ids(&g),
            [("A", NodeKind::Entity, 0), ("Systems", NodeKind::Topic, 1)]
        );
        assert_eq!(
            g.edges,
            [Edge {
                from: a,
                to: "topic:Systems".into(),
                relation: "studies".into(),
            }]
        );
    }

    #[test]
    fn a_focus_parses_its_kind_and_needs_an_id() {
        assert_eq!(Focus::parse(None, None).unwrap(), Focus::Root);
        assert_eq!(
            Focus::parse(Some("topic"), Some(" MBSE ")).unwrap(),
            Focus::Topic("MBSE".into())
        );
        assert!(matches!(
            Focus::parse(Some("entity"), Some("")),
            Err(GraphError::Invalid(_))
        ));
        assert!(matches!(
            Focus::parse(Some("galaxy"), Some("x")),
            Err(GraphError::Invalid(_))
        ));
    }
}
