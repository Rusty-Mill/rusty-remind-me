//! The dialog package restore drill (#528, D169).
//!
//! Restores a `.dialogs` package (D78) as a new store directory, which
//! [`crate::dialog_backup::restore`] checks against the package manifest,
//! then reports the restored store's digest. With a live store to compare
//! against, every restored row must be in it with the same canonical hash
//! (D77). Rows only in the live store are drift from captures after the
//! backup, counted and never a failure: dialogs are append-only (D13, D76).
//! The live store is opened read only and never written.

use crate::db::dialogs::DialogStore;
use crate::db::sqlite::{SqliteDialogs, DIALOGS_FILE};
use crate::db::{Result, StoreError};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// What a drill restore did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Restored {
    pub package: String,
    /// The new store directory.
    pub store: String,
    pub dialogs: u64,
    /// sha256 over the restored rows' sorted canonical hashes, as the
    /// backfill report's `store_digest`.
    pub store_digest: String,
    /// The comparison with the live store, when one was asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<LiveCompare>,
}

/// The restored store compared with the live one.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveCompare {
    pub live_rows: u64,
    /// Restored rows in the live store with the same canonical hash.
    pub matched: u64,
    /// Restored rows absent from the live store.
    pub missing: Vec<String>,
    /// Restored rows the live store holds with another canonical hash.
    pub mismatched: Vec<String>,
    /// Live rows beyond the restored ones: drift, not a failure.
    pub live_only: u64,
}

impl LiveCompare {
    /// Whether the drill fails: a restored row missing or different live.
    pub fn failed(&self) -> bool {
        !self.missing.is_empty() || !self.mismatched.is_empty()
    }
}

/// Restore `package` as a new store at `into`, and compare it with the
/// live store directory `live` when `compare_live` is set. Neither `into`
/// nor its staging directory `<into>.partial` may be, hold or sit inside
/// `live`: this is a scratch restore, and
/// replacing the live store is an offline operator step (D169).
///
/// # Errors
///
/// [`StoreError::Invalid`], before anything is written, if `into` and
/// `live` overlap, a path cannot be resolved, or `compare_live` is set and
/// `live` holds no store; otherwise as [`crate::dialog_backup::restore`],
/// or a read error.
pub fn restore(package: &Path, into: &Path, live: &Path, compare_live: bool) -> Result<Restored> {
    // The restore also stages in, and may clear, `<into>.partial`.
    for target in [into.to_path_buf(), crate::dialog_backup::partial_of(into)] {
        if overlap(&target, live)? {
            return Err(StoreError::Invalid(format!(
                "dialogs package-restore: {} overlaps the live store {}; restore into a \
                 separate directory. Nothing was written",
                target.display(),
                live.display()
            )));
        }
    }
    if compare_live && !live.join(DIALOGS_FILE).is_file() {
        return Err(StoreError::Invalid(format!(
            "dialogs package-restore: no live store at {}",
            live.display()
        )));
    }
    let dialogs = crate::dialog_backup::restore(package, into)?;
    let restored = rows(&SqliteDialogs::open_read_only(&into.join(DIALOGS_FILE))?)?;
    let hashes: Vec<String> = restored.iter().map(|(_, h)| h.clone()).collect();
    let compared = compare_live.then(|| compare(&restored, live)).transpose()?;
    Ok(Restored {
        package: package.display().to_string(),
        store: into.display().to_string(),
        dialogs,
        store_digest: crate::dialog_backfill::digest(&hashes),
        live: compared,
    })
}

/// Whether `a` and `b` are the same directory or one lies inside the
/// other, once `..` and symlinks in their existing part are resolved.
///
/// # Errors
///
/// [`StoreError::Invalid`] if a path cannot be resolved.
pub fn overlap(a: &Path, b: &Path) -> Result<bool> {
    let (a, b) = (resolved(a)?, resolved(b)?);
    Ok(a.starts_with(&b) || b.starts_with(&a))
}

/// `path` with its longest existing ancestor canonicalized and the rest
/// appended. A `..` in the part that does not exist yet cannot be resolved
/// against the filesystem, so it is refused (it has no file name). Windows
/// has already collapsed `..` lexically in [`std::path::absolute`], as its
/// own path resolution does.
fn resolved(path: &Path) -> Result<PathBuf> {
    let invalid = |why: String| StoreError::Invalid(format!("{}: {why}", path.display()));
    let abs = std::path::absolute(path).map_err(|e| invalid(e.to_string()))?;
    let mut base = abs.as_path();
    let mut tail: Vec<&std::ffi::OsStr> = Vec::new();
    while !base.exists() {
        let name = base
            .file_name()
            .ok_or_else(|| invalid("cannot be resolved".into()))?;
        tail.push(name);
        base = base
            .parent()
            .ok_or_else(|| invalid("no existing ancestor".into()))?;
    }
    let mut out = base.canonicalize().map_err(|e| invalid(e.to_string()))?;
    out.extend(tail.iter().rev());
    Ok(out)
}

/// Every row's id and canonical hash.
fn rows(store: &SqliteDialogs) -> Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    store.scan(&mut |r| {
        let hash = r.canonical_hash();
        out.push((r.id, hash));
        Ok(())
    })?;
    Ok(out)
}

/// Check each restored row against the live store in `dir`, read only.
fn compare(restored: &[(String, String)], dir: &Path) -> Result<LiveCompare> {
    let live = SqliteDialogs::open_read_only(&dir.join(DIALOGS_FILE))?;
    let mut out = LiveCompare {
        live_rows: live.count()?,
        ..LiveCompare::default()
    };
    for (id, hash) in restored {
        match live.get(id)? {
            None => out.missing.push(id.clone()),
            Some(r) if r.canonical_hash() == *hash => out.matched += 1,
            Some(_) => out.mismatched.push(id.clone()),
        }
    }
    let present = out.matched + out.mismatched.len() as u64;
    out.live_only = out.live_rows.saturating_sub(present);
    Ok(out)
}
