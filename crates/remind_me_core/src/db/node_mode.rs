//! Read-only node mode (R4 write fence, card #1756).
//!
//! `REMIND_ME_READ_ONLY=1` makes a node serve reads only, so a copy of a
//! store can answer queries without diverging from its source.
//!
//! What is fenced, and how well it is checked:
//!
//! - **Main store (SQLite only): enforced by the connection**
//!   (`PRAGMA query_only`), so no main-store write can land. Tested.
//! - **Access recording, start-up reconciliation and the background
//!   workers** stand down instead of failing. Tested for the scheduler,
//!   nudge, pruner and watcher; the rest are guarded the same way, untested.
//! - **Writers outside the main store** (wiki page files, the dialog and
//!   artifact files, the dialog index) are **code-level guards**, one per
//!   writer, not a fence: a new writer must add its own check. Tested: wiki
//!   write, three daemon ops, the dialog-store append, raw-archive writes.
//!   Guarded but not exercised by a test: dialog index reindex, the dialog
//!   apply batch, strip apply, clip import, archive prune, ANN index build.
//!   Not guarded: files that are not node state (an explicit export path,
//!   the connector token file).
//! - **Not tested:** a daemon process run end to end under the fence.
//!
//! The engine cannot be opened without writing, so it is refused.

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
