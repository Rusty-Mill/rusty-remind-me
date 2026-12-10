//! Read-only node mode (R4 write fence, card #1756).
//!
//! `REMIND_ME_READ_ONLY=1` makes a node serve reads only, so a copy of a
//! store can answer queries without diverging from its source.
//!
//! The exact guarantee, and how each part is checked:
//!
//! - **Opening changes nothing on disk.** The store file is opened
//!   `READ_ONLY` with `immutable=1`: no lock, no journal mode change, no
//!   `-wal`, `-shm` or journal file. A store with such a sidecar beside it
//!   (live, crashed or not checkpointed) is refused untouched. Immutable
//!   means the file must not change while open: use a copy or a cleanly
//!   closed store, never one another process holds. Tested byte for byte on
//!   WAL and rollback-journal stores, and through a real daemon process.
//! - **Main-store writes are refused** by the connection (`query_only`).
//! - **Access recording, start-up reconciliation and background workers**
//!   stand down. Checked end to end by the daemon test (no change after the
//!   workers' first interval) and for the scheduler, nudge, pruner and
//!   watcher directly.
//! - **Writers outside the main store** (wiki page files, dialog and
//!   artifact files, the dialog index, the raw archive) are per-writer code
//!   guards, not a fence: a new writer must add its own. Tested: wiki write,
//!   three daemon ops, dialog-store append, archive writes. Guarded, not
//!   tested on their own: dialog index reindex, dialog apply batch, strip
//!   apply, clip import, archive prune, ANN build.
//! - **Unguarded on purpose:** files that are not node state (an explicit
//!   export path, the connector token file).
//!
//! SQLite only: the engine cannot be opened without writing, so it is
//! refused.

use super::{Result, StoreError};

/// The setting that fences writes.
pub const ENV: &str = "REMIND_ME_READ_ONLY";

/// Whether [`ENV`] asks for a read-only node: off when unset.
///
/// # Errors
///
/// [`StoreError::Invalid`] naming the value when it is anything but
/// `1`, `true`, `0` or `false`: a misspelt fence must not read as "off".
pub fn from_env() -> Result<bool> {
    match std::env::var_os(ENV) {
        None => Ok(false),
        Some(raw) => parse(&raw),
    }
}

fn parse(raw: &std::ffi::OsStr) -> Result<bool> {
    match raw.to_str() {
        Some("1" | "true") => Ok(true),
        Some("0" | "false") => Ok(false),
        _ => Err(StoreError::Invalid(format!(
            "{ENV} must be `1`, `true`, `0` or `false`, not {raw:?}"
        ))),
    }
}

/// The refusal a write gets on a read-only node.
pub(crate) fn refusal() -> StoreError {
    StoreError::Invalid(format!("this node is read-only ({ENV}): write refused"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn parses_the_four_spellings_and_refuses_the_rest() {
        assert!(parse(OsStr::new("1")).unwrap());
        assert!(parse(OsStr::new("true")).unwrap());
        assert!(!parse(OsStr::new("0")).unwrap());
        assert!(!parse(OsStr::new("false")).unwrap());
        for bad in ["", "yes", "TRUE", " 1"] {
            assert!(parse(OsStr::new(bad)).is_err(), "{bad:?}");
        }
    }
}
