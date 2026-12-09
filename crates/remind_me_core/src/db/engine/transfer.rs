//! [`TransferStore`] over the engine's tables.

use super::core::{Change, CoreTables};
use super::feedback::FeedbackRecord;
use super::promotions::PromotionRecord;
use super::related::AssociationRecord;
use super::{core_ref, engine_error, engine_id, pair_engine_id, EngineTables};
use crate::db::transfer::{text, validate, Group, Row, TransferStore};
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
    rows.sort_by_key(|r| {
        group
            .key()
            .iter()
            .map(|c| r[*c].as_str().unwrap_or_default().to_string())
            .collect::<Vec<_>>()
    });
    Ok(rows)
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
        };
        rows.into_iter().try_for_each(visit)
    }

    fn import_row(&mut self, group: Group, row: &Row) -> Result<()> {
        validate(group, row)?;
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
        };
        self.commit(vec![change])
    }
}

#[cfg(test)]
mod conformance_tests {
    use super::EngineTables;
    crate::db::transfer::transfer_conformance!(EngineTables::open_temporary().unwrap());
}
