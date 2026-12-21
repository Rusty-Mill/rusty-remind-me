//! The S2 strip and its rollback (#1655, D219, D225, D229). Nano's go
//! builds it (D226); running it on a live store also needs a week of clean
//! daily `dialogs check --full` in primary and a dry run with no refusals.
//!
//! [`plan`] is the dry run: every live `memories` dialog row whose text the
//! store keeps ([`crate::dialog::is_store_dialog`]) and that is not a stub
//! yet is checked against its store row and blob (D225): the blob exists,
//! has the row's size, hashes to its `body_hash` and equals the `memories`
//! text. Any failure refuses the whole strip. The report's `strip_digest`
//! names the rows to strip. The dry run alone also counts the revisions of
//! store dialogs that still hold text (pre-#408 `recapture` revisions,
//! D1046): the strip leaves them as they are, so the count is information,
//! not a refusal, and [`apply`] never reads them.
//!
//! [`apply`] refuses outside primary, on any refusal, and on a digest other
//! than the approved one, before any backup or write. It takes an engine
//! backup (`pre-strip-<time>`), sets the strip marker beside the store,
//! then strips in batches, each one transaction: every row is read and its
//! blob hashed again before it becomes a body-less stub (content emptied,
//! `metadata.dialog_store` and `metadata.stripped_at` set, vectors
//! dropped). A failure rolls its batch back and stops the run; a rerun
//! skips stubbed rows (dry run again, new digest). Afterwards every planned
//! row must be a stub whose blob hashes to its `body_hash`.
//!
//! While the marker exists the database opens in primary only
//! ([`refuse_unless_primary`]), and new captures write their `memories`
//! dialog row as a stub ([`stubs_new_rows`]). [`restore`] writes each
//! stub's text back from the store, checked by hash, and removes the marker
//! once no stub is left: the way back before setting the mode to shadow.

use crate::blobs::{content_key, BlobStore};
use crate::db::dialogs::{dir_beside, DialogRecord, DialogStore};
use crate::db::history::Revisions;
use crate::db::memories::Memories;
use crate::db::sqlite::{SqliteDialogs, DIALOGS_FILE};
use crate::db::{Result, Store, StoreError};
use crate::dialog::{is_store_dialog, is_stub, STUB_KEY};
use crate::dialog_shadow::Mode;
use crate::models::{Memory, DIALOG_CATEGORY};
use crate::Database;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Rows stripped or restored per transaction.
pub const BATCH: usize = crate::dialog_apply::BATCH;

/// The file beside the dialog store that says a strip has run.
pub const MARKER: &str = "stripped";

/// Metadata key holding when a row was stripped.
pub const STRIPPED_AT_KEY: &str = "stripped_at";

/// What [`plan`] found. Lists hold memory ids.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// Live dialog rows whose text the store keeps.
    pub store_dialogs: u64,
    pub already_stubbed: u64,
    pub would_strip: u64,
    /// Bytes of `memories` text the strip empties.
    pub would_free_bytes: u64,
    /// Rows the store does not hold.
    pub no_store_row: Vec<String>,
    pub blob_missing: Vec<String>,
    /// Blobs of the wrong size or hash.
    pub blob_mismatch: Vec<String>,
    /// Blobs that differ from the `memories` text.
    pub body_differs: Vec<String>,
    /// sha256 over the sorted (id, canonical hash) of the rows to strip.
    pub strip_digest: String,
    /// Revisions of store dialogs that still hold text, which the strip
    /// leaves as they are (D1046). Not a refusal. `None` when not counted:
    /// a report from a daemon that predates the count.
    #[serde(default)]
    pub revision_text: Option<RevisionText>,
}

/// Revisions of store dialogs whose snapshot still holds text (D1046).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionText {
    pub revisions: u64,
    /// Bytes of text those revisions hold.
    pub bytes: u64,
}

impl Report {
    /// Refusals: any one stops the strip.
    pub fn findings(&self) -> usize {
        self.no_store_row.len()
            + self.blob_missing.len()
            + self.blob_mismatch.len()
            + self.body_differs.len()
    }
}

/// A row [`apply`] strips: its id and its store row's canonical hash.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Planned {
    id: String,
    hash: String,
}

/// The dialog store directory beside `store`'s database, which must exist.
fn store_dir(store: &Store<'_>) -> Result<PathBuf> {
    let dir = store.path().and_then(dir_beside).ok_or_else(|| {
        StoreError::Invalid("the strip needs a database file with a dialog store beside it".into())
    })?;
    if !dir.join(DIALOGS_FILE).is_file() {
        return Err(StoreError::Invalid(format!(
            "no dialog store at {}",
            dir.display()
        )));
    }
    Ok(dir)
}

/// Why a row cannot be stripped.
enum Refusal {
    BlobMissing,
    BlobMismatch,
    BodyDiffers,
}

/// Check `record`'s blob against itself and against `body` (D225).
fn check_blob(blobs: &BlobStore, record: &DialogRecord, body: &str) -> Result<Option<Refusal>> {
    let bytes = blobs
        .get(&record.body_hash)
        .map_err(|e| StoreError::Engine(format!("dialog blob of {}: {e}", record.id)))?;
    let Some(bytes) = bytes else {
        return Ok(Some(Refusal::BlobMissing));
    };
    if bytes.len() as u64 != record.body_bytes || content_key(&bytes) != record.body_hash {
        return Ok(Some(Refusal::BlobMismatch));
    }
    if bytes != body.as_bytes() {
        return Ok(Some(Refusal::BodyDiffers));
    }
    Ok(None)
}

/// Live store dialog rows of `store`, sensitive and quarantined ones too.
fn store_dialogs(store: &Store<'_>) -> Result<Vec<Memory>> {
    Ok(Memories::new(store)
        .exportable(false, Some(DIALOG_CATEGORY), &[])?
        .into_iter()
        .filter(is_store_dialog)
        .collect())
}

/// The dry run's report and the rows it would strip.
fn plan_rows(store: &Store<'_>) -> Result<(Report, Vec<Planned>)> {
    let dir = store_dir(store)?;
    let dialogs = SqliteDialogs::open_read_only(&dir.join(DIALOGS_FILE))?;
    let blobs = BlobStore::new(dir.join("blobs"));
    let mut report = Report::default();
    let mut rows = Vec::new();
    for m in store_dialogs(store)? {
        report.store_dialogs += 1;
        if is_stub(&m) {
            report.already_stubbed += 1;
            continue;
        }
        let Some(record) = dialogs.get(&m.id)? else {
            report.no_store_row.push(m.id);
            continue;
        };
        match check_blob(&blobs, &record, &m.content)? {
            Some(Refusal::BlobMissing) => report.blob_missing.push(m.id),
            Some(Refusal::BlobMismatch) => report.blob_mismatch.push(m.id),
            Some(Refusal::BodyDiffers) => report.body_differs.push(m.id),
            None => {
                report.would_free_bytes += m.content.len() as u64;
                rows.push(Planned {
                    id: m.id,
                    hash: record.canonical_hash(),
                });
            }
        }
    }
    rows.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    report.would_strip = rows.len() as u64;
    report.strip_digest = digest(&rows);
    Ok((report, rows))
}

/// The revisions of `store`'s store dialogs that still hold text (D1046).
fn revision_text(store: &Store<'_>) -> Result<RevisionText> {
    let revisions = Revisions::new(store);
    let mut count = RevisionText::default();
    for m in store_dialogs(store)? {
        for revision in revisions.list(&m.id, usize::MAX)? {
            if revision.content.is_empty() {
                continue;
            }
            count.revisions += 1;
            count.bytes += revision.content.len() as u64;
        }
    }
    Ok(count)
}

/// sha256 over each row's `id\thash\n`, in id order.
fn digest(rows: &[Planned]) -> String {
    let text: String = rows
        .iter()
        .map(|r| format!("{}\t{}\n", r.id, r.hash))
        .collect();
    content_key(text.as_bytes())
}

/// The strip's dry run, with the revision count (D1046). Writes nothing.
///
/// # Errors
///
/// [`StoreError::Invalid`] with no dialog store; the store's error if
/// either store or a blob cannot be read.
pub fn plan(store: &Store<'_>) -> Result<Report> {
    let (mut report, _) = plan_rows(store)?;
    report.revision_text = Some(revision_text(store)?);
    Ok(report)
}

/// Why an apply refused before any backup or write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    NotPrimary,
    /// Off Unix, where a directory entry cannot be synced, so the marker
    /// could not be published durably (see [`set_marker`]).
    NotUnix,
    Findings(usize),
    Digest {
        expected: String,
        planned: String,
    },
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotPrimary => write!(
                f,
                "dialogs strip --apply: REMIND_ME_DIALOG_STORE is not primary; nothing was written"
            ),
            Self::NotUnix => write!(
                f,
                "dialogs strip --apply: the strip runs on Unix only, where its marker can be \
                 published durably; nothing was written"
            ),
            Self::Findings(n) => write!(
                f,
                "dialogs strip --apply: the dry run has {n} refusals; nothing was written"
            ),
            Self::Digest { expected, planned } => write!(
                f,
                "dialogs strip --apply: the plan's strip_digest is {planned}, not {expected}; \
                 nothing was written. Rerun the dry run and pass its strip_digest"
            ),
        }
    }
}

/// Why an apply or restore failed.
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

/// What [`apply`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Applied {
    /// The pre-strip engine backup.
    pub backup: String,
    pub stripped: u64,
    /// Planned rows found as stubs with a sound blob afterwards.
    pub verified: u64,
    /// The dry run the apply carried out.
    pub plan: Report,
}

/// Strip the rows of the dry run whose `strip_digest` is `approved`.
///
/// # Errors
///
/// [`ApplyError::Refused`] outside primary, on any refusal or another
/// digest, with nothing written. [`ApplyError::Store`] if the backup, a
/// read or a write fails, a row changed since the plan (that batch is
/// rolled back; rerun the dry run), or a planned row is not a sound stub
/// afterwards.
pub fn apply(db: &Database, approved: &str) -> std::result::Result<Applied, ApplyError> {
    if crate::dialog_shadow::mode() != Mode::Primary {
        return Err(ApplyError::Refused(Refused::NotPrimary));
    }
    let store = db.store();
    if store.is_read_only() {
        return Err(crate::db::node_mode::refusal().into());
    }
    let (report, rows) = plan_rows(&store)?;
    if report.findings() > 0 {
        return Err(ApplyError::Refused(Refused::Findings(report.findings())));
    }
    if report.strip_digest != approved {
        return Err(ApplyError::Refused(Refused::Digest {
            expected: approved.to_string(),
            planned: report.strip_digest,
        }));
    }
    if !cfg!(unix) {
        return Err(ApplyError::Refused(Refused::NotUnix));
    }
    let backup = crate::backup::create_backup(&store, "pre-strip")
        .map_err(|e| StoreError::Engine(format!("pre-strip backup: {e}")))?
        .path;
    let dir = store_dir(&store)?;
    // Under the write gate, so no capture sees the marker (and writes a
    // stub) before its publication is durable ([`insert_dialog_row`]).
    store.transaction(|_| {
        set_marker(&dir, &crate::dialog_backup::sync_dir, &|p| {
            std::fs::remove_file(p)
        })
    })?;
    let stamp = chrono::Utc::now().to_rfc3339();
    let mut applied = Applied {
        backup,
        ..Applied::default()
    };
    for batch in rows.chunks(BATCH) {
        applied.stripped += store.transaction(|page| strip_batch(page, &dir, batch, &stamp))?;
    }
    applied.verified = verify(&store, &dir, &rows)?;
    applied.plan = report;
    Ok(applied)
}

/// Strip one batch inside its transaction, checking each row again first.
fn strip_batch(page: &Store<'_>, dir: &Path, batch: &[Planned], stamp: &str) -> Result<u64> {
    let dialogs = SqliteDialogs::open_read_only(&dir.join(DIALOGS_FILE))?;
    let blobs = BlobStore::new(dir.join("blobs"));
    let memories = Memories::new(page);
    for row in batch {
        let changed = || {
            StoreError::Engine(format!(
                "dialogs strip --apply: row {} changed since the plan; this batch was rolled \
                 back. Rerun the dry run and apply its new strip_digest",
                row.id
            ))
        };
        let m = memories
            .get_live(&row.id)?
            .filter(|m| is_store_dialog(m) && !is_stub(m))
            .ok_or_else(changed)?;
        let record = dialogs
            .get(&row.id)?
            .filter(|r| r.canonical_hash() == row.hash)
            .ok_or_else(changed)?;
        if check_blob(&blobs, &record, &m.content)?.is_some() {
            return Err(changed());
        }
        let mut metadata = m.metadata.clone();
        metadata[STUB_KEY] = serde_json::json!(true);
        metadata[STRIPPED_AT_KEY] = serde_json::json!(stamp);
        memories.set_dialog_body(&row.id, "", &metadata)?;
        crate::vectors::delete_chunks_for_memory(page, &row.id)?;
    }
    Ok(batch.len() as u64)
}

/// Check every planned row is a stub whose blob hashes to its `body_hash`.
fn verify(store: &Store<'_>, dir: &Path, rows: &[Planned]) -> Result<u64> {
    let dialogs = SqliteDialogs::open_read_only(&dir.join(DIALOGS_FILE))?;
    let blobs = BlobStore::new(dir.join("blobs"));
    let memories = Memories::new(store);
    for row in rows {
        let sound = memories.get_live(&row.id)?.is_some_and(|m| is_stub(&m))
            && dialogs
                .get(&row.id)?
                .is_some_and(|r| sound_blob(&blobs, &r));
        if !sound {
            return Err(StoreError::Engine(format!(
                "dialogs strip --apply: row {} is not a stub with a sound blob afterwards",
                row.id
            )));
        }
    }
    Ok(rows.len() as u64)
}

/// Whether `record`'s blob exists and hashes to its `body_hash`.
fn sound_blob(blobs: &BlobStore, record: &DialogRecord) -> bool {
    sound_body(blobs, record).is_some()
}

/// `record`'s body, when its blob exists, has its size, hashes to its
/// `body_hash` and is UTF-8.
fn sound_body(blobs: &BlobStore, record: &DialogRecord) -> Option<String> {
    let bytes = blobs.get(&record.body_hash).ok().flatten()?;
    let sound = bytes.len() as u64 == record.body_bytes && content_key(&bytes) == record.body_hash;
    sound.then(|| String::from_utf8(bytes).ok()).flatten()
}

/// Publish the strip marker durably before the first stub commits, so a
/// power loss can never keep stubs and lose the marker that keeps shadow
/// and off closed. The text goes to a `.partial` file, synced, then renamed
/// into place and the directory synced (`sync_dir`). If that last sync
/// fails, the new marker is taken away again, so no capture acts on a
/// marker that may not survive. A marker already there (a rerun) is only
/// synced again: a failure then leaves it, never weakening an earlier,
/// durable publication. Unix only ([`Refused::NotUnix`]): elsewhere a
/// directory entry cannot be synced.
fn set_marker(
    dir: &Path,
    sync_dir: &dyn Fn(&Path) -> Result<()>,
    remove: &dyn Fn(&Path) -> std::io::Result<()>,
) -> Result<()> {
    use std::io::Write;
    let path = dir.join(MARKER);
    if path.is_file() {
        return sync_dir(dir);
    }
    let partial = dir.join(format!("{MARKER}.partial"));
    let io = |p: &Path, e: std::io::Error| StoreError::Engine(format!("{}: {e}", p.display()));
    let written = std::fs::File::create(&partial)
        .and_then(|mut file| {
            file.write_all(chrono::Utc::now().to_rfc3339().as_bytes())?;
            file.sync_all()
        })
        .map_err(|e| io(&partial, e));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&partial);
        return Err(e);
    }
    std::fs::rename(&partial, &path).map_err(|e| io(&path, e))?;
    if let Err(e) = sync_dir(dir) {
        // Not known to be durable: take it back, so captures keep full text.
        // If that fails too, the marker stays, and every capture that would
        // trust it syncs the directory first or fails ([`insert_dialog_row`]).
        return match remove(&path) {
            Ok(()) => Err(e),
            Err(undo) => Err(StoreError::Engine(format!(
                "{e}; and the marker {} could not be removed: {undo}",
                path.display()
            ))),
        };
    }
    Ok(())
}

/// Remove the strip marker durably.
fn remove_marker(dir: &Path) -> Result<()> {
    let path = dir.join(MARKER);
    match std::fs::remove_file(&path) {
        Ok(()) => crate::dialog_backup::sync_dir(dir),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(StoreError::Engine(format!("{}: {e}", path.display()))),
    }
}

/// Whether a strip has run on the store beside `db_path`.
fn marked(db_path: &Path) -> bool {
    dir_beside(db_path).is_some_and(|d| d.join(MARKER).is_file())
}

/// Refuse to open the database at `db_path` in shadow or off once a strip
/// has run: those modes read `memories`, whose dialog rows are stubs
/// (D229). Run `dialogs restore-bodies --apply` in primary first.
///
/// # Errors
///
/// [`StoreError::Invalid`] naming the way back.
pub fn refuse_unless_primary(db_path: &Path) -> Result<()> {
    if !marked(db_path) || crate::dialog_shadow::mode() == Mode::Primary {
        return Ok(());
    }
    Err(StoreError::Invalid(format!(
        "a dialog strip has run on {} (its dialog rows in memories hold no text), so it opens \
         in REMIND_ME_DIALOG_STORE=primary only. To go back to shadow, run \
         `rusty-remind-me dialogs restore-bodies --apply` in primary first",
        db_path.display()
    )))
}

/// Whether a new dialog row is written to `memories` as a stub: in primary,
/// once a strip has run, so text does not grow back (D231).
pub fn stubs_new_rows(store: &Store<'_>) -> bool {
    crate::dialog_shadow::mode() == Mode::Primary && store.path().is_some_and(marked)
}

/// Insert the new dialog row `row` into `memories`, as a stub when
/// [`stubs_new_rows`] says so (D231). The check and the insert are one
/// atomic step, so [`restore`]'s last check for stubs, which runs under the
/// same write gate, cannot fall between them. Returns whether it was a stub.
///
/// A stub is written only after the store directory is synced, making the
/// marker it trusts durable: a marker left by a publication whose sync and
/// cleanup both failed ([`set_marker`]) is never trusted as it stands. If
/// the sync fails, the capture fails and writes nothing to `memories`.
///
/// # Errors
///
/// The store's error if the insert fails; [`StoreError::Engine`] when the
/// marker cannot be made durable.
pub(crate) fn insert_dialog_row(
    store: &Store<'_>,
    row: &mut crate::db::memories::NewMemory,
    at: &str,
) -> Result<bool> {
    store.atomically(|page| {
        let marker_dir = stubs_new_rows(page)
            .then(|| page.path().and_then(dir_beside))
            .flatten();
        insert_row(
            page,
            row,
            at,
            marker_dir.as_deref(),
            &crate::dialog_backup::sync_dir,
        )
    })
}

/// [`insert_dialog_row`]'s write: a stub, after `sync_dir` makes the marker
/// in `marker_dir` durable, or the row as given when there is no marker.
fn insert_row(
    page: &Store<'_>,
    row: &mut crate::db::memories::NewMemory,
    at: &str,
    marker_dir: Option<&Path>,
    sync_dir: &dyn Fn(&Path) -> Result<()>,
) -> Result<bool> {
    if let Some(dir) = marker_dir {
        sync_dir(dir).map_err(|e| {
            StoreError::Engine(format!(
                "the strip marker in {} could not be made durable, so this capture is refused: {e}",
                dir.display()
            ))
        })?;
        row.content = String::new();
        mark_stub(&mut row.metadata, at);
    }
    Memories::new(page).insert(row)?;
    Ok(marker_dir.is_some())
}

/// Make `metadata` a stub's, stamped `at`.
pub fn mark_stub(metadata: &mut serde_json::Value, at: &str) {
    if !metadata.is_object() {
        *metadata = serde_json::json!({});
    }
    metadata[STUB_KEY] = serde_json::json!(true);
    metadata[STRIPPED_AT_KEY] = serde_json::json!(at);
}

/// What [`restore`] found or did. Lists hold memory ids.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Restored {
    pub stubs: u64,
    /// Stubs restored, or with `apply` unset, restorable.
    pub restored: u64,
    pub no_store_row: Vec<String>,
    /// Blobs missing, or of the wrong size or hash.
    pub blob_unreadable: Vec<String>,
    /// Whether the strip marker was removed (no stub left).
    pub marker_removed: bool,
    /// Stubs found by the last check before the marker goes (a capture
    /// that landed during the restore): the marker stays; run it again.
    #[serde(default)]
    pub stubs_left: u64,
}

impl Restored {
    /// Stubs that could not be restored.
    pub fn findings(&self) -> usize {
        self.no_store_row.len() + self.blob_unreadable.len()
    }
}

/// Write each stub's text back from the store, checked by hash, with its
/// stub keys removed; with `apply` unset, count only. Stubs the store cannot
/// give are listed and left. The marker goes once no stub is left, checked
/// under the write gate.
///
/// # Errors
///
/// [`StoreError::Invalid`] with no dialog store; the store's error if a
/// read or write fails (that batch is rolled back).
pub fn restore(db: &Database, apply: bool) -> Result<Restored> {
    let store = db.store();
    if apply && store.is_read_only() {
        return Err(crate::db::node_mode::refusal());
    }
    let dir = store_dir(&store)?;
    let dialogs = SqliteDialogs::open_read_only(&dir.join(DIALOGS_FILE))?;
    let blobs = BlobStore::new(dir.join("blobs"));
    let mut done = Restored::default();
    let mut bodies: Vec<(Memory, String)> = Vec::new();
    for m in store_dialogs(&store)?.into_iter().filter(is_stub) {
        done.stubs += 1;
        let Some(record) = dialogs.get(&m.id)? else {
            done.no_store_row.push(m.id);
            continue;
        };
        match sound_body(&blobs, &record) {
            Some(body) => bodies.push((m, body)),
            None => done.blob_unreadable.push(m.id),
        }
    }
    if !apply {
        done.restored = bodies.len() as u64;
        return Ok(done);
    }
    for batch in bodies.chunks(BATCH) {
        done.restored += store.transaction(|page| restore_batch(page, batch))?;
    }
    if done.findings() > 0 {
        return Ok(done);
    }
    // Under the write gate, so no capture can add a stub between this
    // check and the marker going ([`insert_dialog_row`]).
    done.stubs_left = store.transaction(|page| -> Result<u64> {
        let left = store_dialogs(page)?.iter().filter(|m| is_stub(m)).count() as u64;
        if left == 0 {
            remove_marker(&dir)?;
        }
        Ok(left)
    })?;
    done.marker_removed = done.stubs_left == 0;
    Ok(done)
}

/// Restore one batch inside its transaction.
fn restore_batch(page: &Store<'_>, batch: &[(Memory, String)]) -> Result<u64> {
    let memories = Memories::new(page);
    for (m, body) in batch {
        let mut metadata = m.metadata.clone();
        if let Some(map) = metadata.as_object_mut() {
            map.remove(STUB_KEY);
            map.remove(STRIPPED_AT_KEY);
        }
        memories.set_dialog_body(&m.id, body, &metadata)?;
    }
    Ok(batch.len() as u64)
}

#[cfg(test)]
mod tests {
    use crate::db::memories::{Memories, NewMemory};
    use crate::models::DIALOG_CATEGORY;
    use crate::Database;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rrm_marker_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn failing(_: &std::path::Path) -> crate::db::Result<()> {
        Err(crate::db::StoreError::Engine(
            "injected directory sync failure".into(),
        ))
    }

    #[test]
    fn a_marker_whose_directory_sync_fails_is_taken_back() {
        let dir = scratch("undo");

        assert!(super::set_marker(&dir, &failing, &remove).is_err());

        assert!(!dir.join(super::MARKER).exists(), "captures keep full text");
        assert!(!dir.join(format!("{}.partial", super::MARKER)).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_sync_failure_on_rerun_leaves_the_earlier_marker() {
        let dir = scratch("keep");
        super::set_marker(&dir, &|_| Ok(()), &remove).unwrap();

        assert!(super::set_marker(&dir, &failing, &remove).is_err());

        assert!(
            dir.join(super::MARKER).is_file(),
            "an earlier marker stands"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn remove(path: &std::path::Path) -> std::io::Result<()> {
        std::fs::remove_file(path)
    }

    #[test]
    fn when_sync_and_cleanup_both_fail_no_capture_trusts_the_marker() {
        let dir = scratch("double");
        let stuck = |_: &std::path::Path| Err(std::io::Error::other("injected removal failure"));

        assert!(super::set_marker(&dir, &failing, &stuck).is_err());
        assert!(dir.join(super::MARKER).is_file(), "the leftover marker");

        // A capture that would trust it must sync first: a failed sync
        // refuses the capture and writes nothing.
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        let mut row = NewMemory {
            category: DIALOG_CATEGORY.into(),
            metadata: serde_json::json!({"type": "dialog"}),
            ..NewMemory::new("late", "what was said", "2026-12-01T00:00:00Z")
        };
        assert!(super::insert_row(&store, &mut row, "now", Some(&dir), &failing).is_err());
        assert!(Memories::new(&store).get_live("late").unwrap().is_none());

        // A sync that succeeds makes the marker durable: then a stub.
        assert!(super::insert_row(&store, &mut row, "now", Some(&dir), &|_| Ok(())).unwrap());
        let late = Memories::new(&store).get_live("late").unwrap().unwrap();
        assert!(crate::dialog::is_stub(&late) && late.content.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_dialog_body_is_set_on_store_dialogs_only() {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        let memories = Memories::new(&store);
        let now = "2026-12-01T00:00:00Z";
        memories
            .insert(&NewMemory::new("fact", "a fact", now))
            .unwrap();
        memories
            .insert(&NewMemory {
                category: DIALOG_CATEGORY.into(),
                metadata: serde_json::json!({"type": "summary"}),
                ..NewMemory::new("summary", "a summary filed as a dialog", now)
            })
            .unwrap();
        memories
            .insert(&NewMemory {
                category: DIALOG_CATEGORY.into(),
                metadata: serde_json::json!({"type": "dialog"}),
                ..NewMemory::new("dialog", "what was said", now)
            })
            .unwrap();
        let stub = serde_json::json!({"type": "dialog", "dialog_store": true});

        assert!(memories.set_dialog_body("fact", "", &stub).is_err());
        assert!(memories.set_dialog_body("summary", "", &stub).is_err());
        memories.set_dialog_body("dialog", "", &stub).unwrap();

        let row = memories.get_live("dialog").unwrap().unwrap();
        assert_eq!(row.content, "");
        assert!(crate::dialog::is_stub(&row));
        assert_eq!(row.updated_at, now, "not an edit");
        assert_eq!(
            memories.get_live("fact").unwrap().unwrap().content,
            "a fact"
        );
        assert!(
            crate::dialog::refuse_dialog_edit(&row).is_err(),
            "edits stay refused"
        );
    }

    /// `Database::open_engine` is public, so it carries the same D229 fence as
    /// `open`: a stripped store is refused outside primary, and nothing is
    /// created beside it.
    #[cfg(feature = "engine")]
    #[test]
    fn open_engine_refuses_a_stripped_store_outside_primary() {
        if crate::dialog_shadow::mode() == crate::dialog_shadow::Mode::Primary {
            return;
        }
        let dir = scratch("open_engine");
        let path = dir.join("memory.db");
        let dialogs = crate::db::dialogs::dir_beside(&path).unwrap();
        std::fs::create_dir_all(&dialogs).unwrap();
        std::fs::write(dialogs.join(super::MARKER), b"2026-12-01T00:00:00Z").unwrap();
        let err = Database::open_engine(&path).err().unwrap().to_string();
        assert!(err.contains("a dialog strip has run"), "{err}");
        assert!(!crate::db::engine_dir(&path).exists(), "nothing created");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
