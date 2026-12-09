//! Copy and compare the core of a store between backends (R4, card #1756).
//!
//! Cluster (a) of the transfer plan: memories, chunk vectors and the
//! embedding identity, entities, their links and relations, and references,
//! moved from one [`Store`] to another through the ports, as the R3 loader
//! did. It never writes the source, refuses a target that already holds
//! memories, and [`parity`] compares both sides row by row, so a copy is
//! trusted only after a check that reads the source and the target alike.
//!
//! Rows are written verbatim: they were judged where they were first
//! written, and the quarantine rule applied again would re-hold a released
//! capture and replace its release record.
//! A row the ports cannot carry unchanged (stored tags or metadata that are
//! not valid JSON) is refused before the first write, never repaired.
//!
//! The ports have no enumerate-all for chunks and relations, so this reads
//! them through [`crate::testing`]'s raw rows, which both backends
//! implement. Clusters (b) to (d) get their own transfer port; this one
//! stays small until then.

use crate::db::derived::Origin;
use crate::db::entities::{Entities, RelationRow};
use crate::db::memories::{Memories, NewMemory};
use crate::db::references::{NewReference, References};
use crate::db::transfer::{Group, Transfer};
use crate::db::vectors::Vectors;
use crate::db::{Result, Store, StoreError};
use crate::models::Memory;
use crate::testing::{self, Table, MEMORY_COLUMNS};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap};

/// Memories read from the source per batch.
const BATCH: usize = 500;

/// What a copy moved, by kind.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Copied {
    pub memories: usize,
    pub vectors: usize,
    pub entities: usize,
    pub links: usize,
    pub relations: usize,
    pub references: usize,
    /// Rows of the groups moved through the transfer port.
    pub groups: usize,
}

/// Copy the core rows of `source` into `target`, which must be a fresh store:
/// no memory, chunk, entity, link, relation, reference or embedding identity.
/// Checked before the first write.
///
/// # Errors
///
/// [`StoreError::Invalid`] when `target` already holds any copy-owned row
/// (nothing is written), or a row a port refuses; the first error stops the copy and
/// leaves what was written, which a fresh target makes harmless.
pub fn copy(source: &Store<'_>, target: &Store<'_>) -> Result<Copied> {
    refuse_unless_fresh(target)?;
    let mut done = Copied::default();
    let ids = testing::memory_ids(source)?;
    refuse_uncarriable(source, &ids)?;
    // The embedding identity is stamped with the source's newest write.
    let mut newest = String::new();
    for batch in ids.chunks(BATCH) {
        for memory in Memories::new(source).get_many(batch)? {
            newest = newest.max(memory.updated_at.clone());
            // A NULL `accessed_at` reads back as `created_at`; keep it NULL.
            let never_accessed = testing::memory_column(source, &memory.id, "accessed_at")?
                .is_none_or(|v| v.is_null());
            let mut new = row(memory);
            if never_accessed {
                new.accessed_at = None;
            }
            let id = new.id.clone();
            Memories::new(target).insert_verbatim(&new)?;
            // The row must read back as stored, or the copy has failed.
            if !same_stored(source, target, &id)? {
                return Err(StoreError::Invalid(format!(
                    "memory {id} did not copy unchanged; discard the target"
                )));
            }
            done.memories += 1;
        }
    }
    // One chunk at a time: as JSON each vector is large (#1618).
    testing::each_stored_row(source, Table::VecChunks, |chunk| {
        put_chunk(target, &chunk)?;
        done.vectors += 1;
        Ok(())
    })?;
    for (key, value) in Vectors::new(source).meta()? {
        Vectors::new(target).set_meta(&key, &value, &newest)?;
    }
    copy_graph(source, target, &mut done)?;
    // Every stored reference, whether or not its memory still exists or its
    // kind is one this build writes: neither backend enforces either.
    copy_groups(source, target, &mut done)?;
    testing::each_stored_row(source, Table::MemoryReferences, |r| {
        References::new(target).insert(&NewReference {
            id: str_of(&r, "id").to_string(),
            memory_id: str_of(&r, "memory_id").to_string(),
            kind: str_of(&r, "kind").to_string(),
            value: str_of(&r, "value").to_string(),
            label: r["label"].as_str().map(String::from),
            created_at: str_of(&r, "created_at").to_string(),
        })?;
        done.references += 1;
        Ok(())
    })?;
    Ok(done)
}

/// Refuse a target that holds anything the copy writes, before it writes.
fn refuse_unless_fresh(target: &Store<'_>) -> Result<()> {
    let mut held = Vec::new();
    if !testing::memory_ids(target)?.is_empty() {
        held.push("memories".to_string());
    }
    for table in [
        Table::VecChunks,
        Table::Entities,
        Table::MemoryEntities,
        Table::EntityRelations,
        Table::MemoryReferences,
    ] {
        if testing::count(target, table)? > 0 {
            held.push(format!("{table:?}"));
        }
    }
    if !Vectors::new(target).meta()?.is_empty() {
        held.push("embedding identity".to_string());
    }
    for group in Group::ALL {
        let mut any = false;
        Transfer::new(target).export_rows(group, &mut |_| {
            any = true;
            Ok(())
        })?;
        if any {
            held.push(format!("{group:?}"));
        }
    }
    if held.is_empty() {
        return Ok(());
    }
    Err(StoreError::Invalid(format!(
        "the copy target is not fresh: it already holds {}; copy only fills an empty store",
        held.join(", ")
    )))
}

/// Whether `text` is exactly what writing its parsed value back produces,
/// so the hydrate-and-store path keeps it byte for byte.
fn canonical<T: serde::de::DeserializeOwned + serde::Serialize>(text: &str) -> bool {
    serde_json::from_str::<T>(text)
        .and_then(|v| serde_json::to_string(&v))
        .is_ok_and(|again| again == text)
}

/// Whether memory `id` holds the same value in every stored column on both
/// sides.
fn same_stored(a: &Store<'_>, b: &Store<'_>, id: &str) -> Result<bool> {
    for column in MEMORY_COLUMNS {
        if testing::memory_column(a, id, column)? != testing::memory_column(b, id, column)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Refuse, before the first write, a memory whose stored `tags` or
/// `metadata` the port cannot carry byte for byte: writing it would repair
/// it silently, and a copy must preserve a row or refuse it.
fn refuse_uncarriable(source: &Store<'_>, ids: &[String]) -> Result<()> {
    for id in ids {
        for (column, valid) in [
            ("tags", canonical::<Vec<String>> as fn(&str) -> bool),
            ("metadata", canonical::<Value>),
        ] {
            let stored = testing::memory_column(source, id, column)?;
            if !stored.as_ref().and_then(Value::as_str).is_some_and(valid) {
                return Err(StoreError::Invalid(format!(
                    "memory {id} has stored {column} the copy cannot carry unchanged; nothing was written"
                )));
            }
        }
    }
    Ok(())
}

/// Move every transfer-port group, verbatim.
fn copy_groups(source: &Store<'_>, target: &Store<'_>, done: &mut Copied) -> Result<()> {
    let to = Transfer::new(target);
    for group in Group::ALL {
        Transfer::new(source).export_rows(group, &mut |row| {
            to.import_row(group, &row)?;
            done.groups += 1;
            Ok(())
        })?;
    }
    Ok(())
}

/// Rows of `group` as sorted hashes of their stored columns.
fn group_hashes(store: &Store<'_>, group: Group) -> Result<Vec<String>> {
    let mut hashes = Vec::new();
    Transfer::new(store).export_rows(group, &mut |row| {
        let sorted: BTreeMap<&String, &Value> = row.iter().collect();
        hashes.push(sha256::digest(serde_json::json!(sorted).to_string()));
        Ok(())
    })?;
    hashes.sort();
    Ok(hashes)
}

fn copy_graph(source: &Store<'_>, target: &Store<'_>, done: &mut Copied) -> Result<()> {
    let (from, to) = (Entities::new(source), Entities::new(target));
    let nodes: HashMap<String, Option<String>> = testing::stored_rows(source, Table::Entities)?
        .into_iter()
        .map(|r| {
            (
                str_of(&r, "id").to_string(),
                r["node_id"].as_str().map(String::from),
            )
        })
        .collect();
    for entity in from.all_oldest_first()? {
        let node = nodes.get(&entity.id).cloned().flatten();
        to.insert(&entity, node.as_deref())?;
        done.entities += 1;
    }
    for (memory, entity, created_at) in from.links_oldest_first()? {
        to.link(&memory, &entity, &created_at, Origin::Sync)?;
        done.links += 1;
    }
    for r in testing::stored_rows(source, Table::EntityRelations)? {
        let row = RelationRow {
            id: str_of(&r, "id"),
            subject_entity_id: str_of(&r, "subject_entity_id"),
            relation: str_of(&r, "relation"),
            object_entity_id: str_of(&r, "object_entity_id"),
            created_at: str_of(&r, "created_at"),
            updated_at: str_of(&r, "updated_at"),
            node_id: r["node_id"].as_str(),
        };
        to.insert_relation_or_ignore(&row, Origin::Sync)?;
        done.relations += 1;
    }
    Ok(())
}

/// Where two stores differ, by kind; empty when they match.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Differences(pub Vec<String>);

/// Compare the core rows of `source` and `target`: memory ids and every
/// memory column, each chunk, entity, link and relation row, every
/// reference, and the embedding identity.
///
/// # Errors
///
/// A port's error while reading either side.
pub fn parity(source: &Store<'_>, target: &Store<'_>) -> Result<Differences> {
    let mut differ = Vec::new();
    let ids = testing::memory_ids(source)?;
    if testing::memory_ids(target)? != ids {
        differ.push("memory ids".to_string());
    }
    // Stored columns, not the hydrated `Memory`: reading fills a NULL
    // `accessed_at` and repairs malformed metadata or tags, which would hide
    // exactly the loss this check exists to find.
    let mut changed = 0;
    for id in &ids {
        if !same_stored(source, target, id)? {
            changed += 1;
        }
    }
    if changed > 0 {
        differ.push(format!("{changed} memories"));
    }
    for table in [
        Table::Entities,
        Table::MemoryEntities,
        Table::EntityRelations,
        Table::VecChunks,
        Table::MemoryReferences,
    ] {
        if stored_hashes(source, table)? != stored_hashes(target, table)? {
            differ.push(format!("{table:?} rows"));
        }
    }
    for group in Group::ALL {
        if group_hashes(source, group)? != group_hashes(target, group)? {
            differ.push(format!("{group:?} rows"));
        }
    }
    if Vectors::new(source).meta()? != Vectors::new(target).meta()? {
        differ.push("embedding identity".into());
    }
    Ok(Differences(differ))
}

fn stored_hashes(store: &Store<'_>, table: Table) -> Result<Vec<String>> {
    let mut hashes = Vec::new();
    testing::each_stored_row(store, table, |row| {
        let sorted: BTreeMap<&String, &Value> = row.iter().collect();
        hashes.push(sha256::digest(serde_json::json!(sorted).to_string()));
        Ok(())
    })?;
    hashes.sort();
    Ok(hashes)
}

fn put_chunk(target: &Store<'_>, chunk: &Map<String, Value>) -> Result<()> {
    let ix = chunk["chunk_ix"]
        .as_u64()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| StoreError::Invalid("stored chunk has no chunk_ix".into()))?;
    let bytes = chunk
        .get("embedding")
        .and_then(Value::as_array)
        .ok_or_else(|| StoreError::Invalid("stored chunk has no embedding".into()))?
        .iter()
        .map(|b| b.as_u64().and_then(|b| u8::try_from(b).ok()))
        .collect::<Option<Vec<u8>>>()
        .ok_or_else(|| StoreError::Invalid("embedding byte out of range".into()))?;
    Vectors::new(target).put(str_of(chunk, "memory_id"), ix, &bytes)
}

fn str_of<'r>(row: &'r Map<String, Value>, column: &str) -> &'r str {
    row.get(column).and_then(Value::as_str).unwrap_or("")
}

/// A read memory as the row a writer supplies: every column kept.
fn row(m: Memory) -> NewMemory {
    let defaults = NewMemory::new(m.id.clone(), String::new(), &m.created_at);
    NewMemory {
        id: m.id,
        content: m.content,
        category: m.category,
        tags: m.tags,
        source: m.source,
        metadata: m.metadata,
        created_at: m.created_at,
        updated_at: m.updated_at,
        capture_id: m.capture_id,
        subject: m.subject,
        predicate: m.predicate,
        object: m.object,
        superseded_by: m.superseded_by,
        decay_rate: m.decay_rate,
        vitality: m.vitality,
        base_weight: m.base_weight,
        access_count: m.access_count,
        accessed_at: Some(m.accessed_at),
        doc_id: m.doc_id,
        chunk_index: m.chunk_index,
        remind_at: m.remind_at,
        sensitive: m.sensitive,
        memory_type: m.memory_type.unwrap_or(defaults.memory_type),
        status: m.status.unwrap_or(defaults.status),
        node_id: m.node_id,
        client: m.client.unwrap_or(defaults.client),
        source_capture_id: m.source_capture_id,
        deleted_at: m.deleted_at,
        project: m.project,
        session_id: m.session_id,
        git_remote: m.git_remote,
        git_branch: m.git_branch,
        git_sha: m.git_sha,
        cwd: m.cwd,
        valid_from: m.valid_from,
        valid_until: m.valid_until,
        confidence: m.confidence,
        verified_at: m.verified_at,
        outcome: m.outcome,
        written_by: m.written_by,
        capture_method: m.capture_method,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::engine::EngineTables;
    use crate::db::sqlite::SqliteTables;
    use crate::db::{queries, Database};
    use crate::entity::{link_memory_entity, upsert_entity, upsert_entity_relation};
    use crate::models::{EntityInput, MemoryAddInput};

    fn engine() -> Database {
        Database::open_backend(Box::new(EngineTables::open_temporary().unwrap()), None).unwrap()
    }

    fn sqlite() -> Database {
        Database::open_backend(Box::new(SqliteTables::open_in_memory().unwrap()), None).unwrap()
    }

    fn entity(store: &Store<'_>, name: &str) -> String {
        let input = EntityInput {
            name: name.into(),
            kind: Some("project".into()),
            aliases: vec![format!("{name}-alias")],
        };
        upsert_entity(store, &input).unwrap().id
    }

    /// A store with memories, vectors, an embedding identity, entities, a
    /// link, a relation and a reference.
    fn seeded(db: &Database) -> Vec<String> {
        let store = db.store();
        let mut ids = Vec::new();
        for text in ["alpha decision", "beta fact", "gamma note"] {
            let input = MemoryAddInput {
                content: text.into(),
                ..Default::default()
            };
            let id = queries::add_memory(&store, input).unwrap().id;
            Vectors::new(&store).put(&id, 0, &[1, 2, 3, 4]).unwrap();
            ids.push(id);
        }
        Vectors::new(&store)
            .set_meta("model", "test-model", "2026-12-08T00:00:00+00:00")
            .unwrap();
        let (a, b) = (entity(&store, "rusty"), entity(&store, "mill"));
        link_memory_entity(&store, &ids[0], &a).unwrap();
        upsert_entity_relation(&store, &a, "part of", &b).unwrap();
        References::new(&store)
            .insert(&NewReference::new(
                ids[1].clone(),
                "url",
                "https://example.test/x",
                "2026-12-08T00:00:00+00:00",
            ))
            .unwrap();
        let rows = serde_json::json!([
            ["Feedback", {"id": "f1", "memory_id": ids[0], "query": "q", "query_tokens": "q",
                "signal": "helpful", "magnitude": 1.0, "created_at": "2026-12-08T00:00:00+00:00"}],
            ["Promotions", {"promoted_id": ids[1], "source_id": ids[0], "rung": "fact",
                "promoted_at": "2026-12-08T00:00:00+00:00"}],
            ["History", {"id": 7, "memory_id": ids[2], "content": "old", "category": "note",
                "tags": "[]", "metadata": "{}", "sensitive": null,
                "edited_at": "2026-12-07T00:00:00+00:00", "revision_reason": null,
                "project": null, "project_known": 1}],
            ["Associations", {"memory_id_a": ids[0], "memory_id_b": ids[1], "weight": 3,
                "updated_at": "2026-12-08T00:00:00+00:00"}],
        ]);
        for (group, row) in rows.as_array().unwrap().iter().map(|p| (&p[0], &p[1])) {
            let group = match group.as_str().unwrap() {
                "Feedback" => Group::Feedback,
                "Promotions" => Group::Promotions,
                "History" => Group::History,
                _ => Group::Associations,
            };
            Transfer::new(&store)
                .import_row(group, row.as_object().unwrap())
                .unwrap();
        }
        ids
    }

    #[test]
    fn a_copy_between_backends_matches_row_for_row_in_both_directions() {
        let (source, middle, back) = (engine(), sqlite(), engine());
        let ids = seeded(&source);

        let done = copy(&source.store(), &middle.store()).unwrap();
        assert_eq!(
            done.memories,
            testing::memory_ids(&source.store()).unwrap().len()
        );
        assert_eq!(done.vectors, ids.len());
        assert_eq!(done.references, 1);
        assert_eq!(done.groups, 4);
        assert_eq!(
            parity(&source.store(), &middle.store()).unwrap(),
            Differences::default()
        );

        copy(&middle.store(), &back.store()).unwrap();
        assert_eq!(
            parity(&source.store(), &back.store()).unwrap(),
            Differences::default()
        );
    }

    #[test]
    fn a_target_that_holds_memories_is_refused_untouched() {
        let (source, target) = (engine(), sqlite());
        seeded(&source);
        seeded(&target);
        let before = testing::memory_ids(&target.store()).unwrap();
        let err = copy(&source.store(), &target.store())
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("not fresh") && err.contains("memories"),
            "{err}"
        );
        assert_eq!(testing::memory_ids(&target.store()).unwrap(), before);
    }

    #[test]
    fn parity_names_what_differs_after_a_change_on_one_side() {
        let (source, target) = (engine(), sqlite());
        let ids = seeded(&source);
        copy(&source.store(), &target.store()).unwrap();

        Vectors::new(&target.store())
            .put(&ids[2], 0, &[9, 9, 9, 9])
            .unwrap();
        References::new(&target.store())
            .insert(&NewReference::new(
                ids[0].clone(),
                "url",
                "https://example.test/y",
                "2026-12-08T00:00:00+00:00",
            ))
            .unwrap();
        Vectors::new(&target.store())
            .set_meta("model", "other", "2026-12-08T00:00:00+00:00")
            .unwrap();

        let differs = parity(&source.store(), &target.store()).unwrap().0;
        for want in [
            "VecChunks rows",
            "MemoryReferences rows",
            "embedding identity",
        ] {
            assert!(differs.iter().any(|d| d == want), "{want} in {differs:?}");
        }
    }

    /// A target with no memories but copy-owned rows is refused before the
    /// first write, and every one of its rows is left as it was.
    #[test]
    fn graph_rows_or_an_embedding_identity_alone_make_a_target_not_fresh() {
        let source = engine();
        seeded(&source);

        let with_graph = sqlite();
        let id = entity(&with_graph.store(), "stray");
        let with_group = sqlite();
        Transfer::new(&with_group.store())
            .import_row(
                Group::Promotions,
                serde_json::json!({"promoted_id": "p", "source_id": "s", "rung": "fact",
                    "promoted_at": "2026-12-08T00:00:00+00:00"})
                .as_object()
                .unwrap(),
            )
            .unwrap();
        let with_meta = sqlite();
        Vectors::new(&with_meta.store())
            .set_meta("model", "stray", "2026-12-08T00:00:00+00:00")
            .unwrap();

        for (target, held) in [
            (&with_graph, "Entities"),
            (&with_group, "Promotions"),
            (&with_meta, "embedding identity"),
        ] {
            let err = copy(&source.store(), &target.store())
                .unwrap_err()
                .to_string();
            assert!(err.contains("not fresh") && err.contains(held), "{err}");
            assert!(testing::memory_ids(&target.store()).unwrap().is_empty());
            assert_eq!(
                testing::count(&target.store(), Table::VecChunks).unwrap(),
                0
            );
        }
        assert_eq!(
            testing::count(&with_graph.store(), Table::Entities).unwrap(),
            1
        );
        assert!(Entities::new(&with_graph.store()).exists(&id).unwrap());
        assert_eq!(
            Vectors::new(&with_meta.store()).meta().unwrap(),
            [("model".to_string(), "stray".to_string())]
        );
    }

    /// Stored shapes the request-facing `Memory` would repair or drop: a NULL
    /// `accessed_at`, a reference whose memory is gone, and a reference of a
    /// kind this build does not write. The first two must copy exactly; a
    /// malformed column the port cannot carry is refused before any write.
    #[test]
    fn stored_shapes_the_hydrated_memory_would_hide_are_kept_or_refused() {
        for (source, target) in [(engine(), sqlite()), (sqlite(), engine())] {
            let ids = seeded(&source);
            testing::set_memory_column(&source.store(), &ids[0], "accessed_at", Value::Null)
                .unwrap();
            let stray = |id: &str, memory: &str, kind: &str| NewReference {
                id: id.into(),
                memory_id: memory.into(),
                kind: kind.into(),
                value: "v".into(),
                label: None,
                created_at: "2026-12-08T00:00:00+00:00".into(),
            };
            References::new(&source.store())
                .insert(&stray("ref_orphan", "mem_gone", "url"))
                .unwrap();
            References::new(&source.store())
                .insert(&stray("ref_odd", &ids[1], "bookmark"))
                .unwrap();

            let done = copy(&source.store(), &target.store()).unwrap();
            assert_eq!(done.references, 3);
            assert_eq!(
                testing::memory_column(&target.store(), &ids[0], "accessed_at").unwrap(),
                Some(Value::Null)
            );
            assert_eq!(
                parity(&source.store(), &target.store()).unwrap(),
                Differences::default()
            );

            // A target holding only an unusual reference is not fresh.
            let lone = engine();
            References::new(&lone.store())
                .insert(&stray("ref_lone", "mem_gone", "bookmark"))
                .unwrap();
            let err = copy(&source.store(), &lone.store())
                .unwrap_err()
                .to_string();
            assert!(
                err.contains("not fresh") && err.contains("MemoryReferences"),
                "{err}"
            );

            // Stored tags or metadata the port cannot carry: refused before
            // any write, in both directions, never copied repaired.
            for (column, bad) in [
                ("metadata", "{broken"),
                ("tags", "not a list"),
                ("tags", "[ \"spaced\" ]"),
                ("metadata", "{ \"k\" : 1 }"),
            ] {
                let before = testing::memory_column(&source.store(), &ids[2], column).unwrap();
                testing::set_memory_column(&source.store(), &ids[2], column, Value::from(bad))
                    .unwrap();
                for fresh in [engine(), sqlite()] {
                    let err = copy(&source.store(), &fresh.store())
                        .unwrap_err()
                        .to_string();
                    assert!(
                        err.contains("cannot carry") && err.contains(column),
                        "{err}"
                    );
                    assert!(testing::memory_ids(&fresh.store()).unwrap().is_empty());
                }
                testing::set_memory_column(&source.store(), &ids[2], column, before.unwrap())
                    .unwrap();
            }
        }
    }

    /// A reference whose fields move across a `|` boundary is a different
    /// record: a joined string would have called it equal.
    #[test]
    fn parity_checks_reference_field_boundaries() {
        let (source, target) = (engine(), sqlite());
        let ids = seeded(&source);
        copy(&source.store(), &target.store()).unwrap();

        let held = References::new(&target.store())
            .for_memory(&ids[1])
            .unwrap();
        assert_eq!(held.len(), 1);
        let r = &held[0];
        assert_eq!(
            (r.kind.as_str(), r.value.as_str()),
            ("url", "https://example.test/x")
        );
        References::new(&target.store())
            .delete_for_memory(&ids[1])
            .unwrap();
        References::new(&target.store())
            .insert(&NewReference {
                id: r.id.clone(),
                memory_id: r.memory_id.clone(),
                kind: "url|https://example.test".into(),
                value: "x".into(),
                label: r.label.clone(),
                created_at: r.created_at.clone(),
            })
            .unwrap();

        let differs = parity(&source.store(), &target.store()).unwrap().0;
        assert!(
            differs.iter().any(|d| d == "MemoryReferences rows"),
            "{differs:?}"
        );
    }

    /// Held, released-capture and released-ordinary rows keep their exact
    /// quarantine state and release record through a copy each way: the
    /// copy must not re-judge them as a live write would.
    #[test]
    fn quarantine_state_and_release_records_survive_both_directions() {
        use crate::clients::CAPTURE_CLIENT;
        use crate::quarantine::{is_quarantined, KEY, RECORD_KEY};
        use serde_json::json;
        const AT: &str = "2026-12-06T09:00:00+00:00";
        const RELEASED_AT: &str = "2026-12-07T10:00:00+00:00";

        let rows = [
            (
                "m_held_capture",
                CAPTURE_CLIENT,
                json!({KEY: true, RECORD_KEY: {"at": AT, "by": "capture-token", "reason": "capture-only credential"}}),
            ),
            (
                "m_released_capture",
                CAPTURE_CLIENT,
                json!({KEY: false, RECORD_KEY: {"at": AT, "by": "capture-token", "reason": "capture-only credential", "released_at": RELEASED_AT, "released_by": "human"}}),
            ),
            (
                "m_released_ordinary",
                "claude",
                json!({KEY: false, RECORD_KEY: {"at": AT, "by": "model", "reason": "manual", "released_at": RELEASED_AT, "released_by": "human"}}),
            ),
        ];
        let source = engine();
        for (id, client, metadata) in &rows {
            let mut row = NewMemory::new(id.to_string(), "text".to_string(), AT);
            row.client = client.to_string();
            row.category = "note".into();
            row.metadata = metadata.clone();
            Memories::new(&source.store())
                .insert_verbatim(&row)
                .unwrap();
        }

        let (middle, back) = (sqlite(), engine());
        copy(&source.store(), &middle.store()).unwrap();
        copy(&middle.store(), &back.store()).unwrap();
        for db in [&middle, &back] {
            assert_eq!(
                parity(&source.store(), &db.store()).unwrap(),
                Differences::default()
            );
            for (id, _, metadata) in &rows {
                let got = Memories::new(&db.store())
                    .get_many(&[id.to_string()])
                    .unwrap();
                assert_eq!(&got[0].metadata, metadata, "{id}");
                assert_eq!(
                    is_quarantined(&got[0].metadata),
                    *id == "m_held_capture",
                    "{id}"
                );
            }
        }
    }
}
