//! Offline revision inventory (#1909). Internal until the CLI and history
//! port changes have their separate approval. No back door around the port.
//! Use only with a quiescent offline copy. The caller supplies the open
//! memory store and must exclude writers to both stores throughout.

use super::RevisionText as Total;
use super::{checked_blob, CheckedBlob, Mode};
use super::{
    content_key, store_dialogs, store_dir, BlobStore, DialogStore, Result, Revisions,
    SqliteDialogs, Store, StoreError, DIALOGS_FILE,
};
use crate::db::history::Tracked;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Reason {
    InvalidMetadata,
    StampCollision,
    NoStoreRow,
    BlobMissing,
    BlobMismatch,
    Other,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Report {
    equal: Total,
    prefix: Total,
    other: Total,
    refusals: BTreeMap<i64, Reason>,
    would_free_bytes: u64,
    inventory: String,
    inventory_digest: String,
}

// Also protect the two S2 keys so restoring never has to guess what
// was there before. A null value is still a collision.
fn metadata_refusal(raw: &str) -> Option<Reason> {
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str(raw) else {
        return Some(Reason::InvalidMetadata);
    };
    [
        "revstrip_op",
        "text_hash",
        "text_bytes",
        super::STUB_KEY,
        super::STRIPPED_AT_KEY,
    ]
    .iter()
    .any(|key| map.contains_key(*key))
    .then_some(Reason::StampCollision)
}

/// Compact JSON arrays, one LF-terminated record per numeric revision id.
/// JSON escaping makes even a tab or newline in a memory id unambiguous.
pub(crate) fn plan(store: &Store<'_>) -> Result<Report> {
    let dir = store_dir(store)?;
    let dialogs = SqliteDialogs::open_closed_copy(&dir.join(DIALOGS_FILE))?;
    let blobs = BlobStore::new(dir.join("blobs"));
    let history = Revisions::new(store);
    let mut report = Report::default();
    let mut rows = Vec::new();
    for m in store_dialogs(store)? {
        let mut revisions = history.list(&m.id, usize::MAX)?;
        revisions.retain(|r| !r.content.is_empty());
        if revisions.is_empty() {
            continue;
        }
        let coverage = match dialogs.get(&m.id)? {
            None => Err(Reason::NoStoreRow),
            Some(record) => match checked_blob(&blobs, &record)? {
                CheckedBlob::Missing => Err(Reason::BlobMissing),
                CheckedBlob::Mismatch => Err(Reason::BlobMismatch),
                CheckedBlob::Verified(body) if std::str::from_utf8(&body).is_ok() => {
                    Ok((record.body_hash, body))
                }
                CheckedBlob::Verified(_) => Err(Reason::BlobMismatch),
            },
        };
        for rev in revisions {
            let (hash, body) = match &coverage {
                Ok(verified) => verified,
                Err(reason) => {
                    report.refusals.insert(rev.id, *reason);
                    continue;
                }
            };
            let text = rev.content.as_bytes();
            let len = text.len() as u64;
            let (total, coverage) = if text == body {
                (&mut report.equal, Some(Coverage::Equal))
            } else if body.starts_with(text) {
                // Earlier recaptures can be shorter than the final dialog (D1281).
                (&mut report.prefix, Some(Coverage::Prefix))
            } else {
                (&mut report.other, None)
            };
            total.revisions += 1;
            total.bytes += len;
            let Some(coverage) = coverage else {
                report.refusals.insert(rev.id, Reason::Other);
                continue;
            };
            if let Some(reason) = metadata_refusal(&rev.metadata) {
                report.refusals.insert(rev.id, reason);
                continue;
            }
            rows.push(Entry(
                rev.id,
                rev.memory_id,
                content_key(text),
                len,
                hash.clone(),
                coverage,
                content_key(rev.metadata.as_bytes()),
            ));
        }
    }
    // Never issue a digest for just the passing subset.
    if !report.refusals.is_empty() {
        return Ok(report);
    }
    report.would_free_bytes = report.equal.bytes + report.prefix.bytes;
    rows.sort_unstable_by_key(|row| row.0);
    for row in rows {
        let line = serde_json::to_string(&row).map_err(|e| StoreError::Engine(e.to_string()))?;
        report.inventory.push_str(&line);
        report.inventory.push('\n');
    }
    report.inventory_digest = content_key(report.inventory.as_bytes());
    Ok(report)
}

/// Measurements supplied by the eventual volume probe, in bytes. Missing
/// measurements are not equivalent to an empty store or a zero-cost backup.
#[derive(Clone, Copy)]
pub(crate) struct Space {
    pub database: u64,
    pub backup: u64,
    pub available: u64,
}

/// Rebuild only for a *new* operation, never to resume one. Passing this
/// gate permits backup preflight, not a mutation.
#[allow(dead_code)] // Recovery publication is Linux-only.
pub(crate) fn before_backup(
    store: &Store<'_>,
    mode: Mode,
    approved: &str,
    space: Option<Space>,
) -> Result<Report> {
    if mode != Mode::Primary {
        return Err(StoreError::Invalid(
            "revision strip requires primary".into(),
        ));
    }
    let report = approved_plan(store, approved)?;
    check_space(space)?;
    Ok(report)
}

fn approved_plan(store: &Store<'_>, approved: &str) -> Result<Report> {
    let report = plan(store)?;
    if !report.refusals.is_empty()
        || report.inventory.is_empty()
        || report.inventory_digest != approved
    {
        return Err(StoreError::Invalid(
            "no clean, nonempty revision inventory matching approval".into(),
        ));
    }
    Ok(report)
}

fn check_space(space: Option<Space>) -> Result<()> {
    if !space.is_some_and(|s| {
        s.database > 0
            && s.backup > 0
            && s.database
                .checked_add(s.backup)
                .is_some_and(|needed| needed <= s.available)
    }) {
        return Err(StoreError::Invalid(
            "unknown or insufficient revision backup space".into(),
        ));
    }
    Ok(())
}

/// Revision-specific part of backup verification. Compare *all* history
/// for each live store dialog, including blank revisions and raw metadata,
/// not just counts. This does not attest to the rest of the database or
/// replace independent backup publication and durability checks.
#[allow(dead_code)] // Recovery publication is Linux-only.
#[cfg(unix)]
pub(crate) fn check_backup_revisions(
    source: &Store<'_>,
    backup: &std::path::Path,
    approved: &str,
) -> Result<()> {
    use crate::db::{
        sqlite::{SqliteTables, FILE},
        store_kind::sqlite_dir,
    };
    use std::os::unix::fs::MetadataExt;
    let identity = |dir: &std::path::Path| {
        dir.join(FILE)
            .metadata()
            .map(|m| (m.dev(), m.ino()))
            .map_err(|e| StoreError::Engine(format!("revision backup identity: {e}")))
    };
    let path = source
        .path()
        .ok_or_else(|| StoreError::Invalid("missing revision source path".into()))?;
    if identity(&sqlite_dir(path))? == identity(backup)? {
        return Err(StoreError::Invalid("the source is not a backup".into()));
    }
    let copy = crate::Database::open_backend(
        Box::new(SqliteTables::open_existing_read_only(backup)?),
        None,
    )?;
    let copy = copy.store();
    let report = approved_plan(source, approved)?;
    // A second source read could agree with a changed backup but no longer
    // with the approved rows. Independently bind the copy to the inventory.
    let copies = verify_inventory_rows(&copy, &report.inventory)?;
    let originals = store_dialogs(source)?;
    if originals.len() != copies.len() {
        return Err(StoreError::Invalid("backup dialog count differs".into()));
    }
    let history = Revisions::new(source);
    let saved = Revisions::new(&copy);
    for m in originals {
        if !copies.contains(&m.id)
            || history.list(&m.id, usize::MAX)? != saved.list(&m.id, usize::MAX)?
        {
            return Err(StoreError::Invalid(format!(
                "backup revision mismatch for {}",
                m.id
            )));
        }
    }
    Ok(())
}

/// No source handle here: every approved pair must exist in the copy under
/// a live store dialog with the original byte length, text and metadata hashes.
#[cfg(unix)]
fn verify_inventory_rows(
    copy: &Store<'_>,
    inventory: &str,
) -> Result<std::collections::HashSet<String>> {
    let dialogs: std::collections::HashSet<_> =
        store_dialogs(copy)?.into_iter().map(|m| m.id).collect();
    let saved = Revisions::new(copy);
    for line in inventory.lines() {
        let entry: Entry = serde_json::from_str(line)
            .map_err(|_| StoreError::Invalid("invalid revision inventory line".into()))?;
        let Entry(id, ref memory, ..) = entry;
        if !dialogs.contains(memory)
            || !saved
                .revision(memory, id)?
                .is_some_and(|row| entry.matches_original(&row))
        {
            return Err(entry.mismatch());
        }
    }
    Ok(dialogs)
}

/// The only two reversible classes. `other` is never an inventory entry.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Coverage {
    Equal,
    Prefix,
}

/// Wire order: revision id, memory id, text hash, byte length, blob hash,
/// class, raw original metadata hash. Even whitespace must round-trip.
#[derive(Serialize, Deserialize)]
struct Entry(i64, String, String, u64, String, Coverage, String);

#[derive(Serialize, Deserialize)]
struct Stamp {
    revstrip_op: String,
    text_hash: String,
    text_bytes: u64,
    dialog_store: bool,
    stripped_at: String,
}

impl Entry {
    fn mismatch(&self) -> StoreError {
        StoreError::Invalid(format!(
            "revision {} differs from the approved inventory or stamp",
            self.0
        ))
    }

    fn matches_text(&self, text: &str) -> bool {
        let Self(_, _, hash, bytes, ..) = self;
        !text.is_empty() && text.len() as u64 == *bytes && content_key(text.as_bytes()) == *hash
    }

    fn covered_text<'a>(&self, body: &'a str) -> Option<&'a str> {
        let Self(_, _, _, bytes, blob, class, _) = self;
        if content_key(body.as_bytes()) != *blob {
            return None;
        }
        let len = usize::try_from(*bytes).ok()?;
        let text = match class {
            Coverage::Equal if len == body.len() => body,
            Coverage::Prefix if len < body.len() => body.get(..len)?,
            _ => return None,
        };
        self.matches_text(text).then_some(text)
    }

    // Prefix exactly these fields inside the original object. Re-serializing
    // the old values would lose whitespace, key order and numeric precision.
    fn fields(&self, op: &str, at: &str) -> Result<String> {
        if op.trim().is_empty() || at.trim().is_empty() {
            return Err(self.mismatch());
        }
        let stamp = Stamp {
            revstrip_op: op.to_owned(),
            text_hash: self.2.clone(),
            text_bytes: self.3,
            dialog_store: true,
            stripped_at: at.to_owned(),
        };
        let json = serde_json::to_string(&stamp).map_err(|e| StoreError::Engine(e.to_string()))?;
        Ok(json[1..json.len() - 1].to_owned())
    }

    fn matches_original(&self, row: &Tracked) -> bool {
        self.matches_text(&row.content)
            && content_key(row.metadata.as_bytes()) == self.6
            && metadata_refusal(&row.metadata).is_none()
    }

    fn stamped_metadata(&self, row: &Tracked, op: &str, at: &str) -> Result<String> {
        if !self.matches_original(row) {
            return Err(self.mismatch());
        }
        let (start, rest) = row
            .metadata
            .split_once('{')
            .ok_or_else(|| self.mismatch())?;
        let comma = if rest.trim_start().starts_with('}') {
            ""
        } else {
            ","
        };
        Ok(format!("{start}{{{}{comma}{rest}", self.fields(op, at)?))
    }

    fn restored(&self, row: &Tracked, op: &str, body: &str) -> Result<Tracked> {
        if !row.content.is_empty() {
            return Err(self.mismatch());
        }
        let text = self.covered_text(body).ok_or_else(|| self.mismatch())?;
        let stamp: Stamp = serde_json::from_str(&row.metadata).map_err(|_| self.mismatch())?;
        let (start, rest) = row
            .metadata
            .split_once('{')
            .ok_or_else(|| self.mismatch())?;
        let rest = rest
            .strip_prefix(&self.fields(op, &stamp.stripped_at)?)
            .ok_or_else(|| self.mismatch())?;
        let rest = rest.strip_prefix(',').unwrap_or(rest);
        let mut original = row.clone();
        original.metadata = format!("{start}{{{rest}");
        original.content = text.to_owned();
        if self.stamped_metadata(&original, op, &stamp.stripped_at)? != row.metadata {
            return Err(self.mismatch());
        }
        Ok(original)
    }
}

#[derive(Default, Serialize)]
pub(crate) struct Progress {
    original: Vec<i64>,
    blanked: Vec<i64>,
    conflicts: Vec<i64>,
}

/// Read-only restart check. Both approval and op must come from the original
/// operation, not from a new scan. Any conflict invalidates the whole batch.
#[allow(dead_code)] // Pending durable operation state and the gated writer.
pub(crate) fn reconcile(
    store: &Store<'_>,
    inventory: &str,
    approved: &str,
    op: &str,
) -> Result<Progress> {
    if inventory.is_empty()
        || !inventory.ends_with('\n')
        || content_key(inventory.as_bytes()) != approved
        || op.trim().is_empty()
    {
        return Err(StoreError::Invalid(
            "missing or changed revision inventory or operation".into(),
        ));
    }
    let dir = store_dir(store)?;
    let dialogs = SqliteDialogs::open_closed_copy(&dir.join(DIALOGS_FILE))?;
    let blobs = BlobStore::new(dir.join("blobs"));
    let history = Revisions::new(store);
    let live: std::collections::HashSet<_> =
        store_dialogs(store)?.into_iter().map(|m| m.id).collect();
    let mut status = Progress::default();
    let mut previous = None;
    for line in inventory.lines() {
        let entry: Entry = serde_json::from_str(line)
            .map_err(|_| StoreError::Invalid("invalid revision inventory line".into()))?;
        let Entry(id, ref memory, _, _, ref hash, ..) = entry;
        if previous.is_some_and(|last| last >= id) {
            return Err(entry.mismatch());
        }
        previous = Some(id);
        let Some(record) = dialogs
            .get(memory)?
            .filter(|r| live.contains(memory) && r.body_hash == *hash)
        else {
            status.conflicts.push(id);
            continue;
        };
        let CheckedBlob::Verified(bytes) = checked_blob(&blobs, &record)? else {
            status.conflicts.push(id);
            continue;
        };
        let body = std::str::from_utf8(&bytes).map_err(|_| entry.mismatch())?;
        match history.revision(memory, id)? {
            Some(row)
                if entry.covered_text(body) == Some(row.content.as_str())
                    && entry.matches_original(&row) =>
            {
                status.original.push(id)
            }
            Some(row) if entry.restored(&row, op, body).is_ok() => status.blanked.push(id),
            _ => status.conflicts.push(id),
        }
    }
    if !status.conflicts.is_empty() {
        status.original.clear();
        status.blanked.clear();
    }
    Ok(status)
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub(crate) mod recovery;

#[cfg(test)]
mod tests;
