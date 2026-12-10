//! The dialog store's write mode (#528, #1655; D82, D211).
//!
//! `REMIND_ME_DIALOG_STORE` picks one of three modes ([`Mode`]):
//!
//! - `off`: captures touch no dialog store.
//! - `shadow` (the default): the `memories` row stays the record. Each dialog
//!   row a capture writes (the first and every continuation) is also appended
//!   to `<database file name>.dialogs/` beside the database file (one store per
//!   database, so two databases in one directory never mix). A failure never
//!   fails the capture: it is logged and counted.
//! - `primary`: the store is written first ([`append_first`]) and a failure
//!   fails the capture before any `memories` row is written (D76's
//!   write-dialog-first, fail-closed order). `memories` still gets the row, so
//!   setting the mode back to `shadow` loses nothing.
//!
//! The older `REMIND_ME_DIALOG_SHADOW` is still read when the new setting is
//! absent: `1` is `shadow`, any other value `off`. When both are set the new
//! one wins and a warning is logged.

use crate::blobs::BlobStore;
use crate::db::dialogs::{dir_beside, DialogLog, NewDialog};
use crate::db::memories::Memories;
use crate::db::sqlite::SqliteDialogs;
use crate::db::{Result, Store};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The mode setting: `off`, `shadow` or `primary`.
pub const MODE_ENV: &str = "REMIND_ME_DIALOG_STORE";

/// The older on/off setting, read only when [`MODE_ENV`] is absent: `1` is
/// [`Mode::Shadow`], any other value [`Mode::Off`].
pub const ENV: &str = "REMIND_ME_DIALOG_SHADOW";

/// How captures use the dialog store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// No dialog store write.
    Off,
    /// `memories` is the record; the store gets a best-effort copy (D82).
    Shadow,
    /// The store is written first and a failure fails the capture (D76, D211).
    Primary,
}

impl Mode {
    /// The setting's spelling of this mode.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Shadow => "shadow",
            Self::Primary => "primary",
        }
    }

    /// The mode `value` names, case and surrounding space ignored.
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "off" => Some(Self::Off),
            "shadow" => Some(Self::Shadow),
            "primary" => Some(Self::Primary),
            _ => None,
        }
    }
}

static FAILURES: AtomicU64 = AtomicU64::new(0);
static WARNED: AtomicBool = AtomicBool::new(false);

/// Shadow writes that failed in this process.
pub fn failures() -> u64 {
    FAILURES.load(Ordering::Relaxed)
}

/// Log a setting problem once per process.
fn warn_once(message: &str) {
    if !WARNED.swap(true, Ordering::Relaxed) {
        eprintln!("rusty-remind-me: {message}");
    }
}

/// The mode the settings give, read on every call so a test or a restart sees
/// a change. An unknown [`MODE_ENV`] value is warned about and read as
/// [`Mode::Shadow`], the mode that keeps `memories` the record.
pub fn mode() -> Mode {
    let legacy = std::env::var(ENV).ok();
    let Ok(value) = std::env::var(MODE_ENV) else {
        return match legacy.as_deref() {
            None => Mode::Shadow,
            Some("1") => Mode::Shadow,
            Some(_) => Mode::Off,
        };
    };
    if legacy.is_some() {
        warn_once(&format!(
            "{MODE_ENV} and {ENV} are both set; {MODE_ENV} wins"
        ));
    }
    Mode::parse(&value).unwrap_or_else(|| {
        warn_once(&format!(
            "{MODE_ENV}={value:?} is not off, shadow or primary; using shadow"
        ));
        Mode::Shadow
    })
}

/// Whether the shadow write is on ([`Mode::Shadow`]).
pub fn enabled() -> bool {
    mode() == Mode::Shadow
}

/// Count and report a shadow write that could not be made.
fn fail(what: &str, e: &dyn std::fmt::Display) {
    FAILURES.fetch_add(1, Ordering::Relaxed);
    eprintln!("rusty-remind-me: dialog shadow write of {what} failed: {e}");
}

/// Append the committed dialog row `id` to the shadow store, if enabled. The row is read back
/// as stored (already redacted); a row that cannot be read is a counted failure, never a
/// silent drop.
pub fn record_committed(store: &Store<'_>, id: &str) {
    if !enabled() {
        return;
    }
    match Memories::new(store).get_live(id) {
        Ok(Some(row)) => record_memory(store, &row),
        Ok(None) => fail(id, &"the committed row is missing"),
        Err(e) => fail(id, &e),
    }
}

/// Append a committed dialog row to the shadow store, if enabled.
pub fn record_memory(store: &Store<'_>, row: &crate::models::Memory) {
    let Some(capture_id) = row.capture_id.as_deref() else {
        return;
    };
    record(
        store,
        &NewDialog {
            id: &row.id,
            capture_id,
            session_id: row.session_id.as_deref(),
            project: row.project.as_deref(),
            created_at: &row.created_at,
            body: &row.content,
        },
    );
}

/// Append `dialog` to the dialog store beside `store`'s database, if the
/// shadow write is on. An in-memory database has no directory, so it is
/// skipped.
pub fn record(store: &Store<'_>, dialog: &NewDialog<'_>) {
    if !enabled() {
        return;
    }
    if let Err(e) = append(store, dialog) {
        fail(dialog.id, &e);
    }
}

/// In [`Mode::Primary`], append `dialog` to the store before its `memories`
/// row is written (D76, D211). The caller returns the error, so a dialog the
/// store did not take is never captured. A rerun is idempotent: the same id
/// and body is a duplicate. Other modes, and an in-memory database, do
/// nothing here.
///
/// # Errors
///
/// [`crate::db::StoreError`] if the store cannot be opened or written.
pub fn append_first(store: &Store<'_>, dialog: &NewDialog<'_>) -> Result<()> {
    if mode() != Mode::Primary {
        return Ok(());
    }
    append(store, dialog)
}

/// Append `dialog` to the store beside `store`'s database, if it has a file.
fn append(store: &Store<'_>, dialog: &NewDialog<'_>) -> Result<()> {
    // The dialog store is its own SQLite file, outside the main store's
    // fence: a read-only node refuses here rather than write past it.
    if store.is_read_only() {
        return Err(crate::db::node_mode::refusal());
    }
    let Some(dir) = store.path().and_then(dir_beside) else {
        return Ok(());
    };
    let log =
        SqliteDialogs::open(&dir).map(|s| DialogLog::new(s, BlobStore::new(dir.join("blobs"))));
    log?.record(dialog)?;
    crate::dialog_index::after_append(&dir, dialog.id, dialog.body);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::dialogs::DialogStore;

    fn dialog<'a>(id: &'a str, body: &'a str) -> NewDialog<'a> {
        NewDialog {
            id,
            capture_id: "cap_1",
            session_id: None,
            project: None,
            created_at: "2026-11-26T00:00:00Z",
            body,
        }
    }

    #[test]
    fn modes_parse_case_and_space_ignored() {
        assert_eq!(Mode::parse(" Primary "), Some(Mode::Primary));
        assert_eq!(Mode::parse("shadow"), Some(Mode::Shadow));
        assert_eq!(Mode::parse("OFF"), Some(Mode::Off));
        assert_eq!(Mode::parse("primry"), None);
        for mode in [Mode::Off, Mode::Shadow, Mode::Primary] {
            assert_eq!(Mode::parse(mode.as_str()), Some(mode));
        }
    }

    #[test]
    fn a_record_lands_in_the_store_and_a_rerun_is_a_duplicate() {
        let dir = std::env::temp_dir().join(format!("shadow_{}", uuid::Uuid::new_v4().simple()));
        let mut log = DialogLog::new(
            SqliteDialogs::open(&dir).unwrap(),
            BlobStore::new(dir.join("blobs")),
        );
        log.record(&dialog("mem_a", "hello")).unwrap();
        log.record(&dialog("mem_a", "hello")).unwrap();
        assert_eq!(log.store().count().unwrap(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod read_only_tests {
    use super::*;
    use crate::db::sqlite::SqliteTables;
    use crate::db::Database;

    #[test]
    fn a_read_only_node_refuses_the_dialog_store_write() {
        let dir = std::env::temp_dir().join(format!("remind_me_ro_dialog_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("memory.db");
        drop(Database::create_sqlite(&path).unwrap());
        let db = Database::open_backend(
            Box::new(SqliteTables::open_existing_read_only(&dir.join("memory.sqlite")).unwrap()),
            Some(path),
        )
        .unwrap();
        let refused = append(
            &db.store(),
            &NewDialog {
                id: "d1",
                capture_id: "cap_1",
                session_id: None,
                project: None,
                created_at: "2026-12-10T00:00:00Z",
                body: "never lands",
            },
        )
        .unwrap_err()
        .to_string();
        assert!(refused.contains("read-only"), "{refused}");
        assert!(dir_beside(&dir.join("memory.db")).is_none_or(|d| !d.exists()));
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
