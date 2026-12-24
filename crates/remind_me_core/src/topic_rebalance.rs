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
//! Every `--apply` writes its plan to `<store>.topics/rebalance-<run>.json`
//! before it changes anything, and deletes it when the split is whole. A run
//! that stops part way leaves the file, and the next run (or `--apply`)
//! finishes exactly that plan first: the members it names move from the
//! topic to their part (assign, then unassign), whatever the topic's size is
//! by then. Memories the plan does not name are never touched, so a link
//! someone made on purpose between a topic and its part survives. Dry-run
//! writes nothing. A planned memory that is in neither the topic nor its part
//! was moved elsewhere (or deleted) since: it is left alone and counted, never
//! put back. Centroids are rebuilt on every `--apply`, even when
//! nothing is left to split.

use crate::db::memories::Memories;
use crate::db::{Store, StoreError};
use crate::topic::{self, Parent, SetInput, Status, TopicName, TopicTree, MAX_LABEL_CHARS};
use crate::topic_curate::subtree_ids;
use crate::topic_seed::{cluster_tree, memory_vectors, snapshot_dir, ClusterNode, SeedParams};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Deepest topic level a split may create, the top level being 1. Deeper
/// than a seed's `max_depth` (3) because the leaves to split sit there.
pub const MAX_DEPTH: usize = 6;

/// Fewest members a part may hold; smaller ones join their nearest sibling
/// (a hive test without it left about 80 parts of 1 to 7 members).
pub const MIN_PART: usize = 25;

/// One part a leaf splits into.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
    /// This is the finish of a split an earlier run started.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub resumed: bool,
}

/// What [`rebalance`] planned or did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Rebalance {
    pub applied: bool,
    pub leaves: Vec<LeafPlan>,
    pub topics_written: usize,
    pub members_moved: usize,
    /// Planned members a person moved elsewhere since the plan was saved:
    /// left where they are, not put back.
    pub members_changed: usize,
}

/// A planned part with the members it holds directly (leaf parts only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Planned {
    part: Part,
    /// Member ids, empty for an interior part.
    direct: Vec<String>,
}

/// One split, as saved before it is applied: the memories it owns.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Plan {
    run: String,
    topic: String,
    parts: Vec<Planned>,
}

impl Plan {
    fn path(&self, dir: &Path) -> PathBuf {
        dir.join(format!("rebalance-{}.json", self.run))
    }

    fn leaf(&self, members: usize, without_vector: usize, resumed: bool) -> LeafPlan {
        LeafPlan {
            topic: self.topic.clone(),
            members,
            parts: self.parts.iter().map(|p| p.part.clone()).collect(),
            without_vector,
            unsplit: None,
            resumed,
        }
    }
}

/// Plans an earlier `--apply` saved and did not finish. Empty when the store
/// has no directory (in memory) or no plan files.
fn pending(store: &Store<'_>) -> Result<Vec<Plan>, String> {
    let Ok(dir) = snapshot_dir(store) else {
        return Ok(Vec::new());
    };
    let entries = match std::fs::read_dir(&dir) {
        Ok(entries) => entries,
        // No directory yet means no plan was ever saved. Any other failure
        // could hide an unfinished split, so it stops the run.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("cannot list {}: {e}", dir.display())),
    };
    let mut plans = Vec::new();
    for entry in entries {
        let path = entry.map_err(|e| e.to_string())?.path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if !(name.starts_with("rebalance-") && name.ends_with(".json")) {
            continue;
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        plans.push(
            serde_json::from_str::<Plan>(&text)
                .map_err(|e| format!("{} is not a rebalance plan: {e}", path.display()))?,
        );
    }
    plans.sort_by(|a, b| a.run.cmp(&b.run));
    Ok(plans)
}

/// Save `plan` atomically (temporary file, then rename).
fn save(store: &Store<'_>, plan: &Plan) -> Result<(), String> {
    let dir = snapshot_dir(store)?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = plan.path(&dir);
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(plan).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, text).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// Plan, and with `apply` write, the split of every oversized active topic,
/// after finishing any split an earlier run left half done.
pub fn rebalance(store: &Store<'_>, apply: bool) -> Result<Rebalance, String> {
    let params = SeedParams::default();
    let mut out = Rebalance {
        applied: apply,
        ..Rebalance::default()
    };
    let unfinished = pending(store)?;
    for plan in &unfinished {
        out.leaves.push(plan.leaf(owned(plan), 0, true));
        if apply {
            execute(store, plan, &mut out)?;
        }
    }
    let tree = topic::tree(store).map_err(|e| e.to_string())?;
    let held: HashSet<&str> = unfinished.iter().map(|p| p.topic.as_str()).collect();
    // Any active topic over the limit, not only a leaf: a topic whose split
    // was cut short can still be one.
    let oversized: Vec<_> = tree
        .topics
        .iter()
        .filter(|t| t.status == Status::Active && t.member_count > params.leaf_max)
        .filter(|t| !held.contains(t.name.as_str()))
        .collect();
    if !oversized.is_empty() {
        let vectors: HashMap<String, Vec<f32>> = memory_vectors(store)
            .map_err(|e| e.to_string())?
            .into_iter()
            .collect();
        let memories = Memories::new(store);
        let mut taken = HashSet::new();
        for leaf in oversized {
            // Members already in a part were placed on purpose: leave them.
            let below = child_members(&tree, &memories, &leaf.name)?;
            let mut ids: Vec<String> = memories
                .linked_ids(&leaf.entity_id)
                .map_err(|e| e.to_string())?
                .into_iter()
                .filter(|id| !below.contains(id))
                .collect();
            ids.sort();
            let (placeable, without): (Vec<String>, Vec<String>) =
                ids.iter().cloned().partition(|id| vectors.contains_key(id));
            let points: Vec<Vec<f32>> = placeable.iter().map(|id| vectors[id].clone()).collect();
            let room = MAX_DEPTH.saturating_sub(depth(&tree, &leaf.name));
            match plan_leaf(&tree, &leaf.name, &points, &placeable, room, &mut taken) {
                Err(why) => out.leaves.push(LeafPlan {
                    topic: leaf.name.as_str().to_string(),
                    members: ids.len(),
                    parts: Vec::new(),
                    without_vector: without.len(),
                    unsplit: Some(why),
                    resumed: false,
                }),
                Ok(parts) => {
                    let plan = Plan {
                        run: uuid::Uuid::new_v4().simple().to_string(),
                        topic: leaf.name.as_str().to_string(),
                        parts,
                    };
                    out.leaves.push(plan.leaf(ids.len(), without.len(), false));
                    if apply {
                        save(store, &plan)?;
                        execute(store, &plan, &mut out)?;
                    }
                }
            }
        }
    }
    if apply {
        crate::topic_assign::rebuild(store)?;
    }
    Ok(out)
}

/// Members a plan moves.
fn owned(plan: &Plan) -> usize {
    plan.parts.iter().map(|p| p.direct.len()).sum()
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
        return Err(format!(
            "members are too alike to split ({})",
            explain(points)
        ));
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
    let (top_k, params) = split_params(points.len(), room);
    cluster_tree(points, &SeedParams { top_k, ..params })
}

/// Top-level cluster count and the parameters a split of `n` points uses.
fn split_params(n: usize, room: usize) -> (usize, SeedParams) {
    let params = SeedParams::default();
    let top_k = (n / params.split_per.max(1)).clamp(2, 8);
    (
        top_k,
        SeedParams {
            top_k,
            max_depth: room,
            min_part: MIN_PART,
            ..params
        },
    )
}

/// Part sizes of the first split, for the "too alike" message.
fn explain(points: &[Vec<f32>]) -> String {
    let (k, params) = split_params(points.len(), 1);
    crate::topic_seed::explain_split(points, k.min(points.len() / 2).max(1), &params)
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

/// Refuse to replay over a part someone has since renamed, retired or moved:
/// setting it active again would undo their curation and double its members.
/// The plan file stays; fix the part or delete the file once it is settled.
fn check_parts(store: &Store<'_>, plan: &Plan) -> Result<(), String> {
    let tree = topic::tree(store).map_err(|e| e.to_string())?;
    for p in &plan.parts {
        let name = TopicName::parse(&p.part.topic).map_err(|e| e.to_string())?;
        let parent = TopicName::parse(&p.part.parent).map_err(|e| e.to_string())?;
        let Some(found) = tree.get(&name) else {
            continue;
        };
        if found.status != Status::Active || found.parent != Parent::Topic(parent) {
            return Err(format!(
                "part {name} of the split of {} was changed after it was planned (retired, \
                 renamed or moved); rebalance stops. Restore it, or delete plan run {} once \
                 the split is settled",
                plan.topic, plan.run
            ));
        }
    }
    Ok(())
}

/// Carry out `plan`, then delete its file. Safe to run again: topics are
/// set, members assigned before they are unassigned, and only the members the
/// plan names are moved off its topic.
fn execute(store: &Store<'_>, plan: &Plan, out: &mut Rebalance) -> Result<(), String> {
    let leaf = TopicName::parse(&plan.topic).map_err(|e| e.to_string())?;
    check_parts(store, plan)?;
    let memories = Memories::new(store);
    let on_leaf = memories
        .linked_ids(&leaf.entity_id())
        .map_err(|e| e.to_string())?;
    for p in &plan.parts {
        let name = TopicName::parse(&p.part.topic).map_err(|e| e.to_string())?;
        let parent = TopicName::parse(&p.part.parent).map_err(|e| e.to_string())?;
        let outcome = topic::set(
            store,
            &SetInput {
                topic: name.clone(),
                parent: Some(Parent::Topic(parent)),
                status: Some(Status::Active),
                evidence: Vec::new(),
                because: Some(format!("Split from {} by topics rebalance.", leaf.label())),
                confirmed_by: "human".into(),
            },
        )
        .map_err(|e| format!("topic {name}: {e}"))?;
        out.topics_written += usize::from(!outcome.written.is_empty());
        let in_part = memories
            .linked_ids(&name.entity_id())
            .map_err(|e| e.to_string())?;
        for id in &p.direct {
            match (on_leaf.contains(id), in_part.contains(id)) {
                // Moved already.
                (false, true) => continue,
                // In neither: deleted, or moved elsewhere on purpose.
                (false, false) => {
                    out.members_changed += 1;
                    continue;
                }
                // Not yet moved.
                (true, false) => match topic::assign(store, id, &name) {
                    Ok(_) => {}
                    // Deleted since the plan was saved: nothing left to move.
                    Err(StoreError::NotFound) => continue,
                    Err(e) => return Err(format!("{id}: {e}")),
                },
                // Assigned, the old link not yet removed.
                (true, true) => {}
            }
            topic::unassign(store, id, &leaf).map_err(|e| format!("{id}: {e}"))?;
            out.members_moved += 1;
        }
    }
    let dir = snapshot_dir(store)?;
    let path = plan.path(&dir);
    std::fs::remove_file(&path).map_err(|e| format!("cannot remove {}: {e}", path.display()))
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
    fn fill(store: &Store<'_>, label: &str, each: usize) -> Vec<Vec<String>> {
        let mut groups = vec![Vec::new(); 3];
        for i in 0..each * 3 {
            let id = member(store, label, Some(&v((i % 3) * 2, (i / 3) as f32 * 0.001)));
            groups[i % 3].push(id);
        }
        groups
    }

    fn child(store: &Store<'_>, label: &str, parent: &str) {
        topic::set(
            store,
            &SetInput {
                topic: topic_name(label),
                parent: Some(Parent::Topic(topic_name(parent))),
                status: Some(Status::Active),
                evidence: Vec::new(),
                because: Some("test".into()),
                confirmed_by: "human".into(),
            },
        )
        .unwrap();
    }

    fn plan_file(store: &Store<'_>, plan: &Plan) -> PathBuf {
        plan.path(&snapshot_dir(store).unwrap())
    }

    /// A saved plan splitting `Big` into one part per group, as the apply
    /// would have written it.
    fn saved_plan(store: &Store<'_>, groups: &[Vec<String>], skip: &[&String]) -> Plan {
        let plan = Plan {
            run: "r1".into(),
            topic: "topic:Big".into(),
            parts: groups
                .iter()
                .enumerate()
                .map(|(i, g)| Planned {
                    part: Part {
                        topic: format!("topic:Big / part {}", i + 1),
                        parent: "topic:Big".into(),
                        size: g.len(),
                    },
                    direct: g.iter().filter(|id| !skip.contains(id)).cloned().collect(),
                })
                .collect(),
        };
        save(store, &plan).unwrap();
        plan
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
    fn a_stopped_split_finishes_even_when_the_parent_is_under_the_limit() {
        let dir = TempDir::new();
        let db = on_disk(&dir);
        let store = db.store();
        make_leaf(&store, "Big");
        let groups = fill(&store, "Big", 150);
        let plan = saved_plan(&store, &groups, &[]);
        // Part 1 done; part 2 half done, its last move cut between assign
        // and unassign; part 3 untouched.
        child(&store, "Big / part 1", "Big");
        for id in &groups[0] {
            topic::assign(&store, id, &topic_name("Big / part 1")).unwrap();
            topic::unassign(&store, id, &topic_name("Big")).unwrap();
        }
        child(&store, "Big / part 2", "Big");
        for (n, id) in groups[1].iter().enumerate() {
            topic::assign(&store, id, &topic_name("Big / part 2")).unwrap();
            if n < 74 {
                topic::unassign(&store, id, &topic_name("Big")).unwrap();
            }
        }
        assert_eq!(direct(&store, "Big"), 76 + 150, "under the limit of 300");

        let done = rebalance(&store, true).unwrap();
        assert!(done.leaves[0].resumed);
        assert_eq!(done.leaves.len(), 1, "no new split invented");
        assert_eq!(direct(&store, "Big"), 0);
        let sizes: Vec<usize> = (1..=3)
            .map(|n| direct(&store, &format!("Big / part {n}")))
            .collect();
        assert_eq!(sizes, [150, 150, 150]);
        assert!(!plan_file(&store, &plan).exists(), "plan is finished");
        assert_eq!(rebalance(&store, true).unwrap().leaves.len(), 0);
    }

    #[test]
    fn a_resumed_split_leaves_memories_the_plan_does_not_own() {
        let dir = TempDir::new();
        let db = on_disk(&dir);
        let store = db.store();
        make_leaf(&store, "Big");
        let groups = fill(&store, "Big", 150);
        let kept = groups[0][0].clone();
        saved_plan(&store, &groups, &[&kept]);
        // Linked to the topic and to a part on purpose, not in the plan.
        child(&store, "Big / part 1", "Big");
        topic::assign(&store, &kept, &topic_name("Big / part 1")).unwrap();

        rebalance(&store, true).unwrap();
        let on_big = Memories::new(&store)
            .linked_ids(&topic_name("Big").entity_id())
            .unwrap();
        assert_eq!(on_big, HashSet::from([kept]), "only the unowned link stays");
    }

    #[test]
    fn a_fresh_split_keeps_members_already_placed_in_a_part() {
        let dir = TempDir::new();
        let db = on_disk(&dir);
        let store = db.store();
        make_leaf(&store, "Big");
        let groups = fill(&store, "Big", 150);
        child(&store, "Keep", "Big");
        topic::assign(&store, &groups[0][0], &topic_name("Keep")).unwrap();

        rebalance(&store, true).unwrap();
        assert_eq!(
            direct(&store, "Big"),
            1,
            "the placed member keeps both links"
        );
        assert_eq!(direct(&store, "Keep"), 1);
    }

    #[test]
    fn replay_skips_deleted_members_and_refuses_edited_parts() {
        let dir = TempDir::new();
        let db = on_disk(&dir);
        let store = db.store();
        make_leaf(&store, "Big");
        let groups = fill(&store, "Big", 150);
        let plan = saved_plan(&store, &groups, &[]);
        // One planned memory is deleted before the retry.
        Memories::new(&store)
            .delete_live(&groups[0][0], None)
            .unwrap();
        // A person retired part 2 after the first run created it.
        child(&store, "Big / part 2", "Big");
        topic::set(
            &store,
            &SetInput {
                topic: topic_name("Big / part 2"),
                parent: None,
                status: Some(Status::Retired),
                evidence: Vec::new(),
                because: Some("curated".into()),
                confirmed_by: "human".into(),
            },
        )
        .unwrap();
        let err = rebalance(&store, true).unwrap_err();
        assert!(err.contains("Big / part 2"), "{err}");
        assert!(plan_file(&store, &plan).exists(), "plan kept");
        assert_eq!(direct(&store, "Big"), 450, "nothing moved");

        topic::set(
            &store,
            &SetInput {
                topic: topic_name("Big / part 2"),
                parent: None,
                status: Some(Status::Active),
                evidence: Vec::new(),
                because: Some("restored".into()),
                confirmed_by: "human".into(),
            },
        )
        .unwrap();
        rebalance(&store, true).unwrap();
        assert!(
            !plan_file(&store, &plan).exists(),
            "finished past the deleted memory"
        );
        assert_eq!(direct(&store, "Big / part 1"), 149);
    }

    #[test]
    fn replay_does_not_put_back_a_member_moved_elsewhere() {
        let dir = TempDir::new();
        let db = on_disk(&dir);
        let store = db.store();
        make_leaf(&store, "Big");
        make_leaf(&store, "Elsewhere");
        let groups = fill(&store, "Big", 150);
        saved_plan(&store, &groups, &[]);
        let moved = groups[0][0].clone();
        topic::assign(&store, &moved, &topic_name("Elsewhere")).unwrap();
        topic::unassign(&store, &moved, &topic_name("Big")).unwrap();

        let done = rebalance(&store, true).unwrap();
        assert_eq!(done.members_changed, 1);
        assert_eq!(direct(&store, "Big / part 1"), 149);
        assert_eq!(
            Memories::new(&store)
                .linked_ids(&topic_name("Elsewhere").entity_id())
                .unwrap(),
            HashSet::from([moved]),
            "stays where the person put it, and only there"
        );
    }

    #[test]
    #[cfg(unix)]
    fn an_unreadable_plan_directory_stops_the_run() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let db = on_disk(&dir);
        let store = db.store();
        make_leaf(&store, "Big");
        let groups = fill(&store, "Big", 150);
        saved_plan(&store, &groups, &[]);
        let plans = snapshot_dir(&store).unwrap();
        std::fs::set_permissions(&plans, std::fs::Permissions::from_mode(0o300)).unwrap();
        let result = rebalance(&store, true);
        std::fs::set_permissions(&plans, std::fs::Permissions::from_mode(0o700)).unwrap();
        if std::fs::read_dir(&plans).is_ok() && result.is_ok() {
            // Running as a user that ignores permissions (root): nothing to check.
            return;
        }
        assert!(result.unwrap_err().contains("cannot list"));
        assert_eq!(direct(&store, "Big"), 450);
    }

    #[test]
    fn dry_run_reports_a_pending_split_and_changes_nothing() {
        let dir = TempDir::new();
        let db = on_disk(&dir);
        let store = db.store();
        make_leaf(&store, "Big");
        let groups = fill(&store, "Big", 150);
        let plan = saved_plan(&store, &groups, &[]);
        let before = topic::tree(&store).unwrap();

        let shown = rebalance(&store, false).unwrap();
        assert!(shown.leaves[0].resumed);
        assert_eq!(shown.leaves[0].parts.len(), 3);
        assert_eq!(topic::tree(&store).unwrap(), before);
        assert_eq!(direct(&store, "Big"), 450);
        assert!(plan_file(&store, &plan).exists());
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
    /// Three tight groups of `each`, plus a few stray points along other axes.
    fn groups_with_strays(each: usize, strays: usize) -> Vec<Vec<f32>> {
        let mut points: Vec<Vec<f32>> = (0..each * 3)
            .map(|i| v((i % 3) * 2, (i / 3) as f32 * 0.001))
            .collect();
        // Opposite to every group, so farthest-first seeding reaches them first.
        points.extend((0..strays).map(|i| {
            let mut out = vec![-1.0; 8];
            out[6 + i % 2] = 0.2 + i as f32 * 0.05;
            normalize(out)
        }));
        points
    }

    #[test]
    fn strays_do_not_become_parts_of_their_own() {
        let points = groups_with_strays(150, 7);
        let plain = cluster_tree(
            &points,
            &SeedParams {
                top_k: 3,
                max_depth: 2,
                ..SeedParams::default()
            },
        );
        assert!(
            plain.iter().skip(1).any(|n| n.members.len() < MIN_PART),
            "the plain split peels strays off as tiny parts (this is what the fix is for)"
        );
        let nodes = split_nodes(&points, 3);
        assert!(nodes.len() > 1, "it still splits");
        for node in nodes.iter().skip(1) {
            assert!(
                node.members.len() >= MIN_PART,
                "a part of {} members",
                node.members.len()
            );
        }
        let leaves: Vec<_> = nodes
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(i, _)| !nodes.iter().any(|c| c.parent == Some(*i)))
            .collect();
        let placed: usize = leaves.iter().map(|(_, n)| n.members.len()).sum();
        assert_eq!(
            placed,
            points.len(),
            "every member lands in exactly one leaf"
        );
        assert!(leaves.iter().all(|(_, n)| n.members.len() <= 300));
    }
    /// A unit vector from its two coordinates.
    fn xy(x: f32, y: f32) -> Vec<f32> {
        normalize(vec![x, y])
    }

    fn copies(n: usize, x: f32, y: f32) -> Vec<Vec<f32>> {
        (0..n).map(|_| xy(x, y)).collect()
    }

    /// Part sizes of a one-level split, ascending, and whether every member
    /// lands in exactly one part.
    fn one_level(points: &[Vec<f32>]) -> (Vec<usize>, bool) {
        let nodes = split_nodes(points, 1);
        let mut sizes: Vec<usize> = nodes.iter().skip(1).map(|n| n.members.len()).collect();
        sizes.sort_unstable();
        let mut all: Vec<usize> = nodes
            .iter()
            .skip(1)
            .flat_map(|n| n.members.iter().copied())
            .collect();
        all.sort_unstable();
        (sizes, all == (0..points.len()).collect::<Vec<_>>())
    }

    #[test]
    fn a_small_real_group_is_still_split_off() {
        // 60 of 310 is under a quarter: seeding only from typical members would
        // never see it and leave one part of 310.
        let mut points = copies(250, 1.0, 0.0);
        points.extend(copies(60, 0.0, 1.0));
        assert_eq!(one_level(&points), (vec![60, 250], true));
    }

    #[test]
    fn the_better_seeding_wins_when_the_typical_one_leaves_a_big_part() {
        // Typical-only seeds find two groups and leave 280 and 350; all-member
        // seeds give 280, 250 and 100.
        let mut points = copies(280, 1.0, 0.0);
        points.extend(copies(250, 0.0, 1.0));
        points.extend(copies(100, -1.0, 0.0));
        assert_eq!(one_level(&points), (vec![100, 250, 280], true));
    }
    #[test]
    fn a_stalled_split_says_what_each_seeding_gave() {
        // One dense group and a handful of strays: every split folds back to one.
        let mut points = copies(300, 1.0, 0.0);
        points.extend(copies(8, 0.0, 1.0));
        let nodes = split_nodes(&points, 1);
        assert_eq!(nodes.iter().filter(|n| n.depth == 1).count(), 1);
        let why = explain(&points);
        assert!(why.starts_with("k=2: typical "), "{why}");
        assert!(why.contains("all "), "{why}");
        assert!(why.contains(" -> 308"), "folded to one part of 308: {why}");
    }
    #[test]
    fn a_stalled_split_is_retried_with_more_parts() {
        // Two parts seed on the big group and the small group of 10, which
        // folds back; four parts reach the two groups of 30 as well.
        let unit = |axis: usize| (0..4).map(|i| f32::from(i == axis)).collect::<Vec<_>>();
        let mut points = Vec::new();
        for (axis, n) in [(0, 200), (1, 10), (2, 30), (3, 30)] {
            points.extend((0..n).map(|_| unit(axis)));
        }
        let (sizes, whole) = one_level(&points);
        assert!(whole, "every member lands in one part");
        assert!(sizes.len() >= 2, "retry splits it: {sizes:?}");
        assert!(sizes.iter().all(|&n| n >= MIN_PART), "{sizes:?}");
        let why = explain(&points);
        assert!(why.contains(" | k=4: "), "{why}");
    }
}
