//! [`TransferStore`] over the engine's tables.

use super::capture;
use super::core::{Change, CoreTables};
use super::feedback::FeedbackRecord;
use super::promotions::PromotionRecord;
use super::related::AssociationRecord;
use super::revisions::{self, RevisionRecord};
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

impl TransferStore for EngineTables {
    fn export_rows(&self, group: Group, visit: &mut dyn FnMut(Row) -> Result<()>) -> Result<()> {
        let core: &CoreTables = core_ref(self)?;
        let rows = match group {
            Group::Feedback => rows_of(&core.feedback, group)?,
            Group::Promotions => rows_of(&core.promotions, group)?,
            Group::Associations => rows_of(&core.associations, group)?,
            Group::History => history_rows(self),
        };
        rows.into_iter().try_for_each(visit)
    }

    fn import_row(&mut self, group: Group, row: &Row) -> Result<()> {
        validate(group, row)?;
        if group == Group::History {
            return import_revision(self, row);
        }
        let core: &CoreTables = core_ref(self)?;
        let (id, held) = match group {
            Group::Feedback => {
                let id = engine_id(text(row, "id")?);
                (id, core.feedback.get(id).is_some())
            }
            Group::Promotions => {
                let id = pair_engine_id(text(row, "promoted_id")?, text(row, "source_id")?);
                (id, core.promotions.get(id).is_some())
            }
            Group::Associations => {
                let id = pair_engine_id(text(row, "memory_id_a")?, text(row, "memory_id_b")?);
                (id, core.associations.get(id).is_some())
            }
            Group::History => unreachable!("handled above"),
        };
        if held {
            return Err(StoreError::Invalid(format!(
                "a {group:?} row with this key is already stored"
            )));
        }
        let change = match group {
            Group::Feedback => Change::Feedback(id, Some(record_of::<FeedbackRecord>(row, id)?)),
            Group::Promotions => {
                Change::Promotion(id, Some(record_of::<PromotionRecord>(row, id)?))
            }
            Group::Associations => {
                Change::Association(id, Some(record_of::<AssociationRecord>(row, id)?))
            }
            Group::History => unreachable!("handled above"),
        };
        self.commit(vec![change])
    }
}

#[cfg(test)]
mod conformance_tests {
    use super::EngineTables;
    crate::db::transfer::transfer_conformance!(EngineTables::open_temporary().unwrap());
}
