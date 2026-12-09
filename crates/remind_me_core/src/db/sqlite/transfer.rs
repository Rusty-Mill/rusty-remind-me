//! [`TransferStore`] over SQLite's tables.

use super::{sqlite_error, SqliteTables};
use crate::db::transfer::{int, real, text, validate, Group, Row, TransferStore};
use crate::db::Result;
use rusqlite::types::ValueRef;
use serde_json::Value;

/// `(table, ORDER BY)` of a group.
const fn table(group: Group) -> (&'static str, &'static str) {
    match group {
        Group::Feedback => ("memory_feedback", "id"),
        Group::Promotions => ("promotions", "promoted_id, source_id"),
        Group::Associations => ("memory_associations", "memory_id_a, memory_id_b"),
        Group::History => ("memory_revisions", "id"),
    }
}

fn json_of(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::from(i),
        ValueRef::Real(f) => Value::from(f),
        ValueRef::Text(t) => Value::from(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => Value::from(b.to_vec()),
    }
}

impl TransferStore for SqliteTables {
    fn export_rows(&self, group: Group, visit: &mut dyn FnMut(Row) -> Result<()>) -> Result<()> {
        let names = group.columns();
        let (table, order) = table(group);
        let sql = format!("SELECT {} FROM {table} ORDER BY {order}", names.join(", "));
        let mut stmt = self.conn.prepare(&sql).map_err(sqlite_error)?;
        let mut rows = stmt.query([]).map_err(sqlite_error)?;
        while let Some(r) = rows.next().map_err(sqlite_error)? {
            let row = names
                .iter()
                .enumerate()
                .map(|(ix, name)| Ok(((*name).to_string(), json_of(r.get_ref(ix)?))))
                .collect::<rusqlite::Result<_>>()
                .map_err(sqlite_error)?;
            visit(row)?;
        }
        Ok(())
    }

    fn import_row(&mut self, group: Group, row: &Row) -> Result<()> {
        validate(group, row)?;
        match group {
            Group::Feedback => self.exec(
                "INSERT INTO memory_feedback \
                 (id, memory_id, query, query_tokens, signal, magnitude, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                rusqlite::params![
                    text(row, "id")?,
                    text(row, "memory_id")?,
                    text(row, "query")?,
                    text(row, "query_tokens")?,
                    text(row, "signal")?,
                    real(row, "magnitude")?,
                    text(row, "created_at")?
                ],
            ),
            Group::Promotions => self.exec(
                "INSERT INTO promotions (promoted_id, source_id, rung, promoted_at) \
                 VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![
                    text(row, "promoted_id")?,
                    text(row, "source_id")?,
                    text(row, "rung")?,
                    text(row, "promoted_at")?
                ],
            ),
            Group::History => self.exec(
                "INSERT INTO memory_revisions \
                 (id, memory_id, content, category, tags, metadata, sensitive, edited_at, \
                  revision_reason, project, project_known) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                rusqlite::params![
                    int(row, "id")?,
                    text(row, "memory_id")?,
                    text(row, "content")?,
                    text(row, "category")?,
                    text(row, "tags")?,
                    text(row, "metadata")?,
                    row["sensitive"].as_i64(),
                    text(row, "edited_at")?,
                    row["revision_reason"].as_str(),
                    row["project"].as_str(),
                    int(row, "project_known")?
                ],
            ),
            Group::Associations => self.exec(
                "INSERT INTO memory_associations (memory_id_a, memory_id_b, weight, updated_at) \
                 VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![
                    text(row, "memory_id_a")?,
                    text(row, "memory_id_b")?,
                    int(row, "weight")?,
                    text(row, "updated_at")?
                ],
            ),
        }
        .map(|_| ())
    }
}

#[cfg(test)]
mod conformance_tests {
    use super::SqliteTables;
    crate::db::transfer::transfer_conformance!(SqliteTables::open_in_memory().unwrap());
}
