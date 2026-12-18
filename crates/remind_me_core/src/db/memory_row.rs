//! One `memories` row, every column as SQLite stores it: the row type both
//! stores share. `tags` and `metadata` stay JSON text, so a malformed value
//! reads back the same way on either backend, and a nullable column stays an
//! `Option`. Moved out of `db::engine::memories` (card #1756 phase H, D1185),
//! which re-exports it.

use crate::db::memories::{tags_json, KeywordFilter, NewMemory};
use crate::models::Memory;
use crate::sync::TOMBSTONE_CONTENT;
use serde::{Deserialize, Serialize};
use serde_json::Value;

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
    // positional and takes the layout upgrade in [`super::engine::memories_v31`].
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
