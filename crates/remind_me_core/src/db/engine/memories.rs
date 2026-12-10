//! Memories on the engine (ADR-0023, core PR 1): the rows, the
//! full-text and tag indexes derived from them, and every write
//! [`crate::db::memories`] makes, with its outbox entry committed in the
//! same journal batch. The engine's adapter for the [`MemoryStore`] port
//! (ADR-0035) is at the end; the functions it calls stay free because the
//! other adapters over the memories core use them too.
//!
//! A row keeps each column as SQLite stores it: `tags` and `metadata` stay
//! JSON text, so a malformed value reads back the same way on both
//! backends, and a nullable column stays an `Option`. The indexes are never
//! stored; they are rebuilt from the rows at open and kept in step by every
//! batch that touches a memory, as `db::derived` keeps FTS5 and
//! `memory_tags` in step on SQLite.

use super::core::{Change, CoreTables};
use super::EngineTables;
use super::{core_mut, core_ref, engine_error, engine_id, ensure_same_id, micros, outbox};
use crate::db::derived::Origin;
use crate::db::feedback::Importance;
use crate::db::history::Tracked;
use crate::db::memories::{
    by_fields, hydrate, merged_page, tags_json, AccessInputs, CreatedMemory, KeywordFilter,
    ListFilter, MemoryEdit, MemoryStore, NewMemory, PageFilter, PageKey, SyncView, Triple,
};
use crate::db::Result;
use crate::models::{Memory, UnannotatedMemory, UnclassifiedMemory};
use crate::sync::TOMBSTONE_CONTENT;
use rusty_multimodal_db_engine::fulltext::{FullTextIndex, Query};
use rusty_multimodal_db_engine::generic::query::{AllIds, FilterEq, GetById};
use rusty_multimodal_db_engine::generic::traits::{
    IndexedField, Record, ScannableField, SchemaTag,
};
use rusty_multimodal_db_engine::generic::GenericMmapStore;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use uuid::Uuid;

/// Index marker: a memory by the import document it is a chunk of (empty
/// for a memory that is not one).
pub struct ByDoc;
/// Slot marker: when the memory was created, in µs since the epoch.
pub struct CreatedAt;

pub(crate) type MemoryTable = GenericMmapStore<MemoryRecord, ByDoc, CreatedAt>;

/// The full-text index over (content, category, tags), as `memories_fts`
/// indexes them; keyed by memory id.
pub(crate) type MemorySearch = FullTextIndex<String, 3>;

/// An emptied tombstone's `tags` column.
const EMPTY_TAGS: &str = "[]";

/// One `memories` row, every column as SQLite stores it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryRow {
    pub(crate) id: String,
    pub(crate) content: String,
    pub(crate) category: String,
    /// The `tags` column's JSON text.
    pub(crate) tags: String,
    pub(crate) source: String,
    /// The `metadata` column's JSON text.
    pub(crate) metadata: String,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
    pub(crate) capture_id: Option<String>,
    pub(crate) subject: Option<String>,
    pub(crate) predicate: Option<String>,
    pub(crate) object: Option<String>,
    pub(crate) superseded_by: Option<String>,
    pub(crate) decay_rate: f64,
    pub(crate) vitality: f64,
    pub(crate) base_weight: f64,
    pub(crate) access_count: i64,
    pub(crate) accessed_at: Option<String>,
    pub(crate) doc_id: Option<String>,
    pub(crate) chunk_index: Option<i64>,
    pub(crate) remind_at: Option<String>,
    pub(crate) sensitive: bool,
    pub(crate) memory_type: String,
    pub(crate) status: String,
    pub(crate) node_id: Option<String>,
    pub(crate) client: String,
    pub(crate) source_capture_id: Option<String>,
    pub(crate) deleted_at: Option<String>,
    // Schema v32. Defaulted when absent, so a journal batch or undo entry
    // written by a build before v32 still replays; the stored blob is
    // positional and takes the layout upgrade in [`super::memories_v31`].
    #[serde(default)]
    pub(crate) project: Option<String>,
    #[serde(default)]
    pub(crate) session_id: Option<String>,
    #[serde(default)]
    pub(crate) git_remote: Option<String>,
    #[serde(default)]
    pub(crate) git_branch: Option<String>,
    #[serde(default)]
    pub(crate) git_sha: Option<String>,
    #[serde(default)]
    pub(crate) cwd: Option<String>,
    #[serde(default)]
    pub(crate) valid_from: Option<String>,
    #[serde(default)]
    pub(crate) valid_until: Option<String>,
    #[serde(default = "crate::models::default_confidence")]
    pub(crate) confidence: f64,
    #[serde(default)]
    pub(crate) verified_at: Option<String>,
    #[serde(default)]
    pub(crate) outcome: Option<String>,
    #[serde(default = "crate::models::default_written_by")]
    pub(crate) written_by: String,
    #[serde(default = "crate::models::default_capture_method")]
    pub(crate) capture_method: String,
}

impl MemoryRow {
    /// Whether this row's metadata holds it in quarantine
    /// ([`crate::quarantine`]). Unparseable metadata is not quarantined.
    pub(crate) fn quarantined(&self) -> bool {
        serde_json::from_str::<serde_json::Value>(&self.metadata)
            .is_ok_and(|m| crate::quarantine::is_quarantined(&m))
    }

    /// Whether this row passes a search or list's project/branch/session/
    /// writer scope.
    pub(crate) fn in_scope(&self, scope: &crate::context::ScopeFilter) -> bool {
        scope.matches(
            self.project.as_deref(),
            self.git_branch.as_deref(),
            self.session_id.as_deref(),
            &self.written_by,
        )
    }

    /// Whether this row passes a search's sensitivity, category, raw, scope
    /// and time-window filters. Vitality needs the converted memory, so it is
    /// not checked here.
    pub(crate) fn admits(&self, filter: &KeywordFilter) -> bool {
        (filter.include_sensitive || !self.sensitive)
            && filter.category.as_ref().is_none_or(|c| &self.category == c)
            && !(filter.exclude_raw && crate::db::memories::is_raw_category(&self.category))
            && self.in_scope(&filter.scope)
            && filter
                .window
                .contains(&self.created_at, &self.updated_at, || self.occurred_at())
    }

    /// This row's `metadata.occurred_at`, if it holds a valid one. The
    /// metadata is parsed only when its text names the key (card #62).
    pub(crate) fn occurred_at(&self) -> Option<crate::kinds::OccurredAt> {
        crate::kinds::OccurredAt::of_json(&self.metadata)
    }

    /// `row` as an `INSERT` of it stores it.
    pub(crate) fn from_new(row: &NewMemory) -> Self {
        Self {
            id: row.id.clone(),
            content: row.content.clone(),
            category: row.category.clone(),
            tags: tags_json(&row.tags),
            source: row.source.clone(),
            metadata: row.metadata.to_string(),
            created_at: row.created_at.clone(),
            updated_at: row.updated_at.clone(),
            capture_id: row.capture_id.clone(),
            subject: row.subject.clone(),
            predicate: row.predicate.clone(),
            object: row.object.clone(),
            superseded_by: row.superseded_by.clone(),
            decay_rate: row.decay_rate,
            vitality: row.vitality,
            base_weight: row.base_weight,
            access_count: row.access_count,
            accessed_at: row.accessed_at.clone(),
            doc_id: row.doc_id.clone(),
            chunk_index: row.chunk_index,
            remind_at: row.remind_at.clone(),
            sensitive: row.sensitive,
            memory_type: row.memory_type.clone(),
            status: row.status.clone(),
            node_id: row.node_id.clone(),
            client: row.client.clone(),
            source_capture_id: row.source_capture_id.clone(),
            deleted_at: row.deleted_at.clone(),
            project: row.project.clone(),
            session_id: row.session_id.clone(),
            git_remote: row.git_remote.clone(),
            git_branch: row.git_branch.clone(),
            git_sha: row.git_sha.clone(),
            cwd: row.cwd.clone(),
            valid_from: row.valid_from.clone(),
            valid_until: row.valid_until.clone(),
            confidence: row.confidence,
            verified_at: row.verified_at.clone(),
            outcome: row.outcome.clone(),
            written_by: row.written_by.clone(),
            capture_method: row.capture_method.clone(),
        }
    }

    /// The row as `parse_memory_row` reads it: unparseable tags as none,
    /// unparseable metadata as `null`, and a missing `accessed_at` as
    /// `created_at`.
    pub(crate) fn to_memory(&self) -> Memory {
        Memory {
            id: self.id.clone(),
            content: self.content.clone(),
            category: self.category.clone(),
            tags: serde_json::from_str(&self.tags).unwrap_or_default(),
            source: self.source.clone(),
            metadata: serde_json::from_str(&self.metadata).unwrap_or(Value::Null),
            created_at: self.created_at.clone(),
            updated_at: self.updated_at.clone(),
            capture_id: self.capture_id.clone(),
            subject: self.subject.clone(),
            predicate: self.predicate.clone(),
            object: self.object.clone(),
            superseded_by: self.superseded_by.clone(),
            decay_rate: self.decay_rate,
            vitality: self.vitality,
            base_weight: self.base_weight,
            access_count: self.access_count,
            accessed_at: self
                .accessed_at
                .clone()
                .unwrap_or_else(|| self.created_at.clone()),
            doc_id: self.doc_id.clone(),
            chunk_index: self.chunk_index,
            remind_at: self.remind_at.clone(),
            sensitive: self.sensitive,
            memory_type: Some(self.memory_type.clone()),
            status: Some(self.status.clone()),
            node_id: self.node_id.clone(),
            client: Some(self.client.clone()),
            source_capture_id: self.source_capture_id.clone(),
            deleted_at: self.deleted_at.clone(),
            project: self.project.clone(),
            session_id: self.session_id.clone(),
            git_remote: self.git_remote.clone(),
            git_branch: self.git_branch.clone(),
            git_sha: self.git_sha.clone(),
            cwd: self.cwd.clone(),
            valid_from: self.valid_from.clone(),
            valid_until: self.valid_until.clone(),
            confidence: self.confidence,
            verified_at: self.verified_at.clone(),
            outcome: self.outcome.clone(),
            written_by: self.written_by.clone(),
            capture_method: self.capture_method.clone(),
        }
    }

    /// The outbox payload `db::derived` builds with `json_object`: the same
    /// 41 keys, tags and metadata as their JSON text, `sensitive` as 0 or 1.
    pub(crate) fn payload(&self) -> Value {
        let mut payload = self.backfill_payload();
        if let Value::Object(fields) = &mut payload {
            fields.insert("remind_at".into(), self.remind_at.clone().into());
            fields.insert("sensitive".into(), i64::from(self.sensitive).into());
            fields.insert("project".into(), self.project.clone().into());
            fields.insert("session_id".into(), self.session_id.clone().into());
            fields.insert("git_remote".into(), self.git_remote.clone().into());
            fields.insert("git_branch".into(), self.git_branch.clone().into());
            fields.insert("git_sha".into(), self.git_sha.clone().into());
            fields.insert("cwd".into(), self.cwd.clone().into());
            fields.insert("valid_from".into(), self.valid_from.clone().into());
            fields.insert("valid_until".into(), self.valid_until.clone().into());
            fields.insert("confidence".into(), self.confidence.into());
            fields.insert("verified_at".into(), self.verified_at.clone().into());
            fields.insert("outcome".into(), self.outcome.clone().into());
            fields.insert("written_by".into(), self.written_by.clone().into());
            fields.insert("capture_method".into(), self.capture_method.clone().into());
        }
        payload
    }

    /// The payload `db::outbox`'s backfill builds, which has never carried
    /// `remind_at` or `sensitive`.
    pub(crate) fn backfill_payload(&self) -> Value {
        serde_json::json!({
            "id": self.id,
            "content": self.content,
            "category": self.category,
            "tags": self.tags,
            "source": self.source,
            "metadata": self.metadata,
            "created_at": self.created_at,
            "updated_at": self.updated_at,
            "capture_id": self.capture_id,
            "node_id": self.node_id,
            "client": self.client,
            "accessed_at": self.accessed_at,
            "access_count": self.access_count,
            "decay_rate": self.decay_rate,
            "vitality": self.vitality,
            "base_weight": self.base_weight,
            "status": self.status,
            "memory_type": self.memory_type,
            "source_capture_id": self.source_capture_id,
            "subject": self.subject,
            "predicate": self.predicate,
            "object": self.object,
            "superseded_by": self.superseded_by,
            "doc_id": self.doc_id,
            "chunk_index": self.chunk_index,
            "deleted_at": self.deleted_at,
        })
    }

    /// The tags `memory_tags` holds for this row: every text value
    /// `json_each(tags)` yields, which for an object is its values and for
    /// a lone string is itself. None when the text is not JSON.
    pub(crate) fn tag_values(&self) -> Vec<String> {
        let text = |v: &Value| v.as_str().map(str::to_string);
        match serde_json::from_str::<Value>(&self.tags) {
            Ok(Value::Array(items)) => items.iter().filter_map(text).collect(),
            Ok(Value::Object(fields)) => fields.values().filter_map(text).collect(),
            Ok(Value::String(tag)) => vec![tag],
            _ => Vec::new(),
        }
    }

    /// Drop a tombstone's text (ADR-0024). Whether anything changed: `false`
    /// for a live memory or a tombstone already emptied.
    pub(crate) fn empty_if_tombstone(&mut self) -> bool {
        if self.deleted_at.is_none() || self.is_emptied() {
            return false;
        }
        self.content = TOMBSTONE_CONTENT.to_string();
        self.tags = EMPTY_TAGS.to_string();
        self.subject = None;
        self.predicate = None;
        self.object = None;
        true
    }

    pub(crate) fn is_emptied(&self) -> bool {
        self.content == TOMBSTONE_CONTENT
            && self.tags == EMPTY_TAGS
            && self.subject.is_none()
            && self.predicate.is_none()
            && self.object.is_none()
    }

    /// Whether `phrases` match this row's category or tags as
    /// `memories_fts` indexes them (D239).
    pub(crate) fn matches_fields(&self, phrases: &[String]) -> bool {
        crate::fts::phrase_in_fields(phrases, &[&self.category, &self.tags])
    }

    pub(crate) fn is_live(&self) -> bool {
        self.deleted_at.is_none() && self.superseded_by.is_none()
    }

    /// The parsed metadata, or `None` when it is not JSON: where SQLite's
    /// `json_extract` would fail, the engine reads no value.
    pub(crate) fn metadata_value(&self) -> Option<Value> {
        serde_json::from_str(&self.metadata).ok()
    }
}

/// A memory as the engine stores it: its row, plus the keys its index and
/// slot are read from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemoryRecord {
    engine_id: Uuid,
    doc_key: String,
    created_us: i64,
    pub(crate) row: MemoryRow,
}

impl MemoryRecord {
    pub(crate) fn new(row: MemoryRow) -> Self {
        Self {
            engine_id: engine_id(&row.id),
            doc_key: row.doc_id.clone().unwrap_or_default(),
            created_us: micros(&row.created_at),
            row,
        }
    }
}

impl Record for MemoryRecord {
    type Id = Uuid;
    fn id(&self) -> Uuid {
        self.engine_id
    }
}

impl SchemaTag for MemoryRecord {
    /// `@2` since schema v32: the stored layout is positional, so the
    /// thirteen columns v32 added changed it. A `@1` table is read with the
    /// old layout and rewritten at open (`super::memories_v31`).
    const SCHEMA_TAG: &'static str = "rusty_remind_me::node::MemoryRecord@2";
}

impl IndexedField<ByDoc> for MemoryRecord {
    type IndexValue = String;
    fn indexed_value(&self) -> &String {
        &self.doc_key
    }
}

impl ScannableField<CreatedAt> for MemoryRecord {
    type ScanValue = i64;
    fn scannable_value(&self) -> i64 {
        self.created_us
    }
    fn set_scannable_value(&mut self, value: i64) {
        self.created_us = value;
    }
}

// --- derived indexes ------------------------------------------------------

/// The columns a listing filters on, kept beside the order key so a page is
/// chosen and counted without reading any row body (a dialog's can be 100 KB).
#[derive(Debug)]
pub(crate) struct ListKey {
    id: String,
    category: String,
    source: String,
    memory_type: String,
    project: Option<String>,
    git_branch: Option<String>,
    session_id: Option<String>,
    written_by: String,
    /// Trimmed and lowercased, as a predicate-prefix lookup compares it.
    predicate: Option<String>,
    sensitive: bool,
    quarantined: bool,
}

impl ListKey {
    fn of(row: &MemoryRow) -> Self {
        Self {
            id: row.id.clone(),
            category: row.category.clone(),
            source: row.source.clone(),
            memory_type: row.memory_type.clone(),
            project: row.project.clone(),
            git_branch: row.git_branch.clone(),
            session_id: row.session_id.clone(),
            written_by: row.written_by.clone(),
            predicate: row.predicate.as_deref().map(|p| p.trim().to_lowercase()),
            sensitive: row.sensitive,
            quarantined: row.quarantined(),
        }
    }

    /// Whether `filter` takes this row, tags aside.
    fn admitted_by(&self, filter: &ListFilter) -> bool {
        (filter.include_sensitive || !self.sensitive)
            && (filter.include_quarantined || !self.quarantined)
            && filter.category.as_ref().is_none_or(|c| &self.category == c)
            && filter.source.as_ref().is_none_or(|s| &self.source == s)
            && filter
                .memory_type
                .as_ref()
                .is_none_or(|t| &self.memory_type == t)
            && filter.scope.matches(
                self.project.as_deref(),
                self.git_branch.as_deref(),
                self.session_id.as_deref(),
                &self.written_by,
            )
    }
}

/// Derived from `memories` at open, never stored: `memory_tags` (which
/// memories carry each tag) and the listing order (every undeleted row by
/// `created_at` text, then id).
#[derive(Debug, Default)]
pub(crate) struct TagIndex {
    tags: HashMap<String, HashSet<String>>,
    listing: BTreeMap<(String, String), ListKey>,
}

impl TagIndex {
    /// Whether memory `id` carries `tag`.
    pub(crate) fn has(&self, tag: &str, id: &str) -> bool {
        self.tags.get(tag).is_some_and(|ids| ids.contains(id))
    }

    /// How many rows are not deleted (superseded ones count).
    pub(crate) fn undeleted(&self) -> usize {
        self.listing.len()
    }

    /// Every tag, with the ids of the memories carrying it.
    pub(crate) fn entries(&self) -> impl Iterator<Item = (&String, &HashSet<String>)> {
        self.tags.iter()
    }

    fn add(&mut self, row: &MemoryRow) {
        for tag in row.tag_values() {
            self.tags.entry(tag).or_default().insert(row.id.clone());
        }
        if row.deleted_at.is_none() {
            self.listing
                .insert((row.created_at.clone(), row.id.clone()), ListKey::of(row));
        }
    }

    fn remove(&mut self, row: &MemoryRow) {
        self.listing
            .remove(&(row.created_at.clone(), row.id.clone()));
        for tag in row.tag_values() {
            if let Some(ids) = self.tags.get_mut(&tag) {
                ids.remove(&row.id);
                if ids.is_empty() {
                    self.tags.remove(&tag);
                }
            }
        }
    }
}

/// Put `row` into the derived indexes.
///
/// Only a live row goes into the full-text index: every search keeps live
/// rows alone, and a node keeps its deleted and superseded rows as sync
/// tombstones, which were 76% of a real node's 62,060 rows. Leaving them out
/// shrinks the index and its rebuild at open by as much. BM25 then counts
/// live rows only, where FTS5 counts every row it holds, so scores differ
/// from SQLite's when tombstones exist; matches do not. A row that comes
/// back to life is indexed on the write that revives it.
pub(crate) fn index(search: &mut MemorySearch, tags: &mut TagIndex, row: &MemoryRow) {
    if row.is_live() {
        search.upsert(row.id.clone(), [&row.content, &row.category, &row.tags]);
    }
    tags.add(row);
}

/// Take `row` out of the derived indexes.
pub(crate) fn unindex(search: &mut MemorySearch, tags: &mut TagIndex, row: &MemoryRow) {
    search.remove(&row.id);
    tags.remove(row);
}

/// The derived indexes over every row of `table`, built at open.
pub(crate) fn index_all(table: &MemoryTable) -> (MemorySearch, TagIndex) {
    let mut search = MemorySearch::new();
    let mut tags = TagIndex::default();
    for id in table.all_ids() {
        if let Some(record) = table.get(id) {
            index(&mut search, &mut tags, &record.row);
        }
    }
    (search, tags)
}

// --- writes ---------------------------------------------------------------

/// What a write does to one memory, given the row as it is stored now.
pub(crate) enum Edit {
    /// Nothing: the row stays as it is, or stays missing.
    Keep,
    /// Store this row, inserting it or replacing the one there.
    Put(Box<MemoryRow>),
    /// Remove the row.
    Delete,
}

/// Apply `edit` to memory `id` in one journal batch, with the outbox entry
/// `db::derived::write_memory` would queue: a local write that creates the
/// row queues an `insert`, one that moves `updated_at` an `update`, and
/// only while the `sync_enabled` flag is `'1'`.
pub(crate) fn write(
    tables: &mut EngineTables,
    id: &str,
    origin: Origin,
    edit: impl FnOnce(Option<&MemoryRow>) -> Result<Edit>,
) -> Result<()> {
    let before = stored(core_ref(tables)?, id)?;
    let after = match edit(before.as_ref())? {
        Edit::Keep => return Ok(()),
        Edit::Delete if before.is_none() => return Ok(()),
        Edit::Delete => None,
        Edit::Put(row) => Some(*row),
    };
    let mut changes = Vec::new();
    if let Some(row) = &after {
        if row.id != id {
            return Err(engine_error(format!(
                "a write to memory {id:?} tried to store {:?}",
                row.id
            )));
        }
        if let Some(operation) = queued_operation(before.as_ref(), row, origin) {
            if outbox::sync_enabled(core_ref(tables)?) {
                let payload = row.payload().to_string();
                changes.push(outbox::entry(tables, id, operation, payload)?);
            }
        }
    }
    changes.insert(
        0,
        Change::Memory(
            engine_id(id),
            after.map(|row| Box::new(MemoryRecord::new(row))),
        ),
    );
    tables.commit(changes)
}

/// The outbox operation a write from `origin` that turns `before` into
/// `after` queues, if any.
pub(crate) fn queued_operation(
    before: Option<&MemoryRow>,
    after: &MemoryRow,
    origin: Origin,
) -> Option<&'static str> {
    if origin == Origin::Sync {
        return None;
    }
    match before {
        None => Some("insert"),
        Some(old) if old.updated_at != after.updated_at => Some("update"),
        Some(_) => None,
    }
}

/// Apply `change` to memory `id` if it exists, as an `UPDATE … WHERE id`.
fn update(
    tables: &mut EngineTables,
    id: &str,
    origin: Origin,
    change: impl FnOnce(&mut MemoryRow) -> Result<()>,
) -> Result<()> {
    write(tables, id, origin, |before| {
        let Some(row) = before else {
            return Ok(Edit::Keep);
        };
        let mut row = row.clone();
        change(&mut row)?;
        Ok(Edit::Put(Box::new(row)))
    })
}

pub(crate) fn insert(tables: &mut EngineTables, new: &NewMemory) -> Result<()> {
    write(tables, &new.id, Origin::Local, |before| match before {
        Some(_) => Err(engine_error(format!("memory {:?} already exists", new.id))),
        None => Ok(Edit::Put(Box::new(MemoryRow::from_new(new)))),
    })
}

pub(crate) fn insert_or_ignore(tables: &mut EngineTables, new: &NewMemory) -> Result<bool> {
    let mut inserted = false;
    write(tables, &new.id, Origin::Local, |before| {
        if before.is_some() {
            return Ok(Edit::Keep);
        }
        inserted = true;
        Ok(Edit::Put(Box::new(MemoryRow::from_new(new))))
    })?;
    Ok(inserted)
}

/// Insert a record a peer sent, or overwrite the local row with it keeping
/// the local `created_at`, `doc_id` and `chunk_index`.
pub(crate) fn upsert_synced(tables: &mut EngineTables, new: &NewMemory) -> Result<()> {
    write(tables, &new.id, Origin::Sync, |before| {
        let mut row = MemoryRow::from_new(new);
        if let Some(local) = before {
            row.created_at = local.created_at.clone();
            row.doc_id = local.doc_id.clone();
            row.chunk_index = local.chunk_index;
        }
        Ok(Edit::Put(Box::new(row)))
    })
}

pub(crate) fn set_tags_and_metadata(
    tables: &mut EngineTables,
    id: &str,
    tags: &[String],
    metadata: &Value,
) -> Result<()> {
    update(tables, id, Origin::Sync, |row| {
        // Checked in the committing write, not a read before it (#1616).
        crate::dialog::refuse_category(&row.id, &row.category)?;
        row.tags = tags_json(tags);
        row.metadata = metadata.to_string();
        Ok(())
    })
}

pub(crate) fn set_superseded_by(
    tables: &mut EngineTables,
    id: &str,
    superseded_by: &str,
    updated_at: Option<&str>,
) -> Result<()> {
    update(tables, id, Origin::Local, |row| {
        // Checked in the committing write, not a read before it (#1616).
        crate::dialog::refuse_category(&row.id, &row.category)?;
        row.superseded_by = Some(superseded_by.to_string());
        if let Some(stamp) = updated_at {
            row.updated_at = stamp.to_string();
        }
        let at = updated_at.map_or_else(|| chrono::Utc::now().to_rfc3339(), str::to_string);
        row.metadata = crate::db::memories::with_superseded_at(&row.metadata, &at);
        Ok(())
    })
}

/// Supersede every live, unsuperseded chunk whose `metadata.import_id` is
/// the text `old_import_id`. How many were.
pub(crate) fn supersede_import(
    tables: &mut EngineTables,
    old_import_id: &str,
    new_import_id: &str,
    updated_at: &str,
) -> Result<usize> {
    // A dialog is the verbatim record and is never retired automatically
    // (D13): a re-import leaves the old copy live beside the new one.
    let ids = matching(core_ref(tables)?, |row| {
        row.is_live()
            && row.category != crate::models::DIALOG_CATEGORY
            && row
                .metadata_value()
                .is_some_and(|m| m.get("import_id").and_then(Value::as_str) == Some(old_import_id))
    });
    for id in &ids {
        set_superseded_by(tables, id, new_import_id, Some(updated_at))?;
    }
    Ok(ids.len())
}

pub(crate) fn delete_capture_category(
    tables: &mut EngineTables,
    capture_id: &str,
    category: &str,
) -> Result<usize> {
    let ids = matching(core_ref(tables)?, |row| {
        row.capture_id.as_deref() == Some(capture_id) && row.category == category
    });
    for id in &ids {
        write(tables, id, Origin::Local, |_| Ok(Edit::Delete))?;
    }
    Ok(ids.len())
}

pub(crate) fn set_merged(
    tables: &mut EngineTables,
    id: &str,
    content: &str,
    access_count: i64,
    tags: &[String],
    updated_at: &str,
) -> Result<()> {
    update(tables, id, Origin::Local, |row| {
        // Checked in the committing write, not a read before it (#1616).
        crate::dialog::refuse_category(&row.id, &row.category)?;
        row.content = content.to_string();
        row.access_count = access_count;
        row.tags = tags_json(tags);
        row.updated_at = updated_at.to_string();
        Ok(())
    })
}

pub(crate) fn set_dialog_body(
    tables: &mut EngineTables,
    id: &str,
    content: &str,
    metadata: &Value,
) -> Result<()> {
    update(tables, id, Origin::Local, |row| {
        // Checked in the committing write, not a read before it (#1616).
        crate::dialog::refuse_unless_store_dialog(&row.id, &row.category, &row.metadata)?;
        row.content = content.to_string();
        row.metadata = metadata.to_string();
        Ok(())
    })
}

pub(crate) fn set_vitality(
    tables: &mut EngineTables,
    id: &str,
    vitality: f64,
    status: &str,
) -> Result<()> {
    update(tables, id, Origin::Local, |row| {
        row.vitality = vitality;
        row.status = status.to_string();
        Ok(())
    })
}

pub(crate) fn record_access(
    tables: &mut EngineTables,
    id: &str,
    accessed_at: &str,
    access_count: i64,
    vitality: f64,
    status: &str,
) -> Result<()> {
    update(tables, id, Origin::Local, |row| {
        row.accessed_at = Some(accessed_at.to_string());
        row.access_count = access_count;
        row.vitality = vitality;
        row.status = status.to_string();
        Ok(())
    })
}

/// Set `metadata.ingest` on every chunk of `doc_id`, as `json_set` does: a
/// metadata object gains or replaces the key, any other JSON value is left
/// as it is, and text that is not JSON is an error.
pub(crate) fn set_ingest_marker(
    tables: &mut EngineTables,
    doc_id: &str,
    marker: &str,
) -> Result<usize> {
    let ids = FilterEq::<MemoryRecord, ByDoc>::filter_eq(
        &core_ref(tables)?.memories,
        &doc_id.to_string(),
    );
    let ids: Vec<String> = ids
        .into_iter()
        .filter_map(|eid| core_ref(tables).ok()?.memories.get(eid))
        .filter(|record| record.row.doc_id.as_deref() == Some(doc_id))
        .map(|record| record.row.id)
        .collect();
    for id in &ids {
        update(tables, id, Origin::Local, |row| stamp_ingest(row, marker))?;
    }
    Ok(ids.len())
}

/// Set `metadata.ingest` on `row` and credit the webhook, as `json_set`
/// does: a metadata object gains or replaces the key, any other JSON value
/// is left as it is, and text that is not JSON is an error.
pub(crate) fn stamp_ingest(row: &mut MemoryRow, marker: &str) -> Result<()> {
    let mut metadata: Value = serde_json::from_str(&row.metadata)
        .map_err(|e| engine_error(format!("memory {:?} metadata: {e}", row.id)))?;
    // The marker is the webhook's own stamp, so it credits the writer
    // too: a pushed import is `importer:webhook`, not the connector.
    row.written_by = "importer:webhook".to_string();
    if let Value::Object(fields) = &mut metadata {
        fields.insert("ingest".to_string(), Value::String(marker.to_string()));
        row.metadata = metadata.to_string();
    }
    Ok(())
}

/// Apply `edit` to memory `id`, as `Memories::apply_edit`'s `UPDATE`.
pub(crate) fn apply_edit(tables: &mut EngineTables, id: &str, edit: &MemoryEdit) -> Result<()> {
    update(tables, id, Origin::Local, |row| {
        apply_edit_to(row, edit);
        Ok(())
    })
}

/// Write the columns `edit` sets into `row`, stamping its `updated_at`.
pub(crate) fn apply_edit_to(row: &mut MemoryRow, edit: &MemoryEdit) {
    let set = |field: &mut String, value: &Option<String>| {
        if let Some(v) = value {
            field.clone_from(v);
        }
    };
    set(&mut row.content, &edit.content);
    set(&mut row.category, &edit.category);
    set(&mut row.memory_type, &edit.memory_type);
    set(&mut row.written_by, &edit.written_by);
    set(&mut row.capture_method, &edit.capture_method);
    if let Some(tags) = &edit.tags {
        row.tags = tags_json(tags);
    }
    if let Some(metadata) = &edit.metadata {
        let stamp = row
            .metadata_value()
            .and_then(|m| m.get("superseded_at").cloned());
        row.metadata = metadata.to_string();
        // An edit rewrites metadata whole; it must not lose or move when the
        // row stopped being believed, whatever the replacement carries.
        if let Some(stamp) = stamp.filter(|_| row.superseded_by.is_some()) {
            row.metadata = crate::db::memories::without_superseded_at(&row.metadata);
            row.metadata = crate::db::memories::with_superseded_at(
                &row.metadata,
                stamp.as_str().unwrap_or_default(),
            );
        }
    }
    for (field, value) in [
        (&mut row.subject, &edit.subject),
        (&mut row.predicate, &edit.predicate),
        (&mut row.object, &edit.object),
        (&mut row.project, &edit.project),
        (&mut row.session_id, &edit.session_id),
        (&mut row.git_remote, &edit.git_remote),
        (&mut row.git_branch, &edit.git_branch),
        (&mut row.git_sha, &edit.git_sha),
        (&mut row.cwd, &edit.cwd),
        (&mut row.valid_from, &edit.valid_from),
        (&mut row.valid_until, &edit.valid_until),
        (&mut row.verified_at, &edit.verified_at),
        (&mut row.outcome, &edit.outcome),
    ] {
        if value.is_some() {
            field.clone_from(value);
        }
    }
    if let Some(sensitive) = edit.sensitive {
        row.sensitive = sensitive;
    }
    if let Some(rate) = edit.decay_rate {
        row.decay_rate = rate;
    }
    if let Some(confidence) = edit.confidence {
        row.confidence = confidence;
    }
    if edit.clear_superseded {
        row.superseded_by = None;
        row.metadata = crate::db::memories::without_superseded_at(&row.metadata);
    }
    row.updated_at.clone_from(&edit.updated_at);
}

/// Write `values` into memory `id`'s tracked columns as stored text,
/// stamping `updated_at`: a revert. A `None` `sensitive` writes not
/// sensitive.
pub(crate) fn restore_tracked(
    tables: &mut EngineTables,
    id: &str,
    values: &Tracked,
    updated_at: &str,
) -> Result<()> {
    update(tables, id, Origin::Local, |row| {
        // A revert never rewrites a dialog: checked in the committing write
        // (#1616).
        crate::dialog::refuse_category(&row.id, &row.category)?;
        row.content.clone_from(&values.content);
        row.category.clone_from(&values.category);
        row.tags.clone_from(&values.tags);
        row.metadata.clone_from(&values.metadata);
        row.sensitive = values.sensitive.unwrap_or(false);
        if let Some(project) = &values.project {
            row.project.clone_from(project);
        }
        row.updated_at = updated_at.to_string();
        Ok(())
    })
}

/// Set or clear memory `id`'s reminder, stamping `updated_at`.
pub(crate) fn set_remind_at(
    tables: &mut EngineTables,
    id: &str,
    remind_at: Option<&str>,
    updated_at: &str,
) -> Result<()> {
    update(tables, id, Origin::Local, |row| {
        row.remind_at = remind_at.map(str::to_string);
        row.updated_at = updated_at.to_string();
        Ok(())
    })
}

/// Rewrite memory `id`'s importance after a global judgement, without
/// stamping `updated_at`: a local score, not an edit.
pub(crate) fn set_importance(
    tables: &mut EngineTables,
    id: &str,
    base_weight: f64,
    vitality: f64,
    status: &str,
) -> Result<()> {
    update(tables, id, Origin::Local, |row| {
        row.base_weight = base_weight;
        row.vitality = vitality;
        row.status = status.to_string();
        Ok(())
    })
}

/// Delete live memory `id`: tombstone it at `tombstone_at`, or remove it.
/// Whether it was live.
pub(crate) fn delete_live(
    tables: &mut EngineTables,
    id: &str,
    tombstone_at: Option<&str>,
) -> Result<bool> {
    let mut deleted = false;
    write(tables, id, Origin::Local, |before| {
        let Some(row) = before.filter(|r| r.deleted_at.is_none()) else {
            return Ok(Edit::Keep);
        };
        deleted = true;
        let Some(at) = tombstone_at else {
            return Ok(Edit::Delete);
        };
        let mut row = row.clone();
        row.deleted_at = Some(at.to_string());
        row.updated_at = at.to_string();
        row.empty_if_tombstone();
        Ok(Edit::Put(Box::new(row)))
    })?;
    Ok(deleted)
}

/// Drop the text of every tombstone that still holds it, in one journal
/// batch and without queueing anything. How many changed.
pub(crate) fn empty_tombstones(tables: &mut EngineTables) -> Result<usize> {
    let changes: Vec<Change> = rows(core_ref(tables)?)
        .filter_map(|mut row| row.empty_if_tombstone().then_some(row))
        .map(|row| Change::Memory(engine_id(&row.id), Some(Box::new(MemoryRecord::new(row)))))
        .collect();
    let emptied = changes.len();
    if emptied > 0 {
        tables.commit(changes)?;
    }
    Ok(emptied)
}

// --- reads ----------------------------------------------------------------

/// Memory `id`'s row as stored, refusing a different id at its engine id.
fn stored(core: &CoreTables, id: &str) -> Result<Option<MemoryRow>> {
    let Some(record) = core.memories.get(engine_id(id)) else {
        return Ok(None);
    };
    ensure_same_id(&record.row.id, id)?;
    Ok(Some(record.row))
}

/// Whether memory `id` is a tombstone.
pub(crate) fn is_tombstone(core: &CoreTables, id: &str) -> bool {
    row(core, id).is_some_and(|row| row.deleted_at.is_some())
}

/// Memory `id`'s row, if there is one.
pub(crate) fn row(core: &CoreTables, id: &str) -> Option<MemoryRow> {
    core.memories
        .get(engine_id(id))
        .map(|record| record.row)
        .filter(|row| row.id == id)
}

/// Every row, in no particular order.
pub(crate) fn rows(core: &CoreTables) -> impl Iterator<Item = MemoryRow> + '_ {
    core.memories
        .all_ids()
        .into_iter()
        .filter_map(|id| core.memories.get(id))
        .map(|record| record.row)
}

/// The ids of the rows `keep` selects.
fn matching(core: &CoreTables, keep: impl Fn(&MemoryRow) -> bool) -> Vec<String> {
    let mut ids: Vec<String> = rows(core).filter(|r| keep(r)).map(|r| r.id).collect();
    ids.sort();
    ids
}

pub(crate) fn sync_view(tables: &EngineTables, id: &str) -> Result<Option<SyncView>> {
    Ok(row(core_ref(tables)?, id).map(|row| SyncView {
        tags: serde_json::from_str(&row.tags).unwrap_or_default(),
        metadata: serde_json::from_str(&row.metadata)
            .unwrap_or_else(|_| Value::Object(serde_json::Map::new())),
        deleted: row.deleted_at.is_some(),
        updated_at: row.updated_at,
    }))
}

pub(crate) fn access_inputs(tables: &EngineTables, ids: &[String]) -> Result<Vec<AccessInputs>> {
    let core = core_ref(tables)?;
    Ok(distinct(ids)
        .filter_map(|id| row(core, id))
        .map(|row| AccessInputs {
            id: row.id,
            access_count: row.access_count,
            decay_rate: row.decay_rate,
            base_weight: row.base_weight,
        })
        .collect())
}

pub(crate) fn live_triples_except(tables: &EngineTables, except_id: &str) -> Result<Vec<Triple>> {
    let mut triples: Vec<Triple> = rows(core_ref(tables)?)
        .filter(|row| row.id != except_id && row.is_live())
        // A dialog is the verbatim record (D13): never a contradiction
        // candidate, so a new fact cannot supersede it.
        .filter(|row| row.category != crate::models::DIALOG_CATEGORY)
        .filter_map(|row| {
            Some(Triple {
                subject: row.subject?,
                predicate: row.predicate?,
                object: row.object?,
                id: row.id,
            })
        })
        .collect();
    triples.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(triples)
}

/// Whether `row` comes after (`cutoff`, `after_id`) in (created_at, id)
/// order, comparing text as SQLite does. With no `after_id`, the whole of
/// `cutoff` is behind.
pub(crate) fn is_after(row: &MemoryRow, cutoff: &str, after_id: Option<&str>) -> bool {
    match row.created_at.as_str().cmp(cutoff) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => after_id.is_some_and(|id| row.id.as_str() > id),
    }
}

/// Live memories after (`cutoff`, `after_id`), oldest first (ties by id), at
/// most `limit`.
pub(crate) fn live_created_after(
    tables: &EngineTables,
    cutoff: &str,
    after_id: Option<&str>,
    limit: usize,
) -> Result<Vec<CreatedMemory>> {
    let mut rows: Vec<MemoryRow> = rows(core_ref(tables)?)
        .filter(|row| row.is_live() && is_after(row, cutoff, after_id))
        .collect();
    rows.sort_by(|a, b| (&a.created_at, &a.id).cmp(&(&b.created_at, &b.id)));
    Ok(rows
        .into_iter()
        .take(limit)
        .map(|row| CreatedMemory {
            id: row.id,
            category: row.category,
            content: row.content,
            created_at: row.created_at,
        })
        .collect())
}

pub(crate) fn count_live_created_after(
    tables: &EngineTables,
    cutoff: &str,
    after_id: Option<&str>,
) -> Result<usize> {
    Ok(rows(core_ref(tables)?)
        .filter(|row| row.is_live() && is_after(row, cutoff, after_id))
        .count())
}

pub(crate) fn get_many(tables: &EngineTables, ids: &[String]) -> Result<Vec<Memory>> {
    let core = core_ref(tables)?;
    Ok(distinct(ids)
        .filter_map(|id| row(core, id))
        .map(|row| row.to_memory())
        .collect())
}

pub(crate) fn exists(tables: &EngineTables, id: &str) -> Result<bool> {
    Ok(row(core_ref(tables)?, id).is_some())
}

pub(crate) fn sensitivity(tables: &EngineTables, id: &str) -> Result<Option<bool>> {
    Ok(row(core_ref(tables)?, id).map(|row| row.sensitive))
}

/// What `Memories::exportable` selects, oldest first, ties by id.
pub(crate) fn exportable(
    tables: &EngineTables,
    include_deleted: bool,
    category: Option<&str>,
    tags: &[String],
) -> Result<Vec<Memory>> {
    let core = core_ref(tables)?;
    let mut rows: Vec<MemoryRow> = rows(core)
        .filter(|row| include_deleted || row.is_live())
        .filter(|row| category.is_none_or(|c| row.category == c))
        .filter(|row| tags.iter().all(|tag| core.tags.has(tag, &row.id)))
        .collect();
    rows.sort_by(|a, b| (&a.created_at, &a.id).cmp(&(&b.created_at, &b.id)));
    Ok(rows.iter().map(MemoryRow::to_memory).collect())
}

/// Undeleted memories whose predicate starts with `prefix`, ignoring case,
/// superseded ones included, oldest first (ties by id).
pub(crate) fn with_predicate_prefix(tables: &EngineTables, prefix: &str) -> Result<Vec<Memory>> {
    let prefix = prefix.to_lowercase();
    let core = core_ref(tables)?;
    // Case-insensitive, so a miscased predicate from another writer is
    // found and reported rather than missed. The listing index is already
    // oldest first, ties by id, and only the matches are read.
    Ok(core
        .tags
        .listing
        .values()
        .filter(|key| {
            key.predicate
                .as_deref()
                .is_some_and(|p| p.starts_with(&prefix))
        })
        .filter_map(|key| row(core, &key.id))
        .map(|row| row.to_memory())
        .collect())
}

pub(crate) fn all_live(tables: &EngineTables) -> Result<Vec<Memory>> {
    Ok(rows(core_ref(tables)?)
        .filter(|row| row.deleted_at.is_none())
        .map(|row| row.to_memory())
        .collect())
}

/// Every live memory of `memory_type`, oldest first (ties by id).
pub(crate) fn live_of_type(tables: &EngineTables, memory_type: &str) -> Result<Vec<Memory>> {
    let mut rows: Vec<MemoryRow> = rows(core_ref(tables)?)
        .filter(|row| row.deleted_at.is_none() && row.memory_type == memory_type)
        .collect();
    rows.sort_by(|a, b| (&a.created_at, &a.id).cmp(&(&b.created_at, &b.id)));
    Ok(rows.iter().map(MemoryRow::to_memory).collect())
}

pub(crate) fn ever_of_type(tables: &EngineTables, memory_type: &str) -> Result<Vec<Memory>> {
    let mut rows: Vec<MemoryRow> = rows(core_ref(tables)?)
        .filter(|row| row.memory_type == memory_type)
        .collect();
    rows.sort_by(|a, b| (&a.created_at, &a.id).cmp(&(&b.created_at, &b.id)));
    Ok(rows.iter().map(MemoryRow::to_memory).collect())
}

pub(crate) fn ever_holding(tables: &EngineTables, key: &str) -> Result<Vec<Memory>> {
    let mut rows: Vec<MemoryRow> = rows(core_ref(tables)?)
        .filter(|row| {
            row.metadata_value()
                .is_some_and(|m| m.get(key).is_some_and(serde_json::Value::is_string))
        })
        .collect();
    rows.sort_by(|a, b| (&a.created_at, &a.id).cmp(&(&b.created_at, &b.id)));
    Ok(rows.iter().map(MemoryRow::to_memory).collect())
}

/// Live, unsuperseded, non-sensitive memories whose metadata has a non-null
/// `code_refs`: id, content and metadata text.
pub(crate) fn with_code_refs(tables: &EngineTables) -> Result<Vec<(String, String, String)>> {
    let mut found: Vec<(String, String, String)> = rows(core_ref(tables)?)
        .filter(|row| row.is_live() && !row.sensitive)
        .filter(|row| {
            row.metadata_value()
                .is_some_and(|m| m.get("code_refs").is_some_and(|v| !v.is_null()))
        })
        .map(|row| (row.id, row.content, row.metadata))
        .collect();
    found.sort();
    Ok(found)
}

/// Live, unsuperseded, non-sensitive memories with a `valid_until`: id,
/// content and that timestamp. The caller decides which have passed.
pub(crate) fn with_valid_until(tables: &EngineTables) -> Result<Vec<(String, String, String)>> {
    let mut found: Vec<(String, String, String)> = rows(core_ref(tables)?)
        .filter(|row| row.is_live() && !row.sensitive)
        .filter_map(|row| row.valid_until.map(|until| (row.id, row.content, until)))
        .collect();
    found.sort();
    Ok(found)
}

/// How memory `id` ties to the capture it came from or the facts decomposed
/// from it: `(sources, derived)`, each sorted by id. A fact's `sources` are
/// the not-deleted memories carrying the capture id its `source_capture_id`
/// names; a capture's `derived` are the not-deleted memories whose
/// `source_capture_id` is its capture id.
pub(crate) fn capture_links(tables: &EngineTables, id: &str) -> Result<(Vec<String>, Vec<String>)> {
    let core = core_ref(tables)?;
    let Some(row) = row(core, id) else {
        return Ok((Vec::new(), Vec::new()));
    };
    let ids_where = |keep: &dyn Fn(&MemoryRow) -> bool| {
        let mut ids: Vec<String> = rows(core)
            .filter(|r| r.deleted_at.is_none() && r.id != id && keep(r))
            .map(|r| r.id)
            .collect();
        ids.sort();
        ids
    };
    let sources = match &row.source_capture_id {
        Some(c) => ids_where(&|r| r.capture_id.as_ref() == Some(c)),
        None => Vec::new(),
    };
    let derived = match &row.capture_id {
        Some(c) => ids_where(&|r| r.source_capture_id.as_ref() == Some(c)),
        None => Vec::new(),
    };
    Ok((sources, derived))
}

/// `ids` without repeats, first occurrence first: an `IN (…)` list matches
/// each row once however often it is named.
pub(crate) fn distinct(ids: &[String]) -> impl Iterator<Item = &str> {
    let mut seen = HashSet::new();
    ids.iter()
        .map(String::as_str)
        .filter(move |id| seen.insert(*id))
}

/// Memory `id`'s tracked columns as stored, deleted or not.
pub(crate) fn tracked(tables: &EngineTables, id: &str) -> Result<Option<Tracked>> {
    Ok(row(core_ref(tables)?, id).map(|row| Tracked {
        content: row.content,
        category: row.category,
        tags: row.tags,
        metadata: row.metadata,
        sensitive: Some(row.sensitive),
        project: Some(row.project),
    }))
}

/// Memory `id`'s importance columns, unless it is missing or deleted.
pub(crate) fn importance(tables: &EngineTables, id: &str) -> Result<Option<Importance>> {
    Ok(row(core_ref(tables)?, id)
        .filter(|row| row.deleted_at.is_none())
        .map(|row| Importance {
            access_count: row.access_count,
            base_weight: row.base_weight,
            vitality: row.vitality,
        }))
}

/// Memory `id`, unless it is missing or deleted.
pub(crate) fn get_live(tables: &EngineTables, id: &str) -> Result<Option<Memory>> {
    Ok(row(core_ref(tables)?, id)
        .filter(|row| row.deleted_at.is_none())
        .map(|row| row.to_memory()))
}

/// What `Memories::list_page` selects: the total, and the page, newest
/// first by the `created_at` text, ties by id descending.
pub(crate) fn list_page(
    tables: &EngineTables,
    filter: &ListFilter,
    limit: usize,
    offset: usize,
) -> Result<(usize, Vec<Memory>)> {
    let core = core_ref(tables)?;
    // Newest first, ties by id descending: the listing index's order reversed.
    let mut total = 0;
    let mut ids: Vec<&str> = Vec::new();
    for key in core.tags.listing.values().rev() {
        if !key.admitted_by(filter) || !filter.tags.iter().all(|t| core.tags.has(t, &key.id)) {
            continue;
        }
        if total >= offset && ids.len() < limit {
            ids.push(&key.id);
        }
        total += 1;
    }
    // Only the page's rows are read.
    let page = ids
        .into_iter()
        .filter_map(|id| row(core, id))
        .map(|row| row.to_memory())
        .collect();
    Ok((total, page))
}

/// What `Memories::of_type_page` selects: live memories of `memory_type`,
/// oldest first, ties by id, with the first 500 characters of the content
/// as SQLite's `substr` takes them.
pub(crate) fn of_type_page(
    tables: &EngineTables,
    memory_type: &str,
    limit: usize,
) -> Result<(usize, Vec<UnclassifiedMemory>)> {
    let mut rows: Vec<MemoryRow> = rows(core_ref(tables)?)
        .filter(|row| row.deleted_at.is_none() && row.memory_type == memory_type)
        // A dialog is never retyped (`crate::dialog`), so offering one would
        // only ask for a classification that is then refused.
        .filter(|row| row.category != crate::models::DIALOG_CATEGORY)
        .collect();
    rows.sort_by(|a, b| (&a.created_at, &a.id).cmp(&(&b.created_at, &b.id)));
    let total = rows.len();
    let page = rows
        .into_iter()
        .take(limit)
        .map(|row| UnclassifiedMemory {
            tags: serde_json::from_str(&row.tags).unwrap_or_default(),
            content_snippet: row.content.chars().take(500).collect(),
            id: row.id,
            category: row.category,
        })
        .collect();
    Ok((total, page))
}

/// The keys of every full-text hit for `phrases` with its BM25 score, best
/// first, ties by key (a row's key is its id). No row is read.
fn ranked_keys(core: &CoreTables, phrases: &[String]) -> Vec<(String, f64)> {
    let query = Query::any_of(phrases.iter().map(String::as_str));
    let mut hits: Vec<(String, f64)> = core
        .search
        .search(&query)
        .into_iter()
        .map(|hit| (hit.key, hit.score))
        .collect();
    hits.sort_by(|(a, x), (b, y)| x.total_cmp(y).then_with(|| a.cmp(b)));
    hits
}

/// Every live, unsuperseded row matching any of `phrases`, with its BM25
/// score, best first, ties by id: `memories_fts MATCH … ORDER BY bm25()`.
/// Lazy: a row is read only when the caller asks for it, so a caller that
/// stops early never loads the rest (a hit set can hold every dialog).
fn ranked<'a>(
    core: &'a CoreTables,
    phrases: &[String],
) -> impl Iterator<Item = (MemoryRow, f64)> + 'a {
    ranked_keys(core, phrases)
        .into_iter()
        .filter_map(move |(key, score)| Some((row(core, &key)?, score)))
        .filter(|(row, _)| row.is_live())
}

/// What `Memories::keyword_hits` selects. Effective vitality is computed as
/// of one instant for the whole search, where SQLite reads the clock per
/// row.
pub(crate) fn keyword_hits(
    tables: &EngineTables,
    phrases: &[String],
    filter: &KeywordFilter,
    limit: usize,
    skip: &dyn Fn(&Memory) -> bool,
) -> Result<Vec<(Memory, f64)>> {
    let now = chrono::Utc::now();
    Ok(ranked(core_ref(tables)?, phrases)
        .filter(|(row, _)| row.admits(filter))
        .map(|(row, score)| (row.to_memory(), score))
        .filter(|(memory, _)| filter.narrowing.admits(memory) && !skip(memory))
        .filter(|(memory, _)| filter.vital_enough(memory, now))
        .take(limit)
        .collect())
}

/// What `Memories::window_hits` selects: every live, unsuperseded row
/// `filter` admits, newest first on the window's timestamp (ties by id).
pub(crate) fn window_hits(tables: &EngineTables, filter: &KeywordFilter) -> Result<Vec<Memory>> {
    let hits: Vec<MemoryRow> = rows(core_ref(tables)?)
        .filter(|row| row.is_live() && row.admits(filter))
        .collect();
    Ok(newest_in_window(hits, filter))
}

/// `admitted` (rows `filter` already admits) ordered newest first on the
/// window's timestamp, ties by id, then held to the narrowing and vitality
/// floor: the tail of `window_hits` both backends share. Each row's key is
/// read once, so its metadata is parsed at most once.
pub(crate) fn newest_in_window(admitted: Vec<MemoryRow>, filter: &KeywordFilter) -> Vec<Memory> {
    let now = chrono::Utc::now();
    let mut keyed: Vec<(Option<chrono::DateTime<chrono::Utc>>, MemoryRow)> = admitted
        .into_iter()
        .map(|row| {
            let key = filter
                .window
                .sort_key(&row.created_at, &row.updated_at, || row.occurred_at());
            (key, row)
        })
        .collect();
    keyed.sort_by(|(ka, a), (kb, b)| kb.cmp(ka).then_with(|| a.id.cmp(&b.id)));
    keyed
        .into_iter()
        .map(|(_, row)| row.to_memory())
        .filter(|memory| filter.narrowing.admits(memory))
        .filter(|memory| filter.vital_enough(memory, now))
        .collect()
}

pub(crate) fn sensitive_ids(tables: &EngineTables) -> Result<HashSet<String>> {
    Ok(rows(core_ref(tables)?)
        .filter(|row| row.sensitive)
        .map(|row| row.id)
        .collect())
}

pub(crate) fn quarantined_ids(tables: &EngineTables) -> Result<HashSet<String>> {
    Ok(rows(core_ref(tables)?)
        .filter(|row| row.deleted_at.is_none() && row.quarantined())
        .map(|row| row.id)
        .collect())
}

/// What `Memories::keyword_page_with` selects. `linked` holds the ids of
/// the memories linked to the filter's entity, read from SQLite.
pub(crate) fn keyword_page(
    tables: &EngineTables,
    phrases: &[String],
    filter: &PageFilter,
    dialogs: Option<&[String]>,
    linked: &HashSet<String>,
    limit: usize,
    offset: usize,
) -> Result<(usize, Vec<Memory>)> {
    let core = core_ref(tables)?;
    let candidates: Vec<MemoryRow> = if phrases.is_empty() {
        let mut rows: Vec<MemoryRow> = rows(core).filter(MemoryRow::is_live).collect();
        rows.sort_by(|a, b| (&b.created_at, &b.id).cmp(&(&a.created_at, &a.id)));
        rows
    } else {
        ranked(core, phrases).map(|(row, _)| row).collect()
    };
    let tagged = |key: &PageKey| filter.tags.iter().all(|tag| core.tags.has(tag, &key.id));
    let keep = |key: &PageKey| filter.keeps(key, linked) && tagged(key);
    // The engine hands out whole records only: each is dropped for its key
    // at once, so at most one dialog's text is held while counting.
    let candidates = by_fields(candidates, dialogs.map(|_| phrases));
    let matched: HashSet<String> = candidates.iter().map(|row| row.id.clone()).collect();
    let keys = dialogs
        .unwrap_or_default()
        .iter()
        .filter(|id| !matched.contains(*id))
        .filter_map(|id| row(core, id))
        .filter(MemoryRow::is_live)
        .map(|row| PageKey::of(&row));
    let (total, page) = merged_page(candidates, keys, &keep, limit, offset);
    Ok((total, hydrate(page, &mut |id| Ok(row(core, id)))?))
}

/// What `Memories::unannotated_page` selects: live, unsuperseded memories
/// that are not a dialog or a skeleton and have neither a triple part nor an
/// entity link, newest first, ties by id descending.
pub(crate) fn unannotated_page(
    tables: &EngineTables,
    limit: usize,
) -> Result<(usize, Vec<UnannotatedMemory>)> {
    let core = core_ref(tables)?;
    let mut rows: Vec<MemoryRow> = rows(core)
        .filter(|row| row.is_live())
        .filter(|row| !matches!(row.category.as_str(), "dialog" | "skeleton"))
        .filter(|row| row.subject.is_none() && row.predicate.is_none() && row.object.is_none())
        .filter(|row| !super::graph::has_links(core, &row.id))
        .collect();
    rows.sort_by(|a, b| (&b.created_at, &b.id).cmp(&(&a.created_at, &a.id)));
    let total = rows.len();
    let page = rows
        .into_iter()
        .take(limit)
        .map(|row| UnannotatedMemory {
            content_snippet: row.content.chars().take(500).collect(),
            tags: serde_json::from_str(&row.tags).unwrap_or_default(),
            memory_type: row.memory_type,
            id: row.id,
            category: row.category,
        })
        .collect();
    Ok((total, page))
}

/// Rebuild the derived indexes from the rows.
pub(crate) fn rebuild(tables: &mut EngineTables) -> Result<()> {
    let core = core_mut(tables)?;
    let (search, tags) = index_all(&core.memories);
    core.search = search;
    core.tags = tags;
    Ok(())
}

impl MemoryStore for EngineTables {
    fn insert(&mut self, row: &NewMemory) -> Result<()> {
        insert(self, row)
    }

    fn insert_or_ignore(&mut self, row: &NewMemory) -> Result<bool> {
        insert_or_ignore(self, row)
    }

    fn upsert_synced(&mut self, row: &NewMemory) -> Result<()> {
        upsert_synced(self, row)
    }

    fn sync_view(&self, id: &str) -> Result<Option<SyncView>> {
        sync_view(self, id)
    }

    fn set_tags_and_metadata(&mut self, id: &str, tags: &[String], metadata: &Value) -> Result<()> {
        set_tags_and_metadata(self, id, tags, metadata)
    }

    fn set_superseded_by(
        &mut self,
        id: &str,
        superseded_by: &str,
        updated_at: Option<&str>,
    ) -> Result<()> {
        set_superseded_by(self, id, superseded_by, updated_at)
    }

    fn supersede_import(
        &mut self,
        old_import_id: &str,
        new_import_id: &str,
        updated_at: &str,
    ) -> Result<usize> {
        supersede_import(self, old_import_id, new_import_id, updated_at)
    }

    fn delete_capture_category(&mut self, capture_id: &str, category: &str) -> Result<usize> {
        delete_capture_category(self, capture_id, category)
    }

    fn set_merged(
        &mut self,
        id: &str,
        content: &str,
        access_count: i64,
        tags: &[String],
        updated_at: &str,
    ) -> Result<()> {
        set_merged(self, id, content, access_count, tags, updated_at)
    }

    fn set_vitality(&mut self, id: &str, vitality: f64, status: &str) -> Result<()> {
        set_vitality(self, id, vitality, status)
    }

    fn set_dialog_body(&mut self, id: &str, content: &str, metadata: &Value) -> Result<()> {
        set_dialog_body(self, id, content, metadata)
    }

    fn access_inputs(&self, ids: &[String]) -> Result<Vec<AccessInputs>> {
        access_inputs(self, ids)
    }

    fn record_access(
        &mut self,
        id: &str,
        accessed_at: &str,
        access_count: i64,
        vitality: f64,
        status: &str,
    ) -> Result<()> {
        record_access(self, id, accessed_at, access_count, vitality, status)
    }

    fn live_triples_except(&self, except_id: &str) -> Result<Vec<Triple>> {
        live_triples_except(self, except_id)
    }

    fn live_created_after(
        &self,
        cutoff: &str,
        after_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<CreatedMemory>> {
        live_created_after(self, cutoff, after_id, limit)
    }

    fn count_live_created_after(&self, cutoff: &str, after_id: Option<&str>) -> Result<usize> {
        count_live_created_after(self, cutoff, after_id)
    }

    fn get_many(&self, ids: &[String]) -> Result<Vec<Memory>> {
        get_many(self, ids)
    }

    fn exists(&self, id: &str) -> Result<bool> {
        exists(self, id)
    }

    fn sensitivity(&self, id: &str) -> Result<Option<bool>> {
        sensitivity(self, id)
    }

    fn exportable(
        &self,
        include_deleted: bool,
        category: Option<&str>,
        tags: &[String],
    ) -> Result<Vec<Memory>> {
        exportable(self, include_deleted, category, tags)
    }

    fn all_live(&self) -> Result<Vec<Memory>> {
        all_live(self)
    }

    fn live_of_type(&self, memory_type: &str) -> Result<Vec<Memory>> {
        live_of_type(self, memory_type)
    }

    fn ever_of_type(&self, memory_type: &str) -> Result<Vec<Memory>> {
        ever_of_type(self, memory_type)
    }

    fn ever_holding(&self, key: &str) -> Result<Vec<Memory>> {
        ever_holding(self, key)
    }

    fn with_predicate_prefix(&self, prefix: &str) -> Result<Vec<Memory>> {
        with_predicate_prefix(self, prefix)
    }

    fn get_live(&self, id: &str) -> Result<Option<Memory>> {
        get_live(self, id)
    }

    fn list_page(
        &self,
        filter: &ListFilter,
        limit: usize,
        offset: usize,
    ) -> Result<(usize, Vec<Memory>)> {
        list_page(self, filter, limit, offset)
    }

    fn apply_edit(&mut self, id: &str, edit: &MemoryEdit) -> Result<()> {
        apply_edit(self, id, edit)
    }

    fn empty_tombstones(&mut self) -> Result<usize> {
        empty_tombstones(self)
    }

    fn delete_live(&mut self, id: &str, tombstone_at: Option<&str>) -> Result<bool> {
        delete_live(self, id, tombstone_at)
    }

    fn of_type_page(
        &self,
        memory_type: &str,
        limit: usize,
    ) -> Result<(usize, Vec<UnclassifiedMemory>)> {
        of_type_page(self, memory_type, limit)
    }

    fn keyword_hits(
        &self,
        phrases: &[String],
        filter: &KeywordFilter,
        limit: usize,
    ) -> Result<Vec<(Memory, f64)>> {
        self.keyword_hits_skipping(phrases, filter, limit, &|_| false)
    }

    fn keyword_hits_skipping(
        &self,
        phrases: &[String],
        filter: &KeywordFilter,
        limit: usize,
        skip: &dyn Fn(&Memory) -> bool,
    ) -> Result<Vec<(Memory, f64)>> {
        if phrases.is_empty() {
            return Ok(Vec::new());
        }
        keyword_hits(self, phrases, filter, limit, skip)
    }

    fn window_hits(&self, filter: &KeywordFilter) -> Result<Vec<Memory>> {
        window_hits(self, filter)
    }

    fn sensitive_ids(&self) -> Result<HashSet<String>> {
        sensitive_ids(self)
    }

    fn quarantined_ids(&self) -> Result<HashSet<String>> {
        quarantined_ids(self)
    }

    fn keyword_page(
        &self,
        phrases: &[String],
        filter: &PageFilter,
        limit: usize,
        offset: usize,
    ) -> Result<(usize, Vec<Memory>)> {
        self.keyword_page_with(phrases, filter, None, limit, offset)
    }

    fn keyword_page_with(
        &self,
        phrases: &[String],
        filter: &PageFilter,
        dialogs: Option<&[String]>,
        limit: usize,
        offset: usize,
    ) -> Result<(usize, Vec<Memory>)> {
        let linked = match &filter.entity {
            Some(scope) => super::graph::linked_ids(self, &scope.id)?,
            None => HashSet::new(),
        };
        keyword_page(self, phrases, filter, dialogs, &linked, limit, offset)
    }

    fn unannotated_page(&self, limit: usize) -> Result<(usize, Vec<UnannotatedMemory>)> {
        unannotated_page(self, limit)
    }

    fn with_code_refs(&self) -> Result<Vec<(String, String, String)>> {
        with_code_refs(self)
    }

    fn with_valid_until(&self) -> Result<Vec<(String, String, String)>> {
        with_valid_until(self)
    }

    fn capture_links(&self, id: &str) -> Result<(Vec<String>, Vec<String>)> {
        capture_links(self, id)
    }

    fn set_ingest_marker(&mut self, doc_id: &str, marker: &str) -> Result<usize> {
        set_ingest_marker(self, doc_id, marker)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusty_multimodal_db_engine::fulltext::Query;

    const T1: &str = "2026-09-26T00:00:00+00:00";
    const T2: &str = "2026-09-27T00:00:00+00:00";

    fn hits(tables: &EngineTables, term: &str) -> Vec<String> {
        let mut ids: Vec<String> = core_ref(tables)
            .unwrap()
            .search
            .search(&Query::any_of([term]))
            .into_iter()
            .map(|hit| hit.key)
            .collect();
        ids.sort();
        ids
    }

    fn outbox_ops(tables: &EngineTables) -> Vec<(String, String)> {
        outbox::entries(core_ref(tables).unwrap())
            .into_iter()
            .map(|e| (e.memory_id, e.operation))
            .collect()
    }

    #[test]
    fn the_indexes_follow_a_memory_through_update_and_delete() {
        let mut tables = EngineTables::open_temporary().unwrap();
        let mut new = NewMemory::new("a", "quokka", T1);
        new.tags = vec!["red".to_string()];
        insert(&mut tables, &new).unwrap();
        assert_eq!(hits(&tables, "quokka"), ["a"]);
        assert!(core_ref(&tables).unwrap().tags.has("red", "a"));

        set_merged(&mut tables, "a", "wombat", 2, &["blue".to_string()], T2).unwrap();
        assert!(hits(&tables, "quokka").is_empty());
        assert_eq!(hits(&tables, "wombat"), ["a"]);
        let core = core_ref(&tables).unwrap();
        assert!(!core.tags.has("red", "a"));
        assert!(core.tags.has("blue", "a"));

        write(&mut tables, "a", Origin::Local, |_| Ok(Edit::Delete)).unwrap();
        assert!(hits(&tables, "wombat").is_empty());
        assert!(!core_ref(&tables).unwrap().tags.has("blue", "a"));
    }

    #[test]
    fn only_live_rows_are_in_the_full_text_index() {
        let mut tables = EngineTables::open_temporary().unwrap();
        for id in ["live", "superseded", "deleted"] {
            insert(&mut tables, &NewMemory::new(id, "quokka", T1)).unwrap();
        }
        set_superseded_by(&mut tables, "superseded", "live", Some(T2)).unwrap();
        assert!(delete_live(&mut tables, "deleted", Some(T2)).unwrap());
        assert_eq!(hits(&tables, "quokka"), ["live"]);
        assert_eq!(core_ref(&tables).unwrap().search.len(), 1);

        // A superseded row brought back is searchable again.
        let revive = MemoryEdit {
            clear_superseded: true,
            updated_at: T2.to_string(),
            ..MemoryEdit::default()
        };
        apply_edit(&mut tables, "superseded", &revive).unwrap();
        assert_eq!(hits(&tables, "quokka"), ["live", "superseded"]);

        // The rebuild at open indexes the same rows as the writes did.
        rebuild(&mut tables).unwrap();
        assert_eq!(hits(&tables, "quokka"), ["live", "superseded"]);
    }

    #[test]
    fn a_list_page_counts_and_pages_newest_first_through_edits_and_rebuild() {
        let mut tables = EngineTables::open_temporary().unwrap();
        for (id, at) in [
            ("a", "2026-09-01T00:00:00+00:00"),
            ("b", T1),
            ("c", T1),
            ("d", T2),
        ] {
            insert(&mut tables, &NewMemory::new(id, "quokka", at)).unwrap();
        }
        assert!(delete_live(&mut tables, "d", Some(T2)).unwrap());
        let ids = |tables: &EngineTables, limit, offset| {
            let (total, page) = list_page(tables, &ListFilter::default(), limit, offset).unwrap();
            (total, page.into_iter().map(|m| m.id).collect::<Vec<_>>())
        };
        assert_eq!(ids(&tables, 2, 0), (3, vec!["c".into(), "b".into()]));
        assert_eq!(ids(&tables, 2, 2), (3, vec!["a".into()]));
        assert_eq!(ids(&tables, 2, 9), (3, Vec::new()));
        rebuild(&mut tables).unwrap();
        assert_eq!(ids(&tables, 2, 0), (3, vec!["c".into(), "b".into()]));
    }

    #[test]
    fn the_listing_index_counts_undeleted_rows_through_every_change() {
        let mut tables = EngineTables::open_temporary().unwrap();
        for id in ["a", "b", "c"] {
            insert(&mut tables, &NewMemory::new(id, "quokka", T1)).unwrap();
        }
        set_superseded_by(&mut tables, "b", "a", Some(T2)).unwrap();
        assert_eq!(core_ref(&tables).unwrap().tags.undeleted(), 3);
        assert!(delete_live(&mut tables, "c", Some(T2)).unwrap());
        assert_eq!(core_ref(&tables).unwrap().tags.undeleted(), 2);
        rebuild(&mut tables).unwrap();
        assert_eq!(core_ref(&tables).unwrap().tags.undeleted(), 2);
    }

    #[test]
    fn keyword_hits_stop_at_the_limit_past_raw_rows() {
        let mut tables = EngineTables::open_temporary().unwrap();
        for i in 0..5 {
            let mut raw = NewMemory::new(format!("raw{i}"), "quokka quokka quokka", T1);
            raw.category = "dialog".to_string();
            insert(&mut tables, &raw).unwrap();
        }
        for id in ["x", "y", "z"] {
            insert(&mut tables, &NewMemory::new(id, "quokka", T1)).unwrap();
        }
        let filter = KeywordFilter {
            exclude_raw: true,
            ..Default::default()
        };
        let found = keyword_hits(&tables, &["quokka".into()], &filter, 2, &|_| false).unwrap();
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|(m, _)| m.category != "dialog"));
    }

    #[test]
    fn tags_are_what_json_each_yields() {
        let row = |tags: &str| MemoryRow {
            tags: tags.to_string(),
            ..MemoryRow::from_new(&NewMemory::new("a", "x", T1))
        };
        assert_eq!(row(r#"["a", 1, "b"]"#).tag_values(), ["a", "b"]);
        assert_eq!(row(r#""solo""#).tag_values(), ["solo"]);
        assert_eq!(row(r#"{"k": "v"}"#).tag_values(), ["v"]);
        assert!(row("not json").tag_values().is_empty());
    }

    #[test]
    fn only_local_edits_that_move_updated_at_are_queued() {
        let mut tables = EngineTables::open_temporary().unwrap();
        outbox::set_flag(&mut tables, "sync_enabled", "1").unwrap();
        insert(&mut tables, &NewMemory::new("local", "x", T1)).unwrap();
        upsert_synced(&mut tables, &NewMemory::new("synced", "y", T1)).unwrap();
        set_vitality(&mut tables, "local", 0.5, "active").unwrap();
        set_superseded_by(&mut tables, "local", "other", Some(T2)).unwrap();
        assert_eq!(
            outbox_ops(&tables),
            [
                ("local".to_string(), "insert".to_string()),
                ("local".to_string(), "update".to_string())
            ]
        );
    }

    #[test]
    fn nothing_is_queued_while_sync_is_off() {
        let mut tables = EngineTables::open_temporary().unwrap();
        insert(&mut tables, &NewMemory::new("a", "x", T1)).unwrap();
        assert!(outbox_ops(&tables).is_empty());
    }

    #[test]
    fn a_failed_edit_writes_nothing() {
        let mut tables = EngineTables::open_temporary().unwrap();
        insert(&mut tables, &NewMemory::new("a", "quokka", T1)).unwrap();
        let failed = update(&mut tables, "a", Origin::Local, |row| {
            row.content = "wombat".to_string();
            Err(engine_error("refused"))
        });
        assert!(failed.is_err());
        assert_eq!(hits(&tables, "quokka"), ["a"]);
        assert_eq!(
            row(core_ref(&tables).unwrap(), "a").unwrap().content,
            "quokka"
        );
    }

    #[test]
    fn the_ingest_marker_is_set_only_on_a_metadata_object() {
        let mut tables = EngineTables::open_temporary().unwrap();
        for (id, metadata) in [
            ("a", serde_json::json!({"k": 1})),
            ("b", serde_json::json!([1])),
        ] {
            let mut new = NewMemory::new(id, "x", T1);
            new.doc_id = Some("doc".to_string());
            new.metadata = metadata;
            insert(&mut tables, &new).unwrap();
        }
        assert_eq!(set_ingest_marker(&mut tables, "doc", "done").unwrap(), 2);
        let core = core_ref(&tables).unwrap();
        let a: Value = serde_json::from_str(&row(core, "a").unwrap().metadata).unwrap();
        assert_eq!(a, serde_json::json!({"k": 1, "ingest": "done"}));
        assert_eq!(row(core, "b").unwrap().metadata, "[1]");
        // The marker is the webhook's stamp, so it credits the writer too.
        assert_eq!(row(core, "a").unwrap().written_by, "importer:webhook");
    }

    #[test]
    fn memories_and_their_outbox_entries_survive_a_reopen() {
        let dir = std::env::temp_dir().join(format!(
            "remind_me_engine_memories_reopen_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        {
            let mut tables = EngineTables::open(&dir).unwrap();
            outbox::set_flag(&mut tables, "sync_enabled", "1").unwrap();
            let mut new = NewMemory::new("a", "quokka", T1);
            new.tags = vec!["red".to_string()];
            insert(&mut tables, &new).unwrap();
        }
        let mut tables = crate::db::engine::reopen(&dir);
        assert_eq!(hits(&tables, "quokka"), ["a"]);
        assert!(core_ref(&tables).unwrap().tags.has("red", "a"));
        insert(&mut tables, &NewMemory::new("b", "x", T1)).unwrap();
        let ids: Vec<i64> = outbox::entries(core_ref(&tables).unwrap())
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(ids.len(), 2);
        assert!(ids[1] > ids[0], "outbox ids keep rising: {ids:?}");
        drop(tables);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod conformance_tests {
    use super::EngineTables;
    crate::db::memories::memory_conformance!(EngineTables::open_temporary().unwrap());
}
