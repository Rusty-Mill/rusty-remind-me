//! The dialog store's newest and oldest dialog and its row count
//! (#1650, D172). Read only: nothing is appended, repaired or deleted.
//!
//! `rusty-remind-me dialogs status` prints the [`Status`] as JSON.
//!
//! `created_at` is stored verbatim, so the ends are chosen by the parsed
//! instant, never by the text: `...00.500Z` sorts before `...00Z` as a string
//! but is the later instant, and offsets differ in text only. Equal instants
//! tie-break on id (greatest is the newest, smallest the oldest). A row whose
//! `created_at` is not RFC 3339 has no place on the timeline: it is left out
//! of both ends and counted in [`Status::unparsed_rows`], never misordered.

use crate::db::dialogs::{dir_beside, DialogRecord, DialogStore};
use crate::db::sqlite::{SqliteDialogs, DIALOGS_FILE};
use crate::db::{Result, Store};
use crate::time_window::parse_rfc3339;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// One end of the store: the row's identity and when it was created.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dialog {
    pub id: String,
    pub capture_id: String,
    pub session_id: Option<String>,
    pub project: Option<String>,
    pub created_at: String,
}

impl From<DialogRecord> for Dialog {
    fn from(r: DialogRecord) -> Self {
        Self {
            id: r.id,
            capture_id: r.capture_id,
            session_id: r.session_id,
            project: r.project,
            created_at: r.created_at,
        }
    }
}

/// What the store holds. `newest` and `oldest` are `None` when it is empty.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub newest: Option<Dialog>,
    pub oldest: Option<Dialog>,
    pub total_rows: u64,
    /// Rows whose `created_at` is not RFC 3339, so neither end can be one.
    #[serde(default)]
    pub unparsed_rows: u64,
}

/// [`Status`] of `dialogs`: one streamed pass, keeping only the two ends.
///
/// # Errors
///
/// [`crate::db::StoreError`] if the store cannot be read.
pub fn of(dialogs: &dyn DialogStore) -> Result<Status> {
    let mut ends: Option<(Placed, Placed)> = None;
    let (mut total_rows, mut unparsed_rows) = (0, 0);
    // One pass fills the count and both ends, so they describe the same rows
    // even if a capture commits while this runs.
    dialogs.scan(&mut |r| {
        total_rows += 1;
        let Some(at) = parse_rfc3339(&r.created_at) else {
            unparsed_rows += 1;
            return Ok(());
        };
        let key = (at, r.id.clone());
        ends = Some(match ends.take() {
            None => ((key.clone(), r.clone()), (key, r)),
            Some((new, old)) => (
                if key > new.0 {
                    (key.clone(), r.clone())
                } else {
                    new
                },
                if key < old.0 { (key, r) } else { old },
            ),
        });
        Ok(())
    })?;
    let (newest, oldest) = match ends {
        Some((new, old)) => (Some(new.1.into()), Some(old.1.into())),
        None => (None, None),
    };
    Ok(Status {
        newest,
        oldest,
        total_rows,
        unparsed_rows,
    })
}

/// A row with the (instant, id) it is ordered by.
type Placed = ((DateTime<Utc>, String), DialogRecord);

/// [`Status`] of the dialog store beside `store`'s database. `None` when
/// there is no dialog store, which is not the same as an empty one.
///
/// # Errors
///
/// [`crate::db::StoreError`] if the store cannot be read.
pub fn status(store: &Store<'_>) -> Result<Option<Status>> {
    let Some(file) = store
        .path()
        .and_then(dir_beside)
        .map(|dir| dir.join(DIALOGS_FILE))
        .filter(|file| file.is_file())
    else {
        return Ok(None);
    };
    of(&SqliteDialogs::open_read_only(&file)?).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::dialogs::conformance::record;

    #[test]
    fn an_empty_store_has_no_ends_and_no_rows() {
        let dialogs = SqliteDialogs::open_in_memory().unwrap();
        assert_eq!(of(&dialogs).unwrap(), Status::default());
    }

    #[test]
    fn the_ends_and_the_count_come_from_the_store() {
        let mut dialogs = SqliteDialogs::open_in_memory().unwrap();
        for (id, at) in [
            ("b", "2026-11-25T00:00:02Z"),
            ("a", "2026-11-25T00:00:01Z"),
            ("c", "2026-11-25T00:00:03Z"),
        ] {
            dialogs.append(&record(id, "cap", at, id)).unwrap();
        }
        let status = of(&dialogs).unwrap();
        assert_eq!(status.total_rows, 3);
        assert_eq!(status.newest.unwrap().id, "c");
        assert_eq!(status.oldest.unwrap().created_at, "2026-11-25T00:00:01Z");
    }

    fn status_of(rows: &[(&str, &str)]) -> Status {
        let mut dialogs = SqliteDialogs::open_in_memory().unwrap();
        for (id, at) in rows {
            dialogs.append(&record(id, "cap", at, id)).unwrap();
        }
        of(&dialogs).unwrap()
    }

    #[test]
    fn mixed_precision_orders_by_instant_not_text() {
        // As text "...00.500Z" < "...00Z" ('.' sorts before 'Z').
        let s = status_of(&[
            ("whole", "2026-11-25T00:00:00Z"),
            ("frac", "2026-11-25T00:00:00.500Z"),
        ]);
        assert_eq!(s.newest.unwrap().id, "frac");
        assert_eq!(s.oldest.unwrap().id, "whole");
    }

    #[test]
    fn offsets_order_by_instant_and_keep_the_stored_text() {
        // 01:00+02:00 is 23:00Z the day before, so it is the oldest.
        let s = status_of(&[
            ("utc", "2026-11-25T00:00:00Z"),
            ("east", "2026-11-25T01:00:00+02:00"),
            ("west", "2026-11-24T20:00:00-05:00"),
        ]);
        assert_eq!(s.oldest.unwrap().created_at, "2026-11-25T01:00:00+02:00");
        assert_eq!(s.newest.unwrap().created_at, "2026-11-24T20:00:00-05:00");
    }

    #[test]
    fn equal_instants_tie_break_on_id() {
        let s = status_of(&[
            ("b", "2026-11-25T00:00:00Z"),
            ("c", "2026-11-25T02:00:00+02:00"),
            ("a", "2026-11-25T00:00:00.000Z"),
        ]);
        assert_eq!(s.newest.unwrap().id, "c");
        assert_eq!(s.oldest.unwrap().id, "a");
    }

    /// A store whose `count()` disagrees with its rows: the status must take
    /// every figure from the one scan, never from a second read.
    struct CountLies(SqliteDialogs);

    impl DialogStore for CountLies {
        fn append(&mut self, r: &DialogRecord) -> Result<crate::db::dialogs::Appended> {
            self.0.append(r)
        }
        fn get(&self, id: &str) -> Result<Option<DialogRecord>> {
            self.0.get(id)
        }
        fn for_capture(&self, c: &str) -> Result<Vec<DialogRecord>> {
            self.0.for_capture(c)
        }
        fn count(&self) -> Result<u64> {
            Ok(999)
        }
        fn scan(&self, v: &mut dyn FnMut(DialogRecord) -> Result<()>) -> Result<()> {
            self.0.scan(v)
        }
        fn for_each(&self, v: &mut dyn FnMut(DialogRecord) -> Result<()>) -> Result<()> {
            self.0.for_each(v)
        }
    }

    #[test]
    fn the_count_and_the_ends_come_from_one_scan() {
        let mut dialogs = CountLies(SqliteDialogs::open_in_memory().unwrap());
        dialogs
            .append(&record("a", "cap", "2026-11-25T00:00:01Z", "a"))
            .unwrap();
        dialogs.append(&record("b", "cap", "nope", "b")).unwrap();
        let s = of(&dialogs).unwrap();
        assert_eq!((s.total_rows, s.unparsed_rows), (2, 1));
        assert_eq!(s.newest.unwrap().id, "a");
    }

    #[test]
    fn a_malformed_date_is_counted_and_never_an_end() {
        let s = status_of(&[
            ("bad", "yesterday"),
            ("one", "2026-11-25T00:00:01Z"),
            ("two", "2026-11-25T00:00:02Z"),
        ]);
        assert_eq!((s.total_rows, s.unparsed_rows), (3, 1));
        assert_eq!(s.newest.unwrap().id, "two");
        assert_eq!(s.oldest.unwrap().id, "one");
        let only_bad = status_of(&[("bad", "")]);
        assert_eq!((only_bad.newest, only_bad.oldest), (None, None));
        assert_eq!((only_bad.total_rows, only_bad.unparsed_rows), (1, 1));
    }
}
