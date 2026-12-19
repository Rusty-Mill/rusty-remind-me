//! The documents file's backup copy (card #1884, ADR-0044). The file itself is
//! owned by `rusty_vmd_sqlite`; this is only a consistent copy of it, made here
//! because `rusqlite` stays inside `db::sqlite` (ADR-0037 item 5).

use super::sqlite_error;
use crate::db::{Result, StoreError};
use rusqlite::{Connection, OpenFlags};
use std::path::Path;
use std::time::Duration;

/// How long a copy waits for a writer's commit.
const BUSY: Duration = Duration::from_secs(5);

/// Copies the documents file `source` to the new file `into` with `VACUUM INTO`,
/// read-only on the source, then syncs the copy. The copy keeps the file's
/// `application_id` and `user_version`, so it reopens as this store.
///
/// # Errors
///
/// [`StoreError`] if `into` exists, or either file cannot be read or written.
pub fn snapshot_docs(source: &Path, into: &Path) -> Result<()> {
    let target = into
        .to_str()
        .ok_or_else(|| StoreError::Invalid(format!("{}: not UTF-8", into.display())))?;
    let conn = Connection::open_with_flags(
        source,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(sqlite_error)?;
    conn.busy_timeout(BUSY).map_err(sqlite_error)?;
    conn.execute("VACUUM INTO ?1", [target])
        .map_err(sqlite_error)?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(into)
        .and_then(|f| f.sync_all())
        .map_err(|e| StoreError::Engine(format!("docs: {}: {e}", into.display())))
}
