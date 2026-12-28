//! Record links on SQLite: the [`LinkStore`] adapter.

use super::SqliteTables;
use crate::db::links::{Link, LinkStore, NewLink};
use crate::db::Result;
use rusqlite::{params, Row};

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS links (
    id INTEGER PRIMARY KEY AUTOINCREMENT, from_id TEXT NOT NULL, rel TEXT NOT NULL,
    to_id TEXT NOT NULL, created_at TEXT NOT NULL, written_by TEXT NOT NULL, note TEXT,
    UNIQUE (from_id, rel, to_id));
CREATE INDEX IF NOT EXISTS links_to ON links (to_id, rel);
";

const COLUMNS: &str = "id, from_id, rel, to_id, created_at, written_by, note";

fn link(r: &Row<'_>) -> rusqlite::Result<Link> {
    Ok(Link {
        id: r.get(0)?,
        from_id: r.get(1)?,
        rel: r.get(2)?,
        to_id: r.get(3)?,
        created_at: r.get(4)?,
        written_by: r.get(5)?,
        note: r.get(6)?,
    })
}

impl LinkStore for SqliteTables {
    fn insert_link(&mut self, l: &NewLink<'_>) -> Result<Option<i64>> {
        let sql = "INSERT INTO links (from_id, rel, to_id, created_at, written_by, note) \
                   VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT DO NOTHING RETURNING id";
        self.atomic(|c| {
            let mut stmt = c.prepare_cached(sql).map_err(super::sqlite_error)?;
            let id = stmt
                .query_row(
                    params![
                        l.from_id,
                        l.rel,
                        l.to_id,
                        l.created_at,
                        l.written_by,
                        l.note
                    ],
                    |r| r.get(0),
                )
                .map(Some)
                .or_else(|e| match e {
                    rusqlite::Error::QueryReturnedNoRows => Ok(None),
                    e => Err(e),
                })
                .map_err(super::sqlite_error)?;
            Ok(id)
        })
    }

    fn remove_link(&mut self, from_id: &str, rel: &str, to_id: &str) -> Result<bool> {
        self.exec(
            "DELETE FROM links WHERE from_id = ?1 AND rel = ?2 AND to_id = ?3",
            params![from_id, rel, to_id],
        )
        .map(|n| n > 0)
    }

    fn remove_links_by_id(&mut self, ids: &[i64]) -> Result<usize> {
        let list = serde_json::to_string(ids).unwrap_or_else(|_| "[]".into());
        self.exec(
            "DELETE FROM links WHERE id IN (SELECT value FROM json_each(?1))",
            [list],
        )
    }

    fn links_from(&self, from_id: &str, rel: Option<&str>) -> Result<Vec<Link>> {
        self.all(
            &format!(
                "SELECT {COLUMNS} FROM links WHERE from_id = ?1 AND (?2 IS NULL OR rel = ?2) \
                 ORDER BY created_at, id"
            ),
            params![from_id, rel],
            link,
        )
    }

    fn links_to(&self, to_id: &str, rel: Option<&str>) -> Result<Vec<Link>> {
        self.all(
            &format!(
                "SELECT {COLUMNS} FROM links WHERE to_id = ?1 AND (?2 IS NULL OR rel = ?2) \
                 ORDER BY created_at, id"
            ),
            params![to_id, rel],
            link,
        )
    }

    fn all_links(&self) -> Result<Vec<Link>> {
        self.all(
            &format!("SELECT {COLUMNS} FROM links ORDER BY created_at, id"),
            [],
            link,
        )
    }

    fn unlink_record(&mut self, record_id: &str) -> Result<usize> {
        self.exec(
            "DELETE FROM links WHERE from_id = ?1 OR to_id = ?1",
            [record_id],
        )
    }
}

#[cfg(test)]
mod conformance_tests {
    use super::SqliteTables;
    crate::db::links::links_conformance!(SqliteTables::open_in_memory().unwrap());
}
