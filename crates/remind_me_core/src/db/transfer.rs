//! Raw row transfer between backends (R4, card #1756).
//!
//! The use-case ports have no "every row" or "insert this row as it is", and
//! a store copy needs both. [`TransferStore`] is that, one [`Group`] at a time:
//! rows leave as JSON objects of their stored columns and arrive exactly as
//! they left. An import is not a write the application made: it queues no
//! outbox entry, records no revision and applies no rule. The groups follow
//! clusters (b) to (d) of `docs/design/sqlite-r4-migration.md`; cluster (d)
//! is the wiki, snapshots, outbox and sync state. Derived data (the wiki's
//! full-text index) is rebuilt by an import, never carried.

use super::backend::BackendLock;
use super::{Result, Store, StoreError};
use serde_json::{Map, Value};

/// One stored row: column name to value.
pub type Row = Map<String, Value>;

/// The table groups a backend can export and import.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Feedback,
    Promotions,
    Associations,
    /// `memory_revisions`: edit history, with the id each revision keeps.
    History,
    /// `reminder_deliveries`.
    Deliveries,
    /// `saved_searches`.
    SavedSearches,
    /// `saved_search_seen`.
    SavedSearchSeen,
    /// `sessions`.
    Sessions,
    /// `chat_imports`.
    ChatImports,
    /// `dbs_imports`.
    DbsImports,
    /// `mempalace_imports`.
    MempalaceImports,
    /// `import_archives`.
    ImportArchives,
    /// `import_archive_spans`.
    ImportArchiveSpans,
    /// `wiki_pages`. The full-text index over them is derived, never copied.
    WikiPages,
    /// `wiki_links`.
    WikiLinks,
    /// `wiki_meta`.
    WikiMeta,
    /// `analytics_snapshots`, with the ids they keep.
    Snapshots,
    /// `sync_outbox`, with the ids it keeps.
    Outbox,
    /// `sync_sends`.
    Sends,
    /// `sync_log`.
    SyncLog,
    /// The sync flags: `flags` in SQLite, `sync_flags` on the engine. Unlike
    /// every other group an import replaces a key already held: opening a
    /// store writes its `sync_enabled` default before a copy can start.
    SyncFlags,
}

/// The type a stored column holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ty {
    Text,
    OptText,
    Int,
    Real,
    /// 0 or 1.
    Flag,
    /// NULL, 0 or 1.
    OptFlag,
}

impl Group {
    /// Every group, in the order a copy moves them.
    pub const ALL: [Group; 21] = [
        Group::Feedback,
        Group::Promotions,
        Group::Associations,
        Group::History,
        Group::Deliveries,
        Group::SavedSearches,
        Group::SavedSearchSeen,
        Group::Sessions,
        Group::ChatImports,
        Group::DbsImports,
        Group::MempalaceImports,
        Group::ImportArchives,
        Group::ImportArchiveSpans,
        Group::WikiPages,
        Group::WikiLinks,
        Group::WikiMeta,
        Group::Snapshots,
        Group::Outbox,
        Group::Sends,
        Group::SyncLog,
        Group::SyncFlags,
    ];

    /// The table a row of this group lives in, as the SQL schema names it.
    #[must_use]
    pub const fn table(self) -> &'static str {
        match self {
            Group::Feedback => "memory_feedback",
            Group::Promotions => "promotions",
            Group::Associations => "memory_associations",
            Group::History => "memory_revisions",
            Group::Deliveries => "reminder_deliveries",
            Group::SavedSearches => "saved_searches",
            Group::SavedSearchSeen => "saved_search_seen",
            Group::Sessions => "sessions",
            Group::ChatImports => "chat_imports",
            Group::DbsImports => "dbs_imports",
            Group::MempalaceImports => "mempalace_imports",
            Group::ImportArchives => "import_archives",
            Group::ImportArchiveSpans => "import_archive_spans",
            Group::WikiPages => "wiki_pages",
            Group::WikiLinks => "wiki_links",
            Group::WikiMeta => "wiki_meta",
            Group::Snapshots => "analytics_snapshots",
            Group::Outbox => "sync_outbox",
            Group::Sends => "sync_sends",
            Group::SyncLog => "sync_log",
            Group::SyncFlags => "flags",
        }
    }

    /// The stored columns of a row, in table order.
    #[must_use]
    pub const fn columns(self) -> &'static [&'static str] {
        match self {
            Group::Feedback => &[
                "id",
                "memory_id",
                "query",
                "query_tokens",
                "signal",
                "magnitude",
                "created_at",
            ],
            Group::Promotions => &["promoted_id", "source_id", "rung", "promoted_at"],
            Group::Associations => &["memory_id_a", "memory_id_b", "weight", "updated_at"],
            Group::History => &[
                "id",
                "memory_id",
                "content",
                "category",
                "tags",
                "metadata",
                "sensitive",
                "edited_at",
                "revision_reason",
                "project",
                "project_known",
            ],
            Group::Deliveries => &["memory_id", "remind_at", "delivered_at"],
            Group::SavedSearches => &[
                "id",
                "name",
                "query",
                "filters",
                "watch",
                "created_at",
                "updated_at",
            ],
            Group::SavedSearchSeen => &["saved_search_id", "memory_id", "first_seen_at"],
            Group::Sessions => &[
                "session_id",
                "client",
                "project",
                "cwd",
                "git_branch",
                "started_at",
                "ended_at",
                "start_sha",
                "end_sha",
                "summary_memory_id",
                "work_log_memory_id",
                "node_id",
            ],
            Group::ChatImports => &["import_id", "filename", "hash", "imported_at", "stats"],
            Group::DbsImports => &[
                "dbs_source",
                "external_id",
                "memory_id",
                "content_hash",
                "imported_at",
            ],
            Group::MempalaceImports => &["drawer_id", "memory_id", "imported_at"],
            Group::ImportArchives => &[
                "import_id",
                "hash",
                "filename",
                "archive_path",
                "byte_len",
                "archived_at",
            ],
            Group::ImportArchiveSpans => &["memory_id", "import_id", "byte_start", "byte_end"],
            Group::WikiPages => &["slug", "title", "content", "summary", "mtime", "updated_at"],
            Group::WikiLinks => &["src_slug", "dst_slug", "dst_title", "position"],
            Group::WikiMeta | Group::SyncFlags => &["key", "value"],
            Group::Snapshots => &[
                "id",
                "day",
                "captured_at",
                "total_memories",
                "vitality_buckets",
                "category_counts",
            ],
            Group::Outbox => &[
                "id",
                "memory_id",
                "operation",
                "payload",
                "created_at",
                "sent_at",
            ],
            Group::Sends => &["remote_id", "outbox_id", "sent_at"],
            Group::SyncLog => &[
                "remote_id",
                "last_pull",
                "last_push",
                "last_pull_id",
                "last_attempt_at",
                "last_push_at",
                "last_pull_at",
                "last_pull_seq",
            ],
        }
    }

    /// The type of `column`.
    #[must_use]
    pub fn ty(self, column: &str) -> Ty {
        match (self, column) {
            (Group::Feedback, "magnitude") | (Group::WikiPages, "mtime") => Ty::Real,
            (Group::Associations, "weight")
            | (Group::History, "id")
            | (Group::ImportArchives, "byte_len")
            | (Group::ImportArchiveSpans, "byte_start" | "byte_end")
            | (Group::WikiLinks, "position")
            | (Group::Snapshots, "id" | "total_memories")
            | (Group::Outbox, "id")
            | (Group::Sends, "outbox_id")
            | (Group::SyncLog, "last_pull_seq") => Ty::Int,
            (Group::SavedSearches, "watch") => Ty::Flag,
            (
                Group::Sessions,
                "project" | "cwd" | "git_branch" | "ended_at" | "start_sha" | "end_sha"
                | "summary_memory_id" | "work_log_memory_id" | "node_id",
            ) => Ty::OptText,
            (Group::History, "sensitive") => Ty::OptFlag,
            (Group::History, "project_known") => Ty::Flag,
            (Group::History, "revision_reason" | "project") => Ty::OptText,
            _ => Ty::Text,
        }
    }

    /// The columns that make a row's key, which no two rows share.
    #[must_use]
    pub const fn key(self) -> &'static [&'static str] {
        match self {
            Group::Feedback => &["id"],
            Group::Promotions => &["promoted_id", "source_id"],
            Group::Associations => &["memory_id_a", "memory_id_b"],
            Group::History => &["id"],
            Group::Deliveries => &["memory_id", "remind_at"],
            Group::SavedSearches => &["id"],
            Group::SavedSearchSeen => &["saved_search_id", "memory_id"],
            Group::Sessions => &["session_id"],
            Group::ChatImports => &["import_id"],
            Group::DbsImports => &["dbs_source", "external_id"],
            Group::MempalaceImports => &["drawer_id"],
            Group::ImportArchives => &["import_id"],
            Group::ImportArchiveSpans => &["memory_id"],
            Group::WikiPages => &["slug"],
            Group::WikiLinks => &["src_slug", "dst_slug"],
            Group::WikiMeta | Group::SyncFlags => &["key"],
            Group::Snapshots | Group::Outbox => &["id"],
            Group::Sends => &["remote_id", "outbox_id"],
            Group::SyncLog => &["remote_id"],
        }
    }
}

/// The order rows export in: by key, integer keys numerically.
pub(crate) fn key_of(group: Group, row: &Row) -> Vec<(i64, String)> {
    group
        .key()
        .iter()
        .map(|c| match &row[*c] {
            Value::Number(n) => (n.as_i64().unwrap_or(0), String::new()),
            other => (0, other.as_str().unwrap_or_default().to_string()),
        })
        .collect()
}

/// What a backend must offer for [`Group`]s (ADR-0035). [`conformance`]
/// holds the behaviour every implementation must show.
pub trait TransferStore {
    /// Call `visit` with every stored row of `group`, ordered by key, one at
    /// a time. Stops at the first error `visit` returns.
    ///
    /// # Errors
    ///
    /// The backend's error, or `visit`'s.
    fn export_rows(&self, group: Group, visit: &mut dyn FnMut(Row) -> Result<()>) -> Result<()>;

    /// Store `row` exactly as exported. A key already held (except a
    /// [`Group::SyncFlags`] one, which is replaced), a missing or extra
    /// column, or a value of the wrong type is refused.
    ///
    /// # Errors
    ///
    /// [`StoreError::Invalid`] for a row that is not a row of `group`, or the
    /// backend's error.
    fn import_row(&mut self, group: Group, row: &Row) -> Result<()>;
}

/// Reject a row that is not a well-formed row of `group`: exactly its
/// columns, each of the stored type, with the table's own rules (a feedback
/// signal is `helpful` or `unhelpful`). Both backends call this first, so
/// they refuse the same rows.
pub(crate) fn validate(group: Group, row: &Row) -> Result<()> {
    let columns = group.columns();
    if row.len() != columns.len() || !columns.iter().all(|c| row.contains_key(*c)) {
        return Err(StoreError::Invalid(format!(
            "a {group:?} row carries exactly {columns:?}; got {:?}",
            row.keys().collect::<Vec<_>>()
        )));
    }
    for column in columns {
        let v = &row[*column];
        let flag = |v: &Value| matches!(v.as_i64(), Some(0 | 1));
        let ok = match group.ty(column) {
            Ty::Text => v.is_string(),
            Ty::OptText => v.is_string() || v.is_null(),
            // A real, as stored: an integer would come back as a float.
            Ty::Real => v.is_f64(),
            Ty::Int => v.is_i64(),
            Ty::Flag => flag(v),
            Ty::OptFlag => v.is_null() || flag(v),
        };
        if !ok {
            return Err(StoreError::Invalid(format!(
                "{group:?} column {column} has the wrong type: {v}"
            )));
        }
    }
    if group == Group::History && row["project_known"] == 0 && !row["project"].is_null() {
        return Err(StoreError::Invalid(
            "a revision with an unknown project cannot name one".into(),
        ));
    }
    if group == Group::Feedback && !matches!(text(row, "signal")?, "helpful" | "unhelpful") {
        return Err(StoreError::Invalid(format!(
            "feedback signal {} is neither helpful nor unhelpful",
            row["signal"]
        )));
    }
    Ok(())
}

pub(crate) fn text<'r>(row: &'r Row, column: &str) -> Result<&'r str> {
    row.get(column)
        .and_then(Value::as_str)
        .ok_or_else(|| StoreError::Invalid(format!("column {column} must be text")))
}

#[cfg(feature = "engine")]
pub(crate) fn int(row: &Row, column: &str) -> Result<i64> {
    row.get(column)
        .and_then(Value::as_i64)
        .ok_or_else(|| StoreError::Invalid(format!("column {column} must be an integer")))
}

/// The row groups of a [`Store`], one locked call at a time.
pub struct Transfer<'c> {
    backend: &'c BackendLock,
}

impl<'c> Transfer<'c> {
    pub fn new(store: &'c Store<'_>) -> Self {
        Self {
            backend: store.backend(),
        }
    }

    /// See [`TransferStore::export_rows`].
    pub fn export_rows(
        &self,
        group: Group,
        visit: &mut dyn FnMut(Row) -> Result<()>,
    ) -> Result<()> {
        TransferStore::export_rows(&*self.backend.lock()?, group, visit)
    }

    /// See [`TransferStore::import_row`].
    pub fn import_row(&self, group: Group, row: &Row) -> Result<()> {
        TransferStore::import_row(&mut *self.backend.lock()?, group, row)
    }
}

/// The behaviour every [`TransferStore`] must show, run against each
/// backend by [`transfer_conformance`].
#[doc(hidden)]
pub mod conformance {
    use super::{Group, Row, TransferStore};
    use serde_json::{json, Value};

    /// Two distinct sample rows of `group`.
    pub fn rows(group: Group) -> Vec<Row> {
        let object = |v: Value| match v {
            Value::Object(m) => m,
            _ => unreachable!(),
        };
        match group {
            Group::Feedback => vec![
                object(
                    json!({"id": "f2", "memory_id": "m1", "query": "Q two", "query_tokens": "q two",
                    "signal": "unhelpful", "magnitude": 0.25, "created_at": "2026-12-01T00:00:00+00:00"}),
                ),
                object(
                    json!({"id": "f1", "memory_id": "m1", "query": "Q one", "query_tokens": "q one",
                    "signal": "helpful", "magnitude": 1.0, "created_at": "2026-12-02T00:00:00+00:00"}),
                ),
            ],
            Group::Promotions => vec![
                object(
                    json!({"promoted_id": "p2", "source_id": "s1", "rung": "fact",
                    "promoted_at": "2026-12-01T00:00:00+00:00"}),
                ),
                object(
                    json!({"promoted_id": "p1", "source_id": "s2", "rung": "scenario",
                    "promoted_at": "2026-12-02T00:00:00+00:00"}),
                ),
            ],
            Group::Associations => vec![
                object(
                    json!({"memory_id_a": "m2", "memory_id_b": "m3", "weight": 4,
                    "updated_at": "2026-12-01T00:00:00+00:00"}),
                ),
                object(
                    json!({"memory_id_a": "m1", "memory_id_b": "m2", "weight": 1,
                    "updated_at": "2026-12-02T00:00:00+00:00"}),
                ),
            ],
            Group::History => vec![
                object(
                    json!({"id": 9, "memory_id": "m1", "content": "second", "category": "note",
                    "tags": "[\"a\"]", "metadata": "{}", "sensitive": 1,
                    "edited_at": "2026-12-02T00:00:00+00:00", "revision_reason": "fix",
                    "project": "mill", "project_known": 1}),
                ),
                object(
                    json!({"id": 3, "memory_id": "m1", "content": "first", "category": "note",
                    "tags": "[]", "metadata": "{}", "sensitive": null,
                    "edited_at": "2026-12-01T00:00:00+00:00", "revision_reason": null,
                    "project": null, "project_known": 0}),
                ),
                object(
                    json!({"id": 12, "memory_id": "m2", "content": "cleared", "category": "fact",
                    "tags": "[]", "metadata": "{}", "sensitive": 0,
                    "edited_at": "2026-12-03T00:00:00+00:00", "revision_reason": null,
                    "project": null, "project_known": 1}),
                ),
            ],
            Group::Deliveries => vec![
                object(
                    json!({"memory_id": "m2", "remind_at": "2026-12-05T00:00:00+00:00",
                    "delivered_at": "2026-12-05T00:01:00+00:00"}),
                ),
                object(
                    json!({"memory_id": "m1", "remind_at": "2026-12-06T00:00:00+00:00",
                    "delivered_at": "2026-12-06T00:01:00+00:00"}),
                ),
            ],
            Group::SavedSearches => vec![
                object(
                    json!({"id": "ss2", "name": "second", "query": "q2", "filters": "{}",
                    "watch": 1, "created_at": "2026-12-01T00:00:00+00:00",
                    "updated_at": "2026-12-02T00:00:00+00:00"}),
                ),
                object(
                    json!({"id": "ss1", "name": "first", "query": "q1", "filters": "{\"k\":1}",
                    "watch": 0, "created_at": "2026-12-01T00:00:00+00:00",
                    "updated_at": "2026-12-01T00:00:00+00:00"}),
                ),
            ],
            Group::SavedSearchSeen => vec![
                object(json!({"saved_search_id": "ss2", "memory_id": "m1",
                    "first_seen_at": "2026-12-03T00:00:00+00:00"})),
                object(json!({"saved_search_id": "ss1", "memory_id": "m2",
                    "first_seen_at": "2026-12-02T00:00:00+00:00"})),
            ],
            Group::Sessions => vec![
                object(
                    json!({"session_id": "s2", "client": "claude-code", "project": null,
                    "cwd": null, "git_branch": null, "started_at": "2026-12-02T00:00:00+00:00",
                    "ended_at": null, "start_sha": null, "end_sha": null,
                    "summary_memory_id": null, "work_log_memory_id": null, "node_id": null}),
                ),
                object(
                    json!({"session_id": "s1", "client": "web", "project": "mill",
                    "cwd": "/w", "git_branch": "main", "started_at": "2026-12-01T00:00:00+00:00",
                    "ended_at": "2026-12-01T01:00:00+00:00", "start_sha": "aaa", "end_sha": "bbb",
                    "summary_memory_id": "m1", "work_log_memory_id": "m2", "node_id": "n1"}),
                ),
            ],
            Group::ChatImports => vec![
                object(
                    json!({"import_id": "c2", "filename": "b.json", "hash": "h2",
                    "imported_at": "2026-12-02T00:00:00+00:00", "stats": "{\"n\":2}"}),
                ),
                object(
                    json!({"import_id": "c1", "filename": "a.json", "hash": "h1",
                    "imported_at": "2026-12-01T00:00:00+00:00", "stats": "{}"}),
                ),
            ],
            Group::DbsImports => vec![
                object(
                    json!({"dbs_source": "s", "external_id": "e2", "memory_id": "m2",
                    "content_hash": "h2", "imported_at": "2026-12-02T00:00:00+00:00"}),
                ),
                object(
                    json!({"dbs_source": "s", "external_id": "e1", "memory_id": "m1",
                    "content_hash": "h1", "imported_at": "2026-12-01T00:00:00+00:00"}),
                ),
            ],
            Group::MempalaceImports => vec![
                object(json!({"drawer_id": "d2", "memory_id": "m2",
                    "imported_at": "2026-12-02T00:00:00+00:00"})),
                object(json!({"drawer_id": "d1", "memory_id": "m1",
                    "imported_at": "2026-12-01T00:00:00+00:00"})),
            ],
            Group::ImportArchives => vec![
                object(
                    json!({"import_id": "c2", "hash": "h2", "filename": "b.json",
                    "archive_path": "/a/b", "byte_len": 20,
                    "archived_at": "2026-12-02T00:00:00+00:00"}),
                ),
                object(
                    json!({"import_id": "c1", "hash": "h1", "filename": "a.json",
                    "archive_path": "/a/a", "byte_len": 10,
                    "archived_at": "2026-12-01T00:00:00+00:00"}),
                ),
            ],
            Group::ImportArchiveSpans => vec![
                object(
                    json!({"memory_id": "m2", "import_id": "c1", "byte_start": 5,
                    "byte_end": 10}),
                ),
                object(
                    json!({"memory_id": "m1", "import_id": "c1", "byte_start": 0,
                    "byte_end": 5}),
                ),
            ],
            Group::WikiPages => vec![
                object(
                    json!({"slug": "rust", "title": "Rust", "content": "ownership and borrowing",
                    "summary": "s", "mtime": 12.5, "updated_at": "2026-12-02T00:00:00+00:00"}),
                ),
                object(json!({"slug": "go", "title": "Go", "content": "goroutines",
                    "summary": "", "mtime": 0.0, "updated_at": "2026-12-01T00:00:00+00:00"})),
            ],
            Group::WikiLinks => vec![
                object(
                    json!({"src_slug": "rust", "dst_slug": "go", "dst_title": "Go", "position": 1}),
                ),
                object(
                    json!({"src_slug": "go", "dst_slug": "rust", "dst_title": "Rust", "position": 0}),
                ),
            ],
            Group::WikiMeta | Group::SyncFlags => vec![
                object(json!({"key": "sync_enabled", "value": "1"})),
                object(
                    json!({"key": "compile_watermark", "value": "2026-12-01T00:00:00+00:00|m1"}),
                ),
            ],
            Group::Snapshots => vec![
                object(
                    json!({"id": 7, "day": "2026-12-02", "captured_at": "2026-12-02T03:00:00+00:00",
                    "total_memories": 10, "vitality_buckets": "{\"hot\":4}",
                    "category_counts": "{\"note\":10}"}),
                ),
                object(
                    json!({"id": 2, "day": "2026-12-01", "captured_at": "2026-12-01T03:00:00+00:00",
                    "total_memories": 8, "vitality_buckets": "{}", "category_counts": "{}"}),
                ),
            ],
            Group::Outbox => vec![
                object(
                    json!({"id": 9, "memory_id": "m2", "operation": "update", "payload": "{\"a\":1}",
                    "created_at": "2026-12-02T00:00:00.000000+00:00", "sent_at": ""}),
                ),
                object(
                    json!({"id": 4, "memory_id": "m1", "operation": "insert", "payload": "{}",
                    "created_at": "2026-12-01T00:00:00.000000+00:00",
                    "sent_at": "2026-12-01T00:01:00.000000+00:00"}),
                ),
            ],
            Group::Sends => vec![
                object(json!({"remote_id": "r2", "outbox_id": 4,
                    "sent_at": "2026-12-02T00:00:00+00:00"})),
                object(json!({"remote_id": "r1", "outbox_id": 9,
                    "sent_at": "2026-12-01T00:00:00+00:00"})),
            ],
            Group::SyncLog => vec![
                object(
                    json!({"remote_id": "r2", "last_pull": "2026-12-02T00:00:00+00:00",
                    "last_push": "1970-01-01T00:00:00+00:00", "last_pull_id": "x",
                    "last_attempt_at": "2026-12-02T00:00:00+00:00",
                    "last_push_at": "1970-01-01T00:00:00+00:00",
                    "last_pull_at": "2026-12-02T00:00:00+00:00", "last_pull_seq": 41}),
                ),
                object(
                    json!({"remote_id": "r1", "last_pull": "1970-01-01T00:00:00+00:00",
                    "last_push": "1970-01-01T00:00:00+00:00", "last_pull_id": "",
                    "last_attempt_at": "1970-01-01T00:00:00+00:00",
                    "last_push_at": "1970-01-01T00:00:00+00:00",
                    "last_pull_at": "1970-01-01T00:00:00+00:00", "last_pull_seq": -1}),
                ),
            ],
        }
    }

    fn exported(store: &dyn TransferStore, group: Group) -> Vec<Row> {
        let mut out = Vec::new();
        store
            .export_rows(group, &mut |r| {
                out.push(r);
                Ok(())
            })
            .unwrap();
        out
    }

    /// What goes in comes out, every column, ordered by key.
    pub fn export_returns_what_import_stored(store: &mut dyn TransferStore) {
        for group in Group::ALL {
            assert!(exported(store, group).is_empty(), "{group:?} starts empty");
            let mut want = rows(group);
            for row in &want {
                store.import_row(group, row).unwrap();
            }
            want.sort_by_key(|r| super::key_of(group, r));
            assert_eq!(exported(store, group), want, "{group:?}");
        }
    }

    /// A key already held, a row of the wrong shape and a value of the wrong
    /// type are refused, and leave what was stored as it was.
    pub fn a_bad_row_is_refused_and_changes_nothing(store: &mut dyn TransferStore) {
        for group in Group::ALL {
            let good = rows(group).remove(0);
            store.import_row(group, &good).unwrap();
            if group != Group::SyncFlags {
                assert!(
                    store.import_row(group, &good).is_err(),
                    "{group:?} duplicate"
                );
            }

            let mut short = rows(group).remove(1);
            short.remove(group.columns()[group.columns().len() - 1]);
            assert!(store.import_row(group, &short).is_err(), "{group:?} short");

            let mut extra = rows(group).remove(1);
            extra.insert("surprise".into(), json!(1));
            assert!(store.import_row(group, &extra).is_err(), "{group:?} extra");

            let mut typed = rows(group).remove(1);
            let last = group.columns()[group.columns().len() - 1];
            typed.insert(last.into(), json!(true));
            assert!(store.import_row(group, &typed).is_err(), "{group:?} typed");

            assert_eq!(exported(store, group), vec![good], "{group:?} unchanged");
        }
    }

    /// The next revision a backend writes gets an id past every imported one,
    /// and the imported rows keep theirs.
    pub fn history_ids_continue_after_an_import<
        S: TransferStore + crate::db::history::HistoryStore,
    >(
        store: &mut S,
    ) {
        for row in rows(Group::History) {
            store.import_row(Group::History, &row).unwrap();
        }
        let tracked = crate::db::history::Tracked {
            content: "after".into(),
            category: "note".into(),
            tags: "[]".into(),
            metadata: "{}".into(),
            sensitive: Some(false),
            project: Some(None),
        };
        crate::db::history::HistoryStore::insert(
            store,
            "m9",
            &tracked,
            "2026-12-09T00:00:00+00:00",
            None,
        )
        .unwrap();
        let ids: Vec<i64> = exported(store, Group::History)
            .iter()
            .map(|r| r["id"].as_i64().unwrap())
            .collect();
        assert_eq!(ids[..3], [3, 9, 12]);
        assert!(ids[3] > 12, "{ids:?}");
    }

    /// The next snapshot and outbox ids a backend issues clear every imported
    /// one, and an imported `sync_enabled` flag turns queueing on.
    pub fn issued_ids_continue_after_an_import<
        S: TransferStore
            + crate::db::stats::SnapshotStore
            + crate::db::memories::MemoryStore
            + crate::db::outbox::OutboxStore,
    >(
        store: &mut S,
    ) {
        for group in [Group::Snapshots, Group::Outbox, Group::SyncFlags] {
            for row in rows(group) {
                store.import_row(group, &row).unwrap();
            }
        }
        let snapshot = crate::models::AnalyticsSnapshot {
            captured_at: "2026-12-09T03:00:00+00:00".into(),
            total_memories: 1,
            vitality_buckets: Default::default(),
            category_counts: Default::default(),
        };
        assert!(store.insert_snapshot(&snapshot).unwrap() > 7);
        let new = crate::db::memories::NewMemory::new("after", "x", "2026-12-09T00:00:00+00:00");
        crate::db::memories::MemoryStore::insert(store, &new).unwrap();
        let ids: Vec<i64> = exported(store, Group::Outbox)
            .iter()
            .map(|r| r["id"].as_i64().unwrap())
            .collect();
        assert_eq!(ids[..2], [4, 9]);
        assert!(ids.len() > 2 && ids[2] > 9, "{ids:?}");
    }

    /// A flag already held is replaced, so a copy into a store whose open
    /// wrote the `sync_enabled` default still carries the source's value.
    pub fn an_imported_flag_replaces_the_held_one(store: &mut dyn TransferStore) {
        let (mut off, on) = (
            rows(Group::SyncFlags).remove(0),
            rows(Group::SyncFlags).remove(0),
        );
        off.insert("value".into(), json!("0"));
        store.import_row(Group::SyncFlags, &off).unwrap();
        store.import_row(Group::SyncFlags, &on).unwrap();
        assert_eq!(exported(store, Group::SyncFlags), vec![on]);
    }

    /// An imported wiki page is found by the full-text search.
    pub fn an_imported_page_is_searchable<S: TransferStore + crate::db::wiki::WikiStore>(
        store: &mut S,
    ) {
        for row in rows(Group::WikiPages) {
            store.import_row(Group::WikiPages, &row).unwrap();
        }
        let hits = store.search(&["borrowing".to_string()], 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].slug, "rust");
    }

    /// An import inside a transaction that rolls back leaves nothing behind,
    /// whichever backend and group.
    pub fn a_rolled_back_import_leaves_nothing<S: TransferStore + crate::db::backend::Backend>(
        store: &mut S,
    ) {
        for group in Group::ALL {
            store.begin_transaction().unwrap();
            for row in rows(group) {
                store.import_row(group, &row).unwrap();
            }
            assert_eq!(exported(store, group).len(), 3.min(rows(group).len()));
            store.rollback_transaction().unwrap();
            assert!(exported(store, group).is_empty(), "{group:?} survived");
        }
    }

    /// A magnitude is a stored real: an integer would export as a float, so
    /// it is refused rather than changed.
    pub fn feedback_refuses_an_integer_magnitude(store: &mut dyn TransferStore) {
        for magnitude in [json!(1), json!(9_007_199_254_740_993_i64)] {
            let mut row = rows(Group::Feedback).remove(0);
            row.insert("magnitude".into(), magnitude);
            assert!(store.import_row(Group::Feedback, &row).is_err());
        }
        assert!(exported(store, Group::Feedback).is_empty());
    }

    /// Feedback has a two-valued signal: anything else is refused.
    pub fn feedback_refuses_an_unknown_signal(store: &mut dyn TransferStore) {
        let mut row = rows(Group::Feedback).remove(0);
        row.insert("signal".into(), json!("meh"));
        assert!(store.import_row(Group::Feedback, &row).is_err());
        assert!(exported(store, Group::Feedback).is_empty());
    }
}

/// Run the conformance suite against the store `$make` builds.
#[doc(hidden)]
#[macro_export]
macro_rules! transfer_conformance {
    ($make:expr) => {
        use $crate::db::transfer::conformance;

        #[test]
        fn export_returns_what_import_stored() {
            conformance::export_returns_what_import_stored(&mut $make);
        }
        #[test]
        fn a_bad_row_is_refused_and_changes_nothing() {
            conformance::a_bad_row_is_refused_and_changes_nothing(&mut $make);
        }
        #[test]
        fn history_ids_continue_after_an_import() {
            conformance::history_ids_continue_after_an_import(&mut $make);
        }
        #[test]
        fn issued_ids_continue_after_an_import() {
            conformance::issued_ids_continue_after_an_import(&mut $make);
        }
        #[test]
        fn an_imported_flag_replaces_the_held_one() {
            conformance::an_imported_flag_replaces_the_held_one(&mut $make);
        }
        #[test]
        fn an_imported_page_is_searchable() {
            conformance::an_imported_page_is_searchable(&mut $make);
        }
        #[test]
        fn a_rolled_back_import_leaves_nothing() {
            conformance::a_rolled_back_import_leaves_nothing(&mut $make);
        }
        #[test]
        fn feedback_refuses_an_integer_magnitude() {
            conformance::feedback_refuses_an_integer_magnitude(&mut $make);
        }
        #[test]
        fn feedback_refuses_an_unknown_signal() {
            conformance::feedback_refuses_an_unknown_signal(&mut $make);
        }
    };
}
#[doc(hidden)]
pub use crate::transfer_conformance;
