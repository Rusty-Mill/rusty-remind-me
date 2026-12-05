//! Rebuild check for the dialog store (#528, D133). Read only.
//!
//! Replays every live `memories` dialog row (the record, D82) from what the
//! store keeps into a scratch dialog store, then compares. Deterministic
//! stages only; model-written extraction comes in a later slice.
//!
//! - redaction: a stored body scrubs to itself;
//! - replay: a row with an archived source span re-renders, through the
//!   capture's own render and scrub, to its stored body, so its scratch row
//!   (live id and capture id kept) has the live canonical hash (D77). A row
//!   with no span is counted, not a finding;
//! - store: a replayed row the dialog store holds has the same hash there;
//!   one it lacks is counted;
//! - skeletons: every node range still addresses the capture's dialog,
//!   rebuilt from the replayed rows when all of them replayed, else the
//!   live rows; the report counts each kind;
//! - links: every derived memory's `capture_id` names a live dialog. A
//!   memory linked only through `source_capture_id` (a fact decomposed from
//!   a capture) is not validated here; the report counts those links.
//!
//! In `primary` (#1655, D227) the store is the source: each live
//! `memories` dialog row whose text the store keeps
//! ([`crate::dialog::is_store_dialog`]) takes its body from the store,
//! checked against its hash, never from `memories`. A row the store lacks
//! (`missing_from_store`) or whose blob fails (`blob_unreadable`) is a
//! finding and is not replayed; a store row with no live `memories` row is
//! counted (`store_only_skipped`, D224), not replayed. `shadow` and `off`
//! read `memories` as before.
//!
//! Replay reads `REMIND_ME_REDACT` and `REMIND_ME_MESSAGE_TOOLS` as they are
//! now; no row records their value at capture (Q36), so the report names
//! both.

use crate::archive::SpanRead;
use crate::blobs::BlobStore;
use crate::db::dialogs::{dir_beside, DialogLog, DialogRecord, DialogStore, NewDialog};
use crate::db::memories::Memories;
use crate::db::sqlite::SqliteDialogs;
use crate::db::{Result, Store, StoreError};
use crate::dialog_reconcile::{as_record, store_file};
use crate::dialog_shadow::Mode;
use crate::models::{Memory, CONTINUATION_TYPE, DIALOG_CATEGORY, SKELETON_CATEGORY, UNCLASSIFIED};
use crate::transcript::{MessageTools, MESSAGE_TOOLS_ENV};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// What [`check`] found. Lists hold memory ids, except `bad_skeleton`
/// (capture ids).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// The scratch directory the rows were rebuilt into.
    pub scratch: PathBuf,
    /// Where dialog bodies were read from.
    #[serde(default)]
    pub source: Source,
    /// Whether `scratch` was left on disk.
    pub kept: bool,
    /// `REMIND_ME_REDACT` is not `0`.
    pub redact: bool,
    /// `REMIND_ME_MESSAGE_TOOLS` as set (`None`: unset, the defaults).
    pub message_tools: Option<String>,
    /// Live `memories` dialog rows.
    pub dialogs: u64,
    pub replayed: u64,
    /// Rows with no archived source span.
    pub not_replayable: u64,
    /// Rows whose archived source holds a redaction and whose replay
    /// differs from the live row. The capture rendered the raw text and then
    /// redacted it, but the archive was redacted first, so a cut (the dialog
    /// cap, a tool preview) or a re-serialised value can land elsewhere.
    /// Listed for a look, not counted as findings or as replayed.
    pub redacted_source_differs: Vec<String>,
    /// Rows whose recorded span is not read (inverted, outside its blob, or
    /// over `archive::MAX_SPAN_BYTES`), each with the reason. Listed for a
    /// look, not counted as findings.
    pub unsupported_span: Vec<String>,
    /// Replayed rows the dialog store does not hold.
    pub not_in_store: u64,
    /// Store rows with no live `memories` dialog row (`primary` only):
    /// counted, not replayed (D224).
    #[serde(default)]
    pub store_only_skipped: u64,
    /// Live dialog rows the store does not hold (`primary` only).
    #[serde(default)]
    pub missing_from_store: Vec<String>,
    /// Store rows whose blob is missing or fails its hash (`primary` only),
    /// each with the reason.
    #[serde(default)]
    pub blob_unreadable: Vec<String>,
    /// Bodies that a scrub would still change.
    pub unstable_redaction: Vec<String>,
    /// Replayed rows whose canonical hash differs from the live row's.
    pub replay_mismatch: Vec<String>,
    /// Replayed rows whose canonical hash differs from the dialog store's.
    pub store_drift: Vec<String>,
    pub bad_skeleton: Vec<String>,
    /// Skeletons checked against the replayed dialog.
    pub skeletons_replayed: u64,
    /// Skeletons checked against the live rows only, because some row of
    /// their capture was not replayed: unverified by replay.
    pub skeletons_live_only: u64,
    /// Derived memories whose `capture_id` names no live dialog.
    pub orphaned: Vec<String>,
    /// Memories that name a capture through `source_capture_id`. Counted,
    /// not validated: this check covers `capture_id` links only.
    pub source_capture_links_unchecked: u64,
    /// Memories by kind (`memory_type`, unset as `unclassified`) on both
    /// sides: every live memory, and the rows the scratch rebuilt. Report
    /// only, never a finding. This slice rebuilds dialog rows only, so every
    /// other kind shows `rebuilt` 0 until the extraction slice (D133).
    pub by_kind: BTreeMap<String, KindCount>,
}

/// Where [`check`] read dialog bodies from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// The `memories` rows (`shadow`, `off`).
    #[default]
    Memories,
    /// The dialog store (`primary`).
    Store,
}

/// One kind's count on each side of the rebuild.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KindCount {
    pub live: u64,
    pub rebuilt: u64,
}

/// The kind a memory is counted under in [`Report::by_kind`].
fn kind_of(m: &Memory) -> &str {
    m.memory_type.as_deref().unwrap_or(UNCLASSIFIED)
}

impl Report {
    /// Problems found; the counts are not.
    pub fn findings(&self) -> usize {
        self.unstable_redaction.len()
            + self.replay_mismatch.len()
            + self.store_drift.len()
            + self.bad_skeleton.len()
            + self.orphaned.len()
            + self.missing_from_store.len()
            + self.blob_unreadable.len()
    }
}

/// A fresh `rebuild-check-<time>` directory beside `store`'s database;
/// `None` for an in-memory database.
pub fn default_scratch(store: &Store<'_>) -> Option<PathBuf> {
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%S%.3fZ");
    Some(
        store
            .path()?
            .parent()?
            .join(format!("rebuild-check-{stamp}")),
    )
}

/// Run the check with `scratch`, or [`default_scratch`]. The scratch is
/// removed afterwards unless `keep` is set or something was found; an
/// error leaves it for inspection.
///
/// # Errors
///
/// [`StoreError`] if `scratch` exists or cannot be made owner-only (on a
/// platform other than Unix it is refused: see [`private_dir`]), or a store
/// cannot be read.
pub fn check(store: &Store<'_>, scratch: Option<&Path>, keep: bool) -> Result<Report> {
    let scratch = match scratch {
        Some(dir) => dir.to_path_buf(),
        None => default_scratch(store).ok_or_else(|| {
            StoreError::Engine("an in-memory database needs an explicit scratch".into())
        })?,
    };
    private_dir(&scratch)
        .map_err(|e| StoreError::Engine(format!("scratch {}: {e}", scratch.display())))?;
    let mut report = rebuild(store, &scratch)?;
    report.kept = keep || report.findings() > 0;
    if !report.kept {
        if let Err(e) = std::fs::remove_dir_all(&scratch) {
            eprintln!(
                "rusty-remind-me: scratch {} not removed: {e}",
                scratch.display()
            );
            report.kept = true;
        }
    }
    Ok(report)
}

/// Make `dir`, which must not exist (its rows would mix with the replay),
/// readable by this user only. It holds replayed conversation bodies and
/// can be kept, so it is created 0700 on Unix, never readable by others even
/// briefly, and checked after. Everything inside is reached through it.
/// Elsewhere it is refused (fail closed): setting and checking a Windows ACL
/// is not implemented.
fn private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new().mode(0o700).create(dir)?;
        let mode = std::fs::metadata(dir)?.permissions().mode() & 0o777;
        if mode != 0o700 {
            return Err(std::io::Error::other(format!(
                "created with mode {mode:o}, not 700"
            )));
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Err(std::io::Error::other(
            "an owner-only scratch is supported on Unix only; nothing was created",
        ))
    }
}

fn rebuild(store: &Store<'_>, scratch: &Path) -> Result<Report> {
    let message_tools = std::env::var(MESSAGE_TOOLS_ENV).ok();
    let mut report = Report {
        scratch: scratch.to_path_buf(),
        redact: crate::redact::enabled_by_env(),
        message_tools,
        ..Report::default()
    };
    let (mut dialogs, derived): (Vec<Memory>, Vec<Memory>) = Memories::new(store)
        .all_live()?
        .into_iter()
        .partition(|m| m.category == DIALOG_CATEGORY);
    for m in dialogs.iter().chain(&derived) {
        report
            .by_kind
            .entry(kind_of(m).to_string())
            .or_default()
            .live += 1;
    }
    report.dialogs = dialogs.len() as u64;
    let mut unread = Unread::default();
    if crate::dialog_shadow::mode() == Mode::Primary && store.path().is_some() {
        report.source = Source::Store;
        unread = read_store_bodies(store, &mut dialogs, &mut report)?;
    }
    let mut log = DialogLog::new(
        SqliteDialogs::open(scratch)?,
        BlobStore::new(scratch.join("blobs")),
    );
    let tools = MessageTools::from_env();
    // Replayed bodies are kept only for captures with a skeleton, to check
    // its ranges against them.
    // A capture with a row the store could not give is already a finding;
    // its skeleton cannot be read in primary, so it is not checked.
    let mut sketched = skeleton_captures(&derived);
    sketched.retain(|c| !unread.captures.contains(c));
    let mut kept: HashMap<String, String> = HashMap::new();
    for m in &dialogs {
        if !redaction_stable(&m.content) {
            report.unstable_redaction.push(m.id.clone());
        }
        match replay(store, m, &tools)? {
            Replay::Body(body) => {
                report.replayed += 1;
                log.record(&replayed_row(m, &body))?;
                if m.capture_id
                    .as_deref()
                    .is_some_and(|c| sketched.contains(c))
                {
                    kept.insert(m.id.clone(), body);
                }
            }
            Replay::NoSource => report.not_replayable += 1,
            Replay::RedactedSourceDiffers => report.redacted_source_differs.push(m.id.clone()),
            Replay::Unsupported(why) => report.unsupported_span.push(format!("{}: {why}", m.id)),
        }
    }
    compare(&mut report, log.store(), &dialogs, &stored_hashes(store)?)?;
    check_skeletons(&mut report, store, &sketched, &kept)?;
    report.orphaned = orphans(&dialogs, &unread.stored, &derived);
    report.source_capture_links_unchecked = derived
        .iter()
        .filter(|m| m.source_capture_id.is_some())
        .count() as u64;
    Ok(report)
}

/// Capture ids of the rows [`read_store_bodies`] dropped.
#[derive(Default)]
struct Unread {
    /// Every dropped row's.
    captures: BTreeSet<String>,
    /// Rows the store holds but whose blob failed: still dialogs a derived
    /// memory may name, so not orphans as well.
    stored: BTreeSet<String>,
}

/// Put the dialog store's body into each row of `dialogs` whose text the
/// store keeps, and drop the rows it cannot give a body for, listing them.
/// Store rows with no live dialog row are counted.
///
/// # Errors
///
/// [`StoreError::Invalid`] when the store does not exist; the store's error
/// when it cannot be read.
fn read_store_bodies(
    store: &Store<'_>,
    dialogs: &mut Vec<Memory>,
    report: &mut Report,
) -> Result<Unread> {
    let (Some(file), Some(dir)) = (store_file(store), store.path().and_then(dir_beside)) else {
        return Err(StoreError::Invalid(
            "the rebuild check reads dialogs from the dialog store in primary mode, and it does not exist".into(),
        ));
    };
    let log = DialogLog::new(
        SqliteDialogs::open_read_only(&file)?,
        BlobStore::new(dir.join("blobs")),
    );
    let mut rows: HashMap<String, DialogRecord> = HashMap::new();
    log.store().scan(&mut |r| {
        rows.insert(r.id.clone(), r);
        Ok(())
    })?;
    let live: HashSet<&str> = dialogs.iter().map(|m| m.id.as_str()).collect();
    report.store_only_skipped = rows.keys().filter(|id| !live.contains(id.as_str())).count() as u64;
    let mut kept = Vec::with_capacity(dialogs.len());
    let mut unread = Unread::default();
    for mut m in std::mem::take(dialogs) {
        if !crate::dialog::is_store_dialog(&m) {
            kept.push(m);
            continue;
        }
        let Some(record) = rows.get(&m.id) else {
            report.missing_from_store.push(m.id.clone());
            unread.captures.extend(m.capture_id);
            continue;
        };
        match log.body(record) {
            Ok(body) => {
                m.content = body;
                kept.push(m);
            }
            Err(e) => {
                report.blob_unreadable.push(format!("{}: {e}", m.id));
                unread.captures.extend(m.capture_id.clone());
                unread.stored.extend(m.capture_id);
            }
        }
    }
    *dialogs = kept;
    Ok(unread)
}

/// Whether scrubbing `body` again leaves it as it is.
fn redaction_stable(body: &str) -> bool {
    let (mut tags, mut metadata) = (Vec::new(), serde_json::json!({}));
    crate::boundary::scrub(body, &mut tags, &mut metadata) == body
}

/// What replaying one row gave.
enum Replay {
    Body(String),
    /// No archived span, or no capture id.
    NoSource,
    /// See [`Report::redacted_source_differs`].
    RedactedSourceDiffers,
    /// See [`Report::unsupported_span`].
    Unsupported(String),
}

/// `m`'s body rebuilt from its archived span.
fn replay(store: &Store<'_>, m: &Memory, tools: &MessageTools) -> Result<Replay> {
    if m.capture_id.is_none() {
        return Ok(Replay::NoSource);
    }
    let bytes = match crate::archive::span_bytes(store, &m.id)
        .map_err(|e| StoreError::Engine(format!("source of {}: {e}", m.id)))?
    {
        SpanRead::Bytes(bytes) => bytes,
        SpanRead::Missing => return Ok(Replay::NoSource),
        SpanRead::Unsupported(why) => return Ok(Replay::Unsupported(why)),
    };
    let continuation =
        m.metadata.get("type").and_then(serde_json::Value::as_str) == Some(CONTINUATION_TYPE);
    let span = String::from_utf8_lossy(&bytes);
    let body = crate::transcript::replay_row(&span, continuation, tools);
    if span.contains(crate::redact::REDACTED_PREFIX) && !same_row(m, &body) {
        return Ok(Replay::RedactedSourceDiffers);
    }
    Ok(Replay::Body(body))
}

/// Whether `m` with `body` in place of its own hashes as `m` does.
fn same_row(m: &Memory, body: &str) -> bool {
    let replayed = Memory {
        content: body.to_string(),
        ..m.clone()
    };
    as_record(&replayed).canonical_hash() == as_record(m).canonical_hash()
}

/// The scratch row for `m`: its own fields, the replayed body.
fn replayed_row<'a>(m: &'a Memory, body: &'a str) -> NewDialog<'a> {
    NewDialog {
        id: &m.id,
        capture_id: m.capture_id.as_deref().unwrap_or_default(),
        session_id: m.session_id.as_deref(),
        project: m.project.as_deref(),
        created_at: &m.created_at,
        body,
    }
}

/// Canonical hash of each row in the dialog store beside `store`, if any.
fn stored_hashes(store: &Store<'_>) -> Result<HashMap<String, String>> {
    let mut hashes = HashMap::new();
    let Some(file) = store_file(store) else {
        return Ok(hashes);
    };
    SqliteDialogs::open_read_only(&file)?.scan(&mut |r| {
        hashes.insert(r.id.clone(), r.canonical_hash());
        Ok(())
    })?;
    Ok(hashes)
}

/// Compare each scratch row with its live row and its stored row.
fn compare(
    report: &mut Report,
    scratch: &SqliteDialogs,
    dialogs: &[Memory],
    stored: &HashMap<String, String>,
) -> Result<()> {
    let live: HashMap<&str, (String, &str)> = dialogs
        .iter()
        .map(|m| (m.id.as_str(), (as_record(m).canonical_hash(), kind_of(m))))
        .collect();
    scratch.scan(&mut |r| {
        let hash = r.canonical_hash();
        let row = live.get(r.id.as_str());
        if let Some((_, kind)) = row {
            report
                .by_kind
                .entry((*kind).to_string())
                .or_default()
                .rebuilt += 1;
        }
        if row.map(|(h, _)| h) != Some(&hash) {
            report.replay_mismatch.push(r.id.clone());
        }
        match stored.get(&r.id) {
            None => report.not_in_store += 1,
            Some(h) if *h != hash => report.store_drift.push(r.id.clone()),
            Some(_) => {}
        }
        Ok(())
    })
}

/// Captures that have a skeleton.
fn skeleton_captures(derived: &[Memory]) -> BTreeSet<String> {
    derived
        .iter()
        .filter(|m| m.category == SKELETON_CATEGORY)
        .filter_map(|m| m.capture_id.clone())
        .collect()
}

/// Check each skeleton's ranges, against the replayed dialog where `kept`
/// holds every row of it.
fn check_skeletons(
    report: &mut Report,
    store: &Store<'_>,
    captures: &BTreeSet<String>,
    kept: &HashMap<String, String>,
) -> Result<()> {
    for capture in captures {
        let checked =
            crate::skeleton::check_rebuilt(store, capture, kept).map_err(|e| match e {
                crate::skeleton::SkeletonError::Db(e) => e,
                other => StoreError::Engine(format!("skeleton of {capture}: {other}")),
            })?;
        let Some(checked) = checked else {
            continue;
        };
        match checked.replayed {
            true => report.skeletons_replayed += 1,
            false => report.skeletons_live_only += 1,
        }
        if !checked.holds {
            report.bad_skeleton.push(capture.clone());
        }
    }
    Ok(())
}

/// Derived memories whose `capture_id` names no live dialog in `dialogs`
/// or `also`.
fn orphans(dialogs: &[Memory], also: &BTreeSet<String>, derived: &[Memory]) -> Vec<String> {
    let captures: HashSet<&str> = dialogs
        .iter()
        .filter_map(|m| m.capture_id.as_deref())
        .chain(also.iter().map(String::as_str))
        .collect();
    derived
        .iter()
        .filter(|m| {
            m.capture_id
                .as_deref()
                .is_some_and(|c| !captures.contains(c))
        })
        .map(|m| m.id.clone())
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    #[cfg(not(unix))]
    fn a_scratch_is_refused_where_it_cannot_be_owner_only() {
        let dir = std::env::temp_dir().join(format!("rebuild_{}", uuid::Uuid::new_v4().simple()));
        assert!(super::private_dir(&dir).is_err());
        assert!(!dir.exists(), "nothing is created");
    }

    #[test]
    #[cfg(unix)]
    fn a_scratch_is_created_owner_only_and_never_reused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("rebuild_{}", uuid::Uuid::new_v4().simple()));
        super::private_dir(&dir).unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        assert!(
            super::private_dir(&dir).is_err(),
            "an existing directory is refused"
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}
