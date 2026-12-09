//! [`TransferStore`] over SQLite's tables.

use super::{sqlite_error, SqliteTables};
use crate::db::transfer::{validate, Group, Row, TransferStore};
use crate::db::Result;
use rusqlite::types::{Value as Sql, ValueRef};
use serde_json::Value;

fn json_of(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::from(i),
        ValueRef::Real(f) => Value::from(f),
        ValueRef::Text(t) => Value::from(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(b) => Value::from(b.to_vec()),
    }
}

/// A validated JSON value as the SQL value it is stored as.
fn sql_of(value: &Value) -> Sql {
    match value {
        Value::Null => Sql::Null,
        Value::String(s) => Sql::Text(s.clone()),
        Value::Number(n) => n
            .as_i64()
            .map_or_else(|| Sql::Real(n.as_f64().unwrap_or(0.0)), Sql::Integer),
        // `validate` admits no other JSON type.
        other => Sql::Text(other.to_string()),
    }
}

impl TransferStore for SqliteTables {
    fn export_rows(&self, group: Group, visit: &mut dyn FnMut(Row) -> Result<()>) -> Result<()> {
        let names = group.columns();
        let sql = format!(
            "SELECT {} FROM {} ORDER BY {}",
            names.join(", "),
            group.table(),
            group.key().join(", ")
        );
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
        let names = group.columns();
        let marks: Vec<String> = (1..=names.len()).map(|n| format!("?{n}")).collect();
        let sql = format!(
            "INSERT INTO {} ({}) VALUES ({})",
            group.table(),
            names.join(", "),
            marks.join(", ")
        );
        let params: Vec<Sql> = names.iter().map(|c| sql_of(&row[*c])).collect();
        self.exec(&sql, rusqlite::params_from_iter(params))
            .map(|_| ())
    }
}

#[cfg(test)]
mod conformance_tests {
    use super::SqliteTables;
    crate::db::transfer::transfer_conformance!(SqliteTables::open_in_memory().unwrap());
}
