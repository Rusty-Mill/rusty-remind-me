//! Read-only node mode (R4 write fence, card #1756).
//!
//! `REMIND_ME_READ_ONLY=1` makes a node serve reads only, so a copy of a
//! store can answer queries without diverging from its source, and the final
//! freeze at a switch can fence writes without stopping reads. The fence is
//! the storage connection itself (`PRAGMA query_only`), so no code path can
//! write past it; on top of that, access recording and every background
//! worker stand down instead of failing. SQLite only: the engine cannot be
//! opened without writing.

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
