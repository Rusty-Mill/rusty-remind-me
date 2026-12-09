//! [`TransferStore`] over the engine's tables.

use super::archives::{ArchiveRecord, SpanRecord};
use super::capture;
use super::core::{Change, CoreTables};
use super::feedback::FeedbackRecord;
use super::imports::{ChatImportRecord, DbsImportRecord, MempalaceImportRecord};
use super::promotions::PromotionRecord;
use super::related::AssociationRecord;
use super::reminders::DeliveryRecord;
use super::revisions::{self, RevisionRecord};
use super::saved_searches::{SavedSearchRow, SeenRow};
use super::sessions::SessionRow;
use super::{core_ref, engine_error, engine_id, micros, pair_engine_id, EngineTables};
use crate::db::transfer::{int, key_of, text, validate, Group, Row, TransferStore};
use crate::db::{Result, StoreError};
use rusty_multimodal_db_engine::generic::query::{AllIds, GetById};
use rusty_multimodal_db_engine::generic::traits::Record;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

/// Every record of `table` as a row of `group`'s stored columns, by key.
fn rows_of<R, T>(table: &T, group: Group) -> Result<Vec<Row>>
where
    R: Record + Serialize,
    T: AllIds<R> + GetById<R>,
{
    let mut rows = Vec::new();
    for record in table.all_ids().into_iter().filter_map(|id| table.get(id)) {
        let Value::Object(mut map) = serde_json::to_value(record).map_err(engine_error)? else {
            return Err(StoreError::Engine("a record is not an object".into()));
        };
        map.retain(|k, _| group.columns().contains(&k.as_str()));
        rows.push(map);
    }
    rows.sort_by_key(|r| key_of(group, r));
    Ok(rows)
}

/// The revisions as rows: the engine's `Option<Option<String>>` project is
/// SQLite's `project` plus `project_known`, and a flag is 0, 1 or NULL.
fn history_rows(tables: &EngineTables) -> Vec<Row> {
    let mut rows: Vec<Row> = tables
        .revisions
        .all_ids()
        .into_iter()
        .filter_map(|id| tables.revisions.get(id))
        .map(|r| {
            let known = r.project.is_some();
            let project = r.project.flatten();
            let Value::Object(row) = serde_json::json!({
                "id": r.id, "memory_id": r.memory_id, "content": r.content,
                "category": r.category, "tags": r.tags, "metadata": r.metadata,
                "sensitive": r.sensitive.map(i64::from), "edited_at": r.edited_at,
                "revision_reason": r.revision_reason, "project": project,
                "project_known": i64::from(known),
            }) else {
                unreachable!("a JSON object literal")
            };
            row
        })
        .collect();
    rows.sort_by_key(|r| key_of(Group::History, r));
    rows
}

/// Store a revision row as the engine keeps it, with the id it came with.
/// Nothing is noted or emitted: an import is not an edit.
fn import_revision(tables: &mut EngineTables, row: &Row) -> Result<()> {
    let id = int(row, "id")?;
    if tables.revisions.get(id).is_some() {
        return Err(StoreError::Invalid(
            "a History row with this key is already stored".into(),
        ));
    }
    let project =
        (int(row, "project_known")? == 1).then(|| row["project"].as_str().map(String::from));
    let edited_at = text(row, "edited_at")?.to_string();
    let record = RevisionRecord {
        id,
        memory_id: text(row, "memory_id")?.to_string(),
        content: text(row, "content")?.to_string(),
        category: text(row, "category")?.to_string(),
        tags: text(row, "tags")?.to_string(),
        metadata: text(row, "metadata")?.to_string(),
        sensitive: row["sensitive"].as_i64().map(|f| f == 1),
        edited_us: micros(&edited_at),
        edited_at,
        revision_reason: row["revision_reason"].as_str().map(String::from),
        project,
    };
    // Page bookkeeping, so an abandoned transaction takes the row back; the
    // result is dropped rather than emitted, as an import is no edit.
    let _unpublished = tables.note(capture::REVISIONS, &id, Some(&record))?;
    tables.revisions.insert(record).map_err(engine_error)?;
    tables.confirm_in_page();
    // The next generated id must clear this one.
    tables
        .journal
        .raise_to(revisions::SEQUENCE, u64::try_from(id).unwrap_or(0));
    Ok(())
}

/// `row` as the record type `R`: the stored columns plus the engine's own.
fn record_of<R: DeserializeOwned>(row: &Row, id: Uuid) -> Result<R> {
    let mut map = row.clone();
    map.insert("engine_id".into(), Value::from(id.to_string()));
    map.insert("slot".into(), Value::from(0));
    serde_json::from_value(Value::Object(map)).map_err(engine_error)
}

/// Hold `record` for the page's undo log without handing it to a change
/// sink: the same bookkeeping a normal write of a non-core table does, minus
/// the notification, as an import is no edit.
fn hold<R: Serialize>(tables: &mut EngineTables, table: &str, id: Uuid, record: &R) -> Result<()> {
    let _unpublished = tables.note(table, &id, Some(record))?;
    Ok(())
}

fn already(group: Group) -> StoreError {
    StoreError::Invalid(format!("a {group:?} row with this key is already stored"))
}

/// Store `row` in the table of a non-core group, noted for the page.
macro_rules! put_noted {
    ($tables:expr, $group:expr, $table:ident, $capture:expr, $record:ty, $id:expr, $row:expr) => {{
        let id = $id;
        if $tables.$table.get(id).is_some() {
            return Err(already($group));
        }
        let record = record_of::<$record>($row, id)?;
        hold($tables, $capture, id, &record)?;
        $tables.$table.insert(record).map_err(engine_error)?;
        $tables.confirm_in_page();
        Ok(())
    }};
}

impl TransferStore for EngineTables {
    fn export_rows(&self, group: Group, visit: &mut dyn FnMut(Row) -> Result<()>) -> Result<()> {
        let core: &CoreTables = core_ref(self)?;
        let rows = match group {
            Group::Feedback => rows_of(&core.feedback, group)?,
            Group::Promotions => rows_of(&core.promotions, group)?,
            Group::Associations => rows_of(&core.associations, group)?,
            Group::History => history_rows(self),
            Group::Deliveries => rows_of(&core.deliveries, group)?,
            Group::SavedSearches => rows_of(&self.saved_searches, group)?,
            Group::SavedSearchSeen => rows_of(&self.seen, group)?,
            Group::Sessions => rows_of(&core.sessions, group)?,
            Group::ChatImports => rows_of(&core.chat_imports, group)?,
            Group::DbsImports => rows_of(&core.dbs_imports, group)?,
            Group::MempalaceImports => rows_of(&core.mempalace_imports, group)?,
            Group::ImportArchives => rows_of(&self.archives, group)?,
            Group::ImportArchiveSpans => rows_of(&self.spans, group)?,
        };
        rows.into_iter().try_for_each(visit)
    }

    fn import_row(&mut self, group: Group, row: &Row) -> Result<()> {
        validate(group, row)?;
        let t = |c: &str| text(row, c);
        match group {
            Group::History => import_revision(self, row),
            Group::SavedSearches => {
                let name = t("name")?;
                let taken = self
                    .saved_searches
                    .all_ids()
                    .into_iter()
                    .filter_map(|id| self.saved_searches.get(id))
                    .any(|s| s.name_is(name));
                if taken {
                    return Err(StoreError::Invalid(format!(
                        "a saved search named {name:?} already exists"
                    )));
                }
                put_noted!(
                    self,
                    group,
                    saved_searches,
                    capture::SAVED_SEARCHES,
                    SavedSearchRow,
                    engine_id(t("id")?),
                    row
                )
            }
            Group::SavedSearchSeen => {
                let id = pair_engine_id(t("saved_search_id")?, t("memory_id")?);
                let mut row = row.clone();
                row.insert("first_seen_us".into(), micros(t("first_seen_at")?).into());
                put_noted!(self, group, seen, capture::SEEN, SeenRow, id, &row)
            }
            Group::ImportArchives => {
                let id = engine_id(t("import_id")?);
                let mut row = row.clone();
                row.insert("archived_us".into(), micros(t("archived_at")?).into());
                put_noted!(
                    self,
                    group,
                    archives,
                    capture::ARCHIVES,
                    ArchiveRecord,
                    id,
                    &row
                )
            }
            Group::ImportArchiveSpans => {
                put_noted!(
                    self,
                    group,
                    spans,
                    capture::SPANS,
                    SpanRecord,
                    engine_id(t("memory_id")?),
                    row
                )
            }
            _ => self.import_core(group, row),
        }
    }
}

impl EngineTables {
    /// The groups whose tables are part of the engine core: one committed
    /// change, which the transaction machinery already undoes.
    fn import_core(&mut self, group: Group, row: &Row) -> Result<()> {
        let t = |c: &str| text(row, c);
        let core: &CoreTables = core_ref(self)?;
        let (id, held) = match group {
            Group::Feedback => {
                let id = engine_id(t("id")?);
                (id, core.feedback.get(id).is_some())
            }
            Group::Promotions => {
                let id = pair_engine_id(t("promoted_id")?, t("source_id")?);
                (id, core.promotions.get(id).is_some())
            }
            Group::Associations => {
                let id = pair_engine_id(t("memory_id_a")?, t("memory_id_b")?);
                (id, core.associations.get(id).is_some())
            }
            Group::Deliveries => {
                let id = pair_engine_id(t("memory_id")?, t("remind_at")?);
                (id, core.deliveries.get(id).is_some())
            }
            Group::Sessions => {
                let id = engine_id(t("session_id")?);
                (id, core.sessions.get(id).is_some())
            }
            Group::ChatImports => {
                let id = engine_id(t("import_id")?);
                (id, core.chat_imports.get(id).is_some())
            }
            Group::DbsImports => {
                let id = pair_engine_id(t("dbs_source")?, t("external_id")?);
                (id, core.dbs_imports.get(id).is_some())
            }
            Group::MempalaceImports => {
                let id = engine_id(t("drawer_id")?);
                (id, core.mempalace_imports.get(id).is_some())
            }
            _ => unreachable!("handled by import_row"),
        };
        if held {
            return Err(already(group));
        }
        let change = match group {
            Group::Feedback => Change::Feedback(id, Some(record_of::<FeedbackRecord>(row, id)?)),
            Group::Promotions => {
                Change::Promotion(id, Some(record_of::<PromotionRecord>(row, id)?))
            }
            Group::Associations => {
                Change::Association(id, Some(record_of::<AssociationRecord>(row, id)?))
            }
            Group::Deliveries => Change::Delivery(id, Some(record_of::<DeliveryRecord>(row, id)?)),
            Group::Sessions => {
                Change::Session(id, Some(Box::new(record_of::<SessionRow>(row, id)?)))
            }
            Group::ChatImports => {
                Change::ChatImport(id, Some(Box::new(record_of::<ChatImportRecord>(row, id)?)))
            }
            Group::DbsImports => {
                Change::DbsImport(id, Some(Box::new(record_of::<DbsImportRecord>(row, id)?)))
            }
            Group::MempalaceImports => {
                Change::MempalaceImport(id, Some(record_of::<MempalaceImportRecord>(row, id)?))
            }
            _ => unreachable!("handled by import_row"),
        };
        // Durable and undoable, but unpublished: an import is no edit.
        let batch = super::core::encode(std::slice::from_ref(&change))?;
        let held = self.staging.silent.len();
        let silent = batch.changes.iter().map(|c| capture::CapturedChange {
            table: c.store.clone(),
            key: c.key.clone(),
            value: c.value.clone(),
        });
        self.staging.silent.extend(silent);
        let committed = self.commit(vec![change]);
        if committed.is_err() {
            self.staging.silent.truncate(held);
        }
        committed
    }
}

#[cfg(test)]
mod conformance_tests {
    use super::EngineTables;
    crate::db::transfer::transfer_conformance!(EngineTables::open_temporary().unwrap());
}
