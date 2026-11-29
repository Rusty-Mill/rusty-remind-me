//! The dialog backfill apply (#528, D168). Nano's go builds it (D167);
//! running it on a live store still waits for the restore drill and his
//! separate go (D144, D3).
//!
//! Appends a [`Planned`] backfill's rows to the dialog store, never writing
//! `memories`. The plan must match the `append_digest` its dry run reported
//! and have no findings. A backup package of the dialog store comes first.
//! Rows go in batches, each re-checked against `memories` under the
//! database lock and written blob first, then row (D76). A crash leaves a
//! prefix: rerun the dry run and apply its new digest. Afterwards every
//! planned row must be in the store with its planned hash.

use crate::db::dialogs::{dir_beside, DialogLog, DialogStore, NewDialog};
use crate::db::memories::Memories;
use crate::db::sqlite::{SqliteDialogs, DIALOGS_FILE};
use crate::db::{Result, Store, StoreError};
use crate::dialog_backfill::{Append, Planned, Report};
use crate::dialog_reconcile::as_record;
use crate::models::DIALOG_CATEGORY;
use crate::Database;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Rows appended per hold of the database lock.
pub const BATCH: usize = 256;

/// Why an apply refused before writing anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The plan has findings that would stop the apply (drift, orphans,
    /// bad blobs).
    Findings(usize),
    /// The plan differs from the dry run that was approved.
    Digest { expected: String, planned: String },
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Findings(n) => write!(
                f,
                "dialogs backfill --apply: the plan has {n} findings; nothing was written"
            ),
            Self::Digest { expected, planned } => write!(
                f,
                "dialogs backfill --apply: the plan's append_digest is {planned}, not {expected}; \
                 nothing was written. Rerun the dry run and pass its append_digest"
            ),
        }
    }
}

/// What an apply did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Applied {
    /// The pre-apply package of the dialog store, or `None` when there was
    /// no store to package yet.
    pub backup: Option<String>,
    /// Planned rows written now, and those an earlier run or the shadow
    /// write had already written identically.
    pub appended: u64,
    pub already_present: u64,
    /// Planned rows found in the store with their planned hash afterwards.
    pub verified: u64,
    /// Rows in the store afterwards beyond the plan's target, such as
    /// captures the shadow write added during the run.
    pub appended_since: u64,
    /// The dry-run report the apply carried out.
    pub plan: Report,
}

/// Refuse `planned` unless it has no findings and its `append_digest` is
/// `expected`.
///
/// # Errors
///
/// [`Refused`] naming the first reason.
pub fn gate(planned: &Planned, expected: &str) -> std::result::Result<(), Refused> {
    let findings = planned.report.findings();
    if findings > 0 {
        return Err(Refused::Findings(findings));
    }
    if planned.report.append_digest != expected {
        return Err(Refused::Digest {
            expected: expected.to_owned(),
            planned: planned.report.append_digest.clone(),
        });
    }
    Ok(())
}

/// Back up the dialog store, then append and verify `planned`'s rows. The
/// caller has passed [`gate`].
///
/// # Errors
///
/// [`StoreError`] if the backup, a write or a read fails, if a planned
/// `memories` row changed since the plan (rerun the dry run), or if a
/// planned row is not in the store afterwards with its planned hash.
pub fn apply(db: &Database, planned: Planned) -> Result<Applied> {
    let dir = {
        let store = db.store();
        store_dir(&store)?
    };
    let backup = {
        let store = db.store();
        backup(&store, &dir)?
    };
    let mut applied = Applied {
        backup,
        ..Applied::default()
    };
    for batch in planned.appends.chunks(BATCH) {
        let store = db.store();
        append_batch(&store, &dir, batch, &mut applied)?;
    }
    verify(&dir, &planned, &mut applied)?;
    applied.plan = planned.report;
    Ok(applied)
}

/// The dialog store directory beside `store`'s database.
fn store_dir(store: &Store<'_>) -> Result<PathBuf> {
    store
        .path()
        .and_then(dir_beside)
        .ok_or_else(|| StoreError::Invalid("dialogs backfill --apply needs a database file".into()))
}

/// Package the dialog store into `backups/pre-backfill-<time>.dialogs`
/// (D78), if it exists yet.
fn backup(store: &Store<'_>, dir: &Path) -> Result<Option<String>> {
    if !dir.join(DIALOGS_FILE).is_file() {
        return Ok(None);
    }
    let backups =
        crate::backup::backup_dir(store).map_err(|e| StoreError::Engine(e.to_string()))?;
    std::fs::create_dir_all(&backups)
        .map_err(|e| StoreError::Engine(format!("{}: {e}", backups.display())))?;
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%S%6fZ");
    let dest = backups.join(format!(
        "pre-backfill-{stamp}.{}",
        crate::dialog_backup::EXTENSION
    ));
    crate::dialog_backup::create(dir, &dest)?;
    Ok(Some(dest.to_string_lossy().into_owned()))
}

/// Append one batch under the held database lock, after checking each
/// `memories` row is still the one planned.
fn append_batch(
    store: &Store<'_>,
    dir: &Path,
    batch: &[Append],
    applied: &mut Applied,
) -> Result<()> {
    let memories = Memories::new(store);
    let mut log = DialogLog::new(
        SqliteDialogs::open(dir)?,
        crate::blobs::BlobStore::new(dir.join("blobs")),
    );
    for append in batch {
        let current = memories
            .get_live(&append.row.id)?
            .filter(|m| m.category == DIALOG_CATEGORY);
        if !current.is_some_and(|m| unchanged(&m, append)) {
            return Err(StoreError::Engine(format!(
                "dialogs backfill --apply: row {} changed since the plan; \
                 rerun the dry run and apply its new append_digest",
                append.row.id
            )));
        }
        let r = &append.record;
        let written = log.record(&NewDialog {
            id: &r.id,
            capture_id: &r.capture_id,
            session_id: r.session_id.as_deref(),
            project: r.project.as_deref(),
            created_at: &r.created_at,
            body: &append.row.content,
        })?;
        match written {
            crate::db::dialogs::Appended::Inserted => applied.appended += 1,
            crate::db::dialogs::Appended::Duplicate => applied.already_present += 1,
        }
    }
    Ok(())
}

/// Whether `current` still becomes the planned record.
fn unchanged(current: &crate::models::Memory, append: &Append) -> bool {
    let mut now = as_record(current);
    now.capture_id.clone_from(&append.record.capture_id);
    now.canonical_hash() == append.record.canonical_hash()
}

/// Check every planned row is stored with its planned hash, and count
/// rows beyond the plan's target.
fn verify(dir: &Path, planned: &Planned, applied: &mut Applied) -> Result<()> {
    let file = dir.join(DIALOGS_FILE);
    if planned.appends.is_empty() && !file.is_file() {
        return Ok(());
    }
    let dialogs = SqliteDialogs::open_read_only(&file)?;
    for append in &planned.appends {
        let stored = dialogs.get(&append.row.id)?;
        if stored.map(|r| r.canonical_hash()) != Some(append.record.canonical_hash()) {
            return Err(StoreError::Engine(format!(
                "dialogs backfill --apply: row {} is not in the store as planned",
                append.row.id
            )));
        }
        applied.verified += 1;
    }
    applied.appended_since = dialogs.count()?.saturating_sub(planned.report.target_rows);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planned(report: Report) -> Planned {
        Planned {
            report,
            appends: Vec::new(),
        }
    }

    #[test]
    fn the_gate_refuses_findings_before_the_digest() {
        let clean = Report {
            append_digest: "d".into(),
            ..Report::default()
        };
        assert_eq!(gate(&planned(clean.clone()), "d"), Ok(()));
        assert!(matches!(
            gate(&planned(clean.clone()), "e"),
            Err(Refused::Digest { .. })
        ));
        let drifted = Report {
            drift: vec!["mem_1".into()],
            no_memory: vec!["mem_2".into()],
            ..clean
        };
        assert_eq!(gate(&planned(drifted), "d"), Err(Refused::Findings(2)));
    }
}
