//! The dialog store's newest and oldest dialog and its row count
//! (#1650, D172). Read only: nothing is appended, repaired or deleted.
//!
//! `rusty-remind-me dialogs status` prints the [`Status`] as JSON.

use crate::db::dialogs::{dir_beside, DialogRecord, DialogStore};
use crate::db::sqlite::{SqliteDialogs, DIALOGS_FILE};
use crate::db::{Result, Store};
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
}

/// [`Status`] of `dialogs`.
///
/// # Errors
///
/// [`crate::db::StoreError`] if the store cannot be read.
pub fn of(dialogs: &dyn DialogStore) -> Result<Status> {
    let (newest, oldest) = match dialogs.bounds()? {
        Some((newest, oldest)) => (Some(newest.into()), Some(oldest.into())),
        None => (None, None),
    };
    Ok(Status {
        newest,
        oldest,
        total_rows: dialogs.count()?,
    })
}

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
}
