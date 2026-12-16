//! Splitting leaf topics that grew past the split size
//! (`docs/design/topic-taxonomy.md` §3, card #1816).
//!
//! [`rebalance`] finds every active leaf over [`SeedParams::leaf_max`],
//! clusters its members with the seed's own k-means ([`cluster_tree`], so a
//! split is as reproducible as a seed) and either shows the plan or writes it.
//! Writing makes each part a child topic named `<Topic> / part N`, moves the
//! members from the leaf to their part, and leaves the leaf as an interior
//! topic (ancestors are implied, never stored). Naming with the local model
//! and the propose, confirm, reject lifecycle are later work: rename a part
//! with `topics rename`.
//!
//! A run that stops part way is safe to repeat. Any active topic still over
//! the limit is picked up again, members already in a part are dropped from
//! it, and new parts take the next free number, so a part is never reused for
//! different members. Centroids are rebuilt on every `--apply`, even when
//! nothing is left to split.

use crate::db::memories::Memories;
use crate::db::Store;
use crate::topic::{self, Parent, SetInput, Status, TopicName, TopicTree, MAX_LABEL_CHARS};
use crate::topic_curate::subtree_ids;
use crate::topic_seed::{cluster_tree, memory_vectors, ClusterNode, SeedParams};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

/// Deepest topic level a split may create, the top level being 1. Deeper
/// than a seed's `max_depth` (3) because the leaves to split sit there.
pub const MAX_DEPTH: usize = 6;

/// One part a leaf splits into.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Part {
    pub topic: String,
    pub parent: String,
    /// Members in this part and below it.
    pub size: usize,
}

/// How one oversized leaf splits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LeafPlan {
    pub topic: String,
    pub members: usize,
    pub parts: Vec<Part>,
    /// Members with no vector: they cannot be placed and stay on the leaf.
    pub without_vector: usize,
    /// Why the leaf was left whole, if it was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unsplit: Option<String>,
}

/// What [`rebalance`] planned or did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Rebalance {
    pub applied: bool,
    pub leaves: Vec<LeafPlan>,
    pub topics_written: usize,
    pub members_moved: usize,
}

/// A planned part with the members it holds directly (leaf parts only).
struct Planned {
    part: Part,
    name: TopicName,
    /// Member ids, empty for an interior part.
    direct: Vec<String>,
}

/// Plan, and with `apply` write, the split of every oversized active leaf.
pub fn rebalance(store: &Store<'_>, apply: bool) -> Result<Rebalance, String> {
    let params = SeedParams::default();
    let tree = topic::tree(store).map_err(|e| e.to_string())?;
    // Any active topic over the limit, not only a leaf: a split that stopped
    // after its first part leaves an interior topic with members still on it.
    let oversized: Vec<_> = tree
        .topics
        .iter()
        .filter(|t| t.status == Status::Active && t.member_count > params.leaf_max)
        .collect();
    let mut out = Rebalance {
        applied: apply,
        ..Rebalance::default()
    };
    if oversized.is_empty() {
        // A stopped run may have moved every member but not rebuilt the
        // centroids; rebuilding is cheap and safe to repeat.
        if apply {
            crate::topic_assign::rebuild(store)?;
        }
        return Ok(out);
    }
    let vectors: HashMap<String, Vec<f32>> = memory_vectors(store)
        .map_err(|e| e.to_string())?
        .into_iter()
        .collect();
    let memories = Memories::new(store);
    let mut taken = HashSet::new();
    for leaf in oversized {
        let below = child_members(&tree, &memories, &leaf.name)?;
        let (settled, ids): (Vec<String>, Vec<String>) = {
            let mut all: Vec<String> = memories
                .linked_ids(&leaf.entity_id)
                .map_err(|e| e.to_string())?
                .into_iter()
                .collect();
            all.sort();
            all.into_iter().partition(|id| below.contains(id))
        };
        // A member already in a part but still on the leaf is a move that
        // stopped between assign and unassign: finish it.
        if apply {
            for id in &settled {
                topic::unassign(store, id, &leaf.name).map_err(|e| format!("{id}: {e}"))?;
            }
        }
        let (placeable, without): (Vec<String>, Vec<String>) =
            ids.iter().cloned().partition(|id| vectors.contains_key(id));
        let points: Vec<Vec<f32>> = placeable.iter().map(|id| vectors[id].clone()).collect();
        let room = MAX_DEPTH.saturating_sub(depth(&tree, &leaf.name));
        let planned = plan_leaf(&tree, &leaf.name, &points, &placeable, room, &mut taken);
        let mut plan = LeafPlan {
            topic: leaf.name.as_str().to_string(),
            members: ids.len(),
            parts: Vec::new(),
            without_vector: without.len(),
            unsplit: None,
        };
        match planned {
            Err(why) => plan.unsplit = Some(why),
            Ok(parts) => {
                plan.parts = parts.iter().map(|p| p.part.clone()).collect();
                if apply {
                    write(store, &leaf.name, &parts, &mut out)?;
                }
            }
        }
        out.leaves.push(plan);
    }
    if apply {
        crate::topic_assign::rebuild(store)?;
    }
    Ok(out)
}

/// Ids of the memories linked to any topic below `name`.
fn child_members(
    tree: &TopicTree,
    memories: &Memories<'_>,
    name: &TopicName,
) -> Result<HashSet<String>, String> {
    let mut all = HashSet::new();
    for child in tree.children(&Parent::Topic(name.clone())) {
        all.extend(subtree_ids(tree, memories, &child.name)?);
    }
    Ok(all)
}

/// Levels from the top down to `name`, the top level being 1.
fn depth(tree: &TopicTree, name: &TopicName) -> usize {
    let mut depth = 1;
    let mut at = tree.get(name);
    while let Some(Parent::Topic(parent)) = at.map(|t| &t.parent) {
        depth += 1;
        at = tree.get(parent);
        if depth > MAX_DEPTH * 2 {
            break;
        }
    }
    depth
}

/// The parts `leaf` splits into, parents before children, or why it cannot.
fn plan_leaf(
    tree: &TopicTree,
    leaf: &TopicName,
    points: &[Vec<f32>],
    ids: &[String],
    room: usize,
    taken: &mut HashSet<String>,
) -> Result<Vec<Planned>, String> {
    if room == 0 {
        return Err(format!("already at the deepest level ({MAX_DEPTH})"));
    }
    let nodes = split_nodes(points, room);
    let tops = nodes.iter().filter(|n| n.depth == 1).count();
    if tops < 2 {
        return Err("members are too alike to split".into());
    }
    let first = tree.children(&Parent::Topic(leaf.clone())).count();
    let mut names: Vec<Option<TopicName>> = vec![None; nodes.len()];
    let mut siblings: HashMap<usize, usize> = HashMap::new();
    let mut out = Vec::new();
    for (i, node) in nodes.iter().enumerate().skip(1) {
        let parent = node.parent.unwrap_or(0);
        let parent_name = names[parent].clone().unwrap_or_else(|| leaf.clone());
        let n = siblings
            .entry(parent)
            .or_insert(if parent == 0 { first } else { 0 });
        let name = next_free(tree, taken, &parent_name, n)?;
        names[i] = Some(name.clone());
        let has_children = nodes.iter().any(|c| c.parent == Some(i));
        out.push(Planned {
            part: Part {
                topic: name.as_str().to_string(),
                parent: parent_name.as_str().to_string(),
                size: node.members.len(),
            },
            name,
            direct: if has_children {
                Vec::new()
            } else {
                node.members.iter().map(|&m| ids[m].clone()).collect()
            },
        });
    }
    Ok(out)
}

/// Cluster `points` into parts of at most the seed's `leaf_max`, at most
/// `room` levels deep. Node 0 is the whole set; the rest are the parts.
fn split_nodes(points: &[Vec<f32>], room: usize) -> Vec<ClusterNode> {
    let params = SeedParams::default();
    let top_k = (points.len() / params.split_per.max(1)).clamp(2, 8);
    cluster_tree(
        points,
        &SeedParams {
            top_k,
            max_depth: room,
            ..params
        },
    )
}

/// `<parent> / part N` for the first free N after `*n`, advancing `*n`.
fn next_free(
    tree: &TopicTree,
    taken: &mut HashSet<String>,
    parent: &TopicName,
    n: &mut usize,
) -> Result<TopicName, String> {
    loop {
        *n += 1;
        let suffix = format!(" / part {n}");
        let base: String = parent
            .label()
            .chars()
            .take(MAX_LABEL_CHARS.saturating_sub(suffix.chars().count()))
            .collect();
        let name = TopicName::parse(&format!("{base}{suffix}")).map_err(|e| e.to_string())?;
        if tree.get(&name).is_none() && taken.insert(name.as_str().to_string()) {
            return Ok(name);
        }
    }
}

/// Create the parts and move each leaf part's members from `leaf` to it.
/// Assign before unassign, so a stopped run loses no membership.
fn write(
    store: &Store<'_>,
    leaf: &TopicName,
    parts: &[Planned],
    out: &mut Rebalance,
) -> Result<(), String> {
    for p in parts {
        let parent = TopicName::parse(&p.part.parent).map_err(|e| e.to_string())?;
        let outcome = topic::set(
            store,
            &SetInput {
                topic: p.name.clone(),
                parent: Some(Parent::Topic(parent)),
                status: Some(Status::Active),
                evidence: Vec::new(),
                because: Some(format!("Split from {} by topics rebalance.", leaf.label())),
                confirmed_by: "human".into(),
            },
        )
        .map_err(|e| format!("topic {}: {e}", p.name))?;
        out.topics_written += usize::from(!outcome.written.is_empty());
        for id in &p.direct {
            topic::assign(store, id, &p.name).map_err(|e| format!("{id}: {e}"))?;
            topic::unassign(store, id, leaf).map_err(|e| format!("{id}: {e}"))?;
            out.members_moved += 1;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::memories::NewMemory;
    use crate::db::vectors::Vectors;
    use crate::db::Database;
    use crate::topic_seed::normalize;
    use std::path::PathBuf;

    /// A fresh directory, removed on drop: centroids live beside the store.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "rmm_topic_rebalance_{}",
                uuid::Uuid::new_v4().simple()
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn on_disk(dir: &TempDir) -> Database {
        Database::open(dir.0.join("memory.db")).unwrap()
    }

    /// A unit vector along `axis`, nudged by `jitter` on the next axis.
    fn v(axis: usize, jitter: f32) -> Vec<f32> {
        let mut out = vec![0.0; 8];
        out[axis] = 1.0;
        out[(axis + 1) % 8] = jitter;
        normalize(out)
    }

    fn topic_name(label: &str) -> TopicName {
        TopicName::parse(label).unwrap()
    }

    fn make_leaf(store: &Store<'_>, label: &str) {
        topic::set(
            store,
            &SetInput {
                topic: topic_name(label),
                parent: Some(Parent::Root),
                status: Some(Status::Active),
                evidence: Vec::new(),
                because: Some("test".into()),
                confirmed_by: "human".into(),
            },
        )
        .unwrap();
    }

    fn member(store: &Store<'_>, label: &str, embedding: Option<&[f32]>) -> String {
        let id = format!("mem_{}", uuid::Uuid::new_v4().simple());
        let mut row = NewMemory::new(id.clone(), "text", &chrono::Utc::now().to_rfc3339());
        row.category = "fact".into();
        Memories::new(store).insert(&row).unwrap();
        if let Some(e) = embedding {
            let bytes: Vec<u8> = e.iter().flat_map(|x| x.to_le_bytes()).collect();
            Vectors::new(store).put(&id, 0, &bytes).unwrap();
        }
        topic::assign(store, &id, &topic_name(label)).unwrap();
        id
    }

    fn direct(store: &Store<'_>, label: &str) -> usize {
        Memories::new(store)
            .linked_ids(&topic_name(label).entity_id())
            .unwrap()
            .len()
    }

    /// Three well separated groups of `each` members in one leaf.
    fn fill(store: &Store<'_>, label: &str, each: usize) {
        for i in 0..each * 3 {
            member(store, label, Some(&v((i % 3) * 2, (i / 3) as f32 * 0.001)));
        }
    }

    #[test]
    fn a_split_keeps_every_part_under_the_limit() {
        let points: Vec<Vec<f32>> = (0..1200)
            .map(|i| v((i % 4) * 2, (i / 4) as f32 * 0.001))
            .collect();
        let nodes = split_nodes(&points, 3);
        let leaves: Vec<&ClusterNode> = (1..nodes.len())
            .filter(|&i| !nodes.iter().any(|c| c.parent == Some(i)))
            .map(|i| &nodes[i])
            .collect();
        assert!(leaves.iter().all(|n| n.members.len() <= 300));
        assert_eq!(leaves.iter().map(|n| n.members.len()).sum::<usize>(), 1200);
    }

    #[test]
    fn dry_run_plans_and_writes_nothing() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        make_leaf(&store, "Big");
        fill(&store, "Big", 150);
        let before = topic::tree(&store).unwrap();

        let plan = rebalance(&store, false).unwrap();
        assert!(!plan.applied);
        assert_eq!(plan.leaves.len(), 1);
        let parts = &plan.leaves[0].parts;
        assert_eq!(parts.len(), 3, "three separated groups");
        assert!(parts.iter().all(|p| p.size == 150));
        assert!(parts[0].topic.starts_with("topic:Big / part "));
        assert_eq!(topic::tree(&store).unwrap(), before);
        assert_eq!(direct(&store, "Big"), 450);
    }

    #[test]
    fn apply_moves_members_to_parts_and_is_a_no_op_when_repeated() {
        let dir = TempDir::new();
        let db = on_disk(&dir);
        let store = db.store();
        make_leaf(&store, "Big");
        fill(&store, "Big", 150);

        let done = rebalance(&store, true).unwrap();
        assert_eq!((done.topics_written, done.members_moved), (3, 450));
        assert_eq!(direct(&store, "Big"), 0, "ancestors are implied");
        let tree = topic::tree(&store).unwrap();
        let kids: Vec<_> = tree
            .children(&Parent::Topic(topic_name("Big")))
            .map(|t| (t.status, t.member_count))
            .collect();
        assert_eq!(kids, vec![(Status::Active, 150); 3]);

        let again = rebalance(&store, true).unwrap();
        assert!(again.leaves.is_empty(), "nothing left over the limit");
        assert_eq!((again.topics_written, again.members_moved), (0, 0));
    }

    #[test]
    fn members_without_a_vector_stay_on_the_leaf() {
        let dir = TempDir::new();
        let db = on_disk(&dir);
        let store = db.store();
        make_leaf(&store, "Big");
        fill(&store, "Big", 110);
        for _ in 0..3 {
            member(&store, "Big", None);
        }
        let done = rebalance(&store, true).unwrap();
        assert_eq!(done.leaves[0].without_vector, 3);
        assert_eq!(direct(&store, "Big"), 3);
        assert_eq!(done.members_moved, 330);
    }

    #[test]
    fn identical_members_are_reported_not_split() {
        let dir = TempDir::new();
        let db = on_disk(&dir);
        let store = db.store();
        make_leaf(&store, "Same");
        for _ in 0..320 {
            member(&store, "Same", Some(&v(0, 0.0)));
        }
        let plan = rebalance(&store, true).unwrap();
        assert!(plan.leaves[0].parts.is_empty());
        assert!(plan.leaves[0].unsplit.as_deref().unwrap().contains("alike"));
        assert_eq!(direct(&store, "Same"), 320);
    }

    #[test]
    fn a_stopped_split_resumes_and_repairs_the_leaf() {
        let dir = TempDir::new();
        let db = on_disk(&dir);
        let store = db.store();
        make_leaf(&store, "Big");
        fill(&store, "Big", 150);
        // A run that stopped after its first part: one part exists with 150
        // members, one of them (the interrupted move) still on the leaf too.
        make_leaf(&store, "Big / part 1");
        topic::set(
            &store,
            &SetInput {
                topic: topic_name("Big / part 1"),
                parent: Some(Parent::Topic(topic_name("Big"))),
                status: Some(Status::Active),
                evidence: Vec::new(),
                because: Some("test".into()),
                confirmed_by: "human".into(),
            },
        )
        .unwrap();
        let on_leaf = Memories::new(&store)
            .linked_ids(&topic_name("Big").entity_id())
            .unwrap();
        let moved: Vec<String> = on_leaf.iter().take(150).cloned().collect();
        for id in &moved {
            topic::assign(&store, id, &topic_name("Big / part 1")).unwrap();
        }
        for id in moved.iter().skip(1) {
            topic::unassign(&store, id, &topic_name("Big")).unwrap();
        }
        assert_eq!(
            direct(&store, "Big"),
            301,
            "300 left plus the half-moved one"
        );

        let done = rebalance(&store, true).unwrap();
        assert_eq!(done.leaves.len(), 1, "the interior topic is picked up");
        assert_eq!(direct(&store, "Big"), 0);
        assert_eq!(direct(&store, "Big / part 1"), 150, "never reused");
        assert!(done.leaves[0]
            .parts
            .iter()
            .all(|p| p.topic != "topic:Big / part 1"));
    }

    #[test]
    fn apply_rebuilds_centroids_even_with_nothing_to_split() {
        let dir = TempDir::new();
        let db = on_disk(&dir);
        let store = db.store();
        make_leaf(&store, "Small");
        fill(&store, "Small", 20);
        assert!(crate::topic_assign::load(&store).unwrap().is_none());
        rebalance(&store, true).unwrap();
        assert!(crate::topic_assign::load(&store).unwrap().is_some());
    }

    #[test]
    fn small_leaves_are_left_alone() {
        let dir = TempDir::new();
        let db = on_disk(&dir);
        let store = db.store();
        make_leaf(&store, "Small");
        fill(&store, "Small", 20);
        assert!(rebalance(&store, true).unwrap().leaves.is_empty());
    }

    #[test]
    fn part_names_fit_the_label_limit_and_skip_taken_ones() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        let long = "L".repeat(MAX_LABEL_CHARS);
        make_leaf(&store, &long);
        make_leaf(&store, "Big / part 1");
        let tree = topic::tree(&store).unwrap();
        let mut taken = HashSet::new();
        let mut n = 0;
        let name = next_free(&tree, &mut taken, &topic_name(&long), &mut n).unwrap();
        assert!(name.label().chars().count() <= MAX_LABEL_CHARS);
        assert!(name.label().ends_with(" / part 1"));
        let mut n = 0;
        let free = next_free(&tree, &mut taken, &topic_name("Big"), &mut n).unwrap();
        assert_eq!(free.label(), "Big / part 2", "part 1 exists");
    }
}
