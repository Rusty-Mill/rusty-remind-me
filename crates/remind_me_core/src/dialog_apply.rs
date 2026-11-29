//! The dialog backfill apply (#528, D168). Nano's go builds it (D167);
//! running it on a live store still waits for the restore drill and his
//! separate go (D144, D3).
//!
//! Appends a [`Planned`] backfill's rows to the dialog store, never writing
//! `memories`. [`apply`] itself refuses, before any backup or write, a plan
//! with findings or one whose `append_digest` is not the approved one. A
//! backup package of the dialog store comes first.
//! Rows go in batches, each re-checked against `memories` under the
//! database lock and written blob first, then row (D76). A crash leaves a
//! prefix: rerun the dry run and apply its new digest. Afterwards every
//! planned row must be in the store with its planned hash, and its blob
//! must hold the bytes that hash names.

use crate::db::dialogs::{dir_beside, DialogLog, DialogRecord, DialogStore, NewDialog};
use crate::db::memories::Memories;
use crate::db::sqlite::{SqliteDialogs, DIALOGS_FILE};
use crate::db::{Result, Store, StoreError};
use crate::dialog_backfill::{fingerprint, Append, Planned, Report};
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

/// Why an apply failed.
#[derive(Debug)]
pub enum ApplyError {
    /// Refused before any backup or write.
    Refused(Refused),
    /// A backup, write, read or check failed part way.
    Store(StoreError),
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused(r) => r.fmt(f),
            Self::Store(e) => e.fmt(f),
        }
    }
}

impl From<StoreError> for ApplyError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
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
fn gate(planned: &Planned, expected: &str) -> std::result::Result<(), Refused> {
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

/// Refuse `planned` unless it has no findings and its `append_digest` is
/// `approved`; then back up the dialog store, and append and verify the
/// plan's rows.
///
/// # Errors
///
/// [`ApplyError::Refused`], naming the first reason, with nothing read
/// from or written to the dialog store. [`ApplyError::Store`] if the
/// backup, a write or a read fails, if a planned `memories` row changed
/// since the plan (rerun the dry run), or if a planned row is not in the
/// store afterwards with its planned hash and blob.
pub fn apply(
    db: &Database,
    planned: Planned,
    approved: &str,
) -> std::result::Result<Applied, ApplyError> {
    gate(&planned, approved).map_err(ApplyError::Refused)?;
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

/// Whether `current` is still the row planned: every column the plan read,
/// so a change to what groups it (such as its import) stops the run too.
fn unchanged(current: &crate::models::Memory, append: &Append) -> bool {
    fingerprint(current) == fingerprint(&append.row)
}

/// Check every planned row is stored with its planned hash and a blob
/// holding the bytes it names, and count rows beyond the plan's target.
fn verify(dir: &Path, planned: &Planned, applied: &mut Applied) -> Result<()> {
    let file = dir.join(DIALOGS_FILE);
    if planned.appends.is_empty() && !file.is_file() {
        return Ok(());
    }
    let dialogs = SqliteDialogs::open_read_only(&file)?;
    let blobs = crate::blobs::BlobStore::new(dir.join("blobs"));
    for append in &planned.appends {
        let stored = dialogs
            .get(&append.row.id)?
            .filter(|r| r.canonical_hash() == append.record.canonical_hash())
            .ok_or_else(|| {
                StoreError::Engine(format!(
                    "dialogs backfill --apply: row {} is not in the store as planned",
                    append.row.id
                ))
            })?;
        check_blob(&blobs, &stored)?;
        applied.verified += 1;
    }
    applied.appended_since = dialogs.count()?.saturating_sub(planned.report.target_rows);
    Ok(())
}

/// Fail unless `record`'s blob exists and hashes to its `body_hash`.
fn check_blob(blobs: &crate::blobs::BlobStore, record: &DialogRecord) -> Result<()> {
    let bytes = blobs
        .get(&record.body_hash)
        .map_err(|e| StoreError::Engine(format!("dialog blob: {e}")))?;
    if bytes.is_some_and(|b| crate::blobs::content_key(&b) == record.body_hash) {
        return Ok(());
    }
    Err(StoreError::Engine(format!(
        "dialogs backfill --apply: row {}'s blob is missing or does not match its hash",
        record.id
    )))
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

    /// A database with one imported dialog row, applied: its directory,
    /// the dialog store directory and the plan that was applied.
    fn applied_one(name: &str) -> (PathBuf, PathBuf, Planned) {
        let root = std::env::temp_dir().join(format!(
            "rrm_apply_unit_{name}_{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let db = Database::open(root.join("remind_me.db")).unwrap();
        Memories::new(&db.store())
            .insert(&crate::db::memories::NewMemory {
                category: DIALOG_CATEGORY.into(),
                source: "import".into(),
                metadata: serde_json::json!({ "import_id": "imp_1" }),
                ..crate::db::memories::NewMemory::new("mem_a", "a body", "2026-07-31T00:00:00Z")
            })
            .unwrap();
        let p = crate::dialog_backfill::planned(&db.store()).unwrap();
        let digest = p.report.append_digest.clone();
        apply(&db, p.clone(), &digest).unwrap();
        let dir = store_dir(&db.store()).unwrap();
        (root, dir, p)
    }

    fn blob_path(dir: &Path, p: &Planned) -> PathBuf {
        crate::blobs::BlobStore::new(dir.join("blobs")).path(&p.appends[0].record.body_hash)
    }

    #[test]
    fn verify_refuses_a_row_whose_blob_is_missing_or_altered() {
        let (root, dir, p) = applied_one("blob");
        let mut ok = Applied::default();
        verify(&dir, &p, &mut ok).unwrap();
        assert_eq!(ok.verified, 1);

        std::fs::write(blob_path(&dir, &p), b"other bytes").unwrap();
        let mut corrupt = Applied::default();
        let err = verify(&dir, &p, &mut corrupt).unwrap_err().to_string();
        assert!(err.contains("blob") && err.contains("mem_a"), "{err}");
        assert_eq!(corrupt.verified, 0, "no false verified count");

        std::fs::remove_file(blob_path(&dir, &p)).unwrap();
        let mut missing = Applied::default();
        let err = verify(&dir, &p, &mut missing).unwrap_err().to_string();
        assert!(err.contains("missing"), "{err}");
        assert_eq!(missing.verified, 0);
        let _ = std::fs::remove_dir_all(root);
    }
}
