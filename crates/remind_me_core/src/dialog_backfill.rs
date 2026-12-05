//! Dry run of the dialog backfill (#528, D144, D145). Read only.
//!
//! Plans the copy of every live `memories` dialog row into the dialog store
//! and reports what it would do, writing nothing: no store, file, blob or
//! row is created. The apply waits for Nano's go on these counts (D3).
//!
//! A row with no `capture_id` moves under a generated one, one per
//! conversation (D147, D148, D150); rows from an imported chat export are
//! split by the conversation that holds them (D151, D152, `dialog_split`).
//! The report counts them by grouping key. A
//! store row whose id has a different canonical hash
//! (D77) is drift: the apply would refuse it. The two digests let the
//! later apply prove it reached exactly the store Nano approved.

use crate::blobs::{content_key, BlobStore};
use crate::db::dialogs::DialogRecord;
use crate::db::dialogs::DialogStore;
use crate::db::memories::Memories;
use crate::db::sqlite::SqliteDialogs;
use crate::db::{Result, Store};
use crate::dialog_exports::{ExportDirCount, Exports};
use crate::dialog_reconcile::{
    as_record, blob_state, matches_stored, mint_group, minted_capture_id, store_file, Blob, Depth,
};
use crate::dialog_split::{
    sources, split, split_archived, FallbackCount, Residual, Sources, SplitCount, Splits,
};
use crate::models::{Memory, DIALOG_CATEGORY};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// What a backfill would do. Lists hold dialog ids.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Report {
    /// Live `memories` dialog rows.
    pub live: u64,
    /// Of `live`, how many are marked sensitive.
    pub sensitive: u64,
    /// Rows the apply would append, and their body bytes.
    pub would_append: u64,
    pub would_append_bytes: u64,
    /// Rows the store already holds with the same canonical hash.
    pub already_present: u64,
    /// Rows the store holds under the same id with a different hash.
    pub drift: Vec<String>,
    /// Rows with no `capture_id`, which move under a generated one (D147),
    /// and how many distinct generated ids they make.
    pub minted_rows: u64,
    pub minted_capture_ids: u64,
    /// The same, by grouping key (`session`, `conversation`, `doc`,
    /// `import`, `row`): `row` counts rows that fell back to an id of their
    /// own (D148), `conversation` rows split out of a chat export (D152).
    pub minted_by_key: BTreeMap<String, MintCount>,
    /// Imported files split by conversation (D152).
    pub conversation_split: SplitCount,
    /// Imported files that kept one id, by reason (`no_archive`,
    /// `not_a_conversation_list`, `parse_mismatch`).
    pub conversation_fallback: BTreeMap<String, FallbackCount>,
    /// Rows of split files that kept the file's id.
    pub residual_rows: Residual,
    /// The supplied export folder's scan, when `--export-dir` was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub export_dir: Option<ExportDirCount>,
    /// Store rows whose blob is missing or the wrong size.
    pub blob_missing: Vec<String>,
    pub blob_mismatch: Vec<String>,
    /// Stubs (D219) the dialog store does not hold: their text is nowhere,
    /// and they are never appended. A finding.
    #[serde(default)]
    pub stub_missing: Vec<String>,
    /// Store rows with no live `memories` dialog row.
    pub no_memory: Vec<String>,
    /// Rows in the store now.
    pub store_rows: u64,
    /// sha256 over the sorted canonical hashes of the store now.
    pub store_digest: String,
    /// Rows, and the same digest, the store would hold after the apply.
    pub target_rows: u64,
    pub target_digest: String,
    /// sha256 over the sorted canonical hashes of the rows the apply would
    /// append, with their resolved capture ids: what `--apply` must be
    /// given (D168). Captures that land meanwhile do not move it.
    #[serde(default)]
    pub append_digest: String,
}

/// Generated capture ids under one grouping key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MintCount {
    /// Distinct generated ids.
    pub groups: u64,
    pub rows: u64,
}

impl Report {
    /// Problems that would stop the apply; rows to append and rows with a
    /// generated capture id are not.
    pub fn findings(&self) -> usize {
        self.drift.len()
            + self.blob_missing.len()
            + self.blob_mismatch.len()
            + self.no_memory.len()
            + self.stub_missing.len()
    }
}

/// Plan the backfill of `store`'s dialog rows, writing nothing. With no
/// export folder, each imported file's archive is read, split and dropped
/// before the next, under the caller's one store, so no budget applies
/// (D165); [`Snapshot`] is the export-folder mode.
///
/// # Errors
///
/// [`crate::db::StoreError`] if either store or an archive cannot be read.
pub fn plan(store: &Store<'_>) -> Result<Report> {
    planned(store).map(|p| p.report)
}

/// [`plan`], keeping the rows the apply would append.
///
/// # Errors
///
/// As [`plan`].
pub fn planned(store: &Store<'_>) -> Result<Planned> {
    let rows = Memories::new(store).exportable(false, Some(DIALOG_CATEGORY), &[])?;
    let splits = split_archived(store, &rows)?;
    report(store, rows, None, &splits)
}

/// A plan: its report and the rows it would append, in id order. Only
/// this crate builds or changes one, so the rows an apply writes are the
/// rows planned (D168).
#[derive(Clone, Debug)]
pub struct Planned {
    pub(crate) report: Report,
    pub(crate) appends: Vec<Append>,
}

impl Planned {
    /// The dry-run report.
    pub fn report(&self) -> &Report {
        &self.report
    }

    /// The rows the apply would append, in id order.
    pub fn appends(&self) -> &[Append] {
        &self.appends
    }

    /// The report, dropping the rows.
    pub fn into_report(self) -> Report {
        self.report
    }
}

/// One row the apply would append: the live `memories` row and the store
/// record it becomes, with its resolved capture id.
#[derive(Clone, Debug)]
pub struct Append {
    pub row: Memory,
    pub record: DialogRecord,
}

/// Why a dry run gave no report: its inputs changed between the snapshot
/// and the report (D163). Nothing was planned; run it again.
pub const STALE: &str =
    "dialogs backfill: the dialog rows or their sources changed during the dry run; retry";

/// What [`Snapshot::finish`] found.
#[derive(Clone, Debug)]
pub enum Finished {
    /// The inputs were unchanged: the plan.
    Planned(Box<Planned>),
    /// The inputs changed after [`Snapshot::take`]: no report; retry.
    Stale,
}

/// What the dry run reads from the store before it splits: the live dialog
/// rows and the bytes their imported files split by. Lets a caller holding
/// the database lock take it, release the lock for [`Snapshot::split`],
/// and take it again for [`Snapshot::finish`].
#[derive(Clone, Debug)]
pub struct Snapshot {
    rows: Vec<Memory>,
    sources: Sources,
    export_dir: ExportDirCount,
    /// [`revision`] at the time of the take.
    revision: String,
}

impl Snapshot {
    /// Read the live dialog rows and their files' bytes: archives first,
    /// then the original exports in `exports` (D154), within one archive
    /// budget (D164).
    ///
    /// # Errors
    ///
    /// [`crate::db::StoreError`] if the store or an archive cannot be read.
    pub fn take(store: &Store<'_>, mut exports: Exports) -> Result<Self> {
        let rows = Memories::new(store).exportable(false, Some(DIALOG_CATEGORY), &[])?;
        let export_dir = exports.count.clone();
        let sources = sources(store, &rows, &mut exports)?;
        let revision = revision(store, &rows, &sources)?;
        Ok(Self {
            rows,
            sources,
            export_dir,
            revision,
        })
    }

    /// Split the imported files by conversation. Takes no store, so the
    /// parsing and matching run without the database lock.
    pub fn split(&self) -> Splits {
        split(&self.rows, &self.sources)
    }

    /// Compare against the dialog store and count, with the `splits` from
    /// [`Snapshot::split`]. First reads the dialog rows and their sources
    /// again: if any was added, edited or removed since [`Snapshot::take`],
    /// the snapshot is stale and no report is built (D163). A capture
    /// committed in between is looked up again, as before.
    ///
    /// # Errors
    ///
    /// [`crate::db::StoreError`] if either store cannot be read.
    pub fn finish(self, store: &Store<'_>, splits: &Splits) -> Result<Finished> {
        let memories = Memories::new(store);
        let now = memories.exportable(false, Some(DIALOG_CATEGORY), &[])?;
        if revision(store, &now, &self.sources)? != self.revision {
            return Ok(Finished::Stale);
        }
        report(store, self.rows, Some(self.export_dir), splits)
            .map(|p| Finished::Planned(Box::new(p)))
    }
}

/// Build the report for `rows` and their `splits`: count, compare against
/// the dialog store and digest. Shared by [`plan`] and [`Snapshot::finish`].
fn report(
    store: &Store<'_>,
    rows: Vec<Memory>,
    export_dir: Option<ExportDirCount>,
    splits: &Splits,
) -> Result<Planned> {
    let memories = Memories::new(store);
    let mut report = Report {
        live: rows.len() as u64,
        sensitive: rows.iter().filter(|m| m.sensitive).count() as u64,
        export_dir,
        ..Report::default()
    };
    count_minted(&rows, splits, &mut report);
    report.conversation_split = splits.split.clone();
    report.conversation_fallback = splits.fallback.clone();
    report.residual_rows = splits.residual.clone();
    let mut movable: HashMap<String, Memory> =
        rows.into_iter().map(|m| (m.id.clone(), m)).collect();
    let mut stored = compare_store(store, &memories, splits, &mut movable, &mut report)?;
    movable.retain(|id, m| match crate::dialog::is_stub(m) {
        true => {
            report.stub_missing.push(id.clone());
            false
        }
        false => true,
    });
    report.stub_missing.sort_unstable();
    report.store_rows = stored.len() as u64;
    report.store_digest = digest(&stored);
    let mut appends: Vec<Append> = movable
        .into_values()
        .map(|row| Append {
            record: record(&row, splits),
            row,
        })
        .collect();
    appends.sort_unstable_by(|a, b| a.row.id.cmp(&b.row.id));
    let appending: Vec<String> = appends.iter().map(|a| a.record.canonical_hash()).collect();
    report.would_append = appends.len() as u64;
    report.would_append_bytes = appends.iter().map(|a| a.row.content.len() as u64).sum();
    report.append_digest = append_digest(&appends);
    stored.extend(appending);
    report.target_rows = stored.len() as u64;
    report.target_digest = digest(&stored);
    Ok(Planned { report, appends })
}

/// sha256 of the columns of `m` the plan reads, not its access counters:
/// equal fingerprints plan and record the same way (D163, D168).
pub(crate) fn fingerprint(m: &Memory) -> String {
    let columns = serde_json::json!([
        m.id,
        m.content,
        m.category,
        m.tags,
        m.source,
        m.metadata,
        m.created_at,
        m.updated_at,
        m.capture_id,
        m.session_id,
        m.project,
        m.doc_id,
        m.chunk_index,
        m.sensitive,
    ]);
    sha256::digest(columns.to_string())
}

/// A fingerprint of the dry run's inputs: every live dialog row's columns
/// that the plan reads (not its access counters), and what each imported
/// file's bytes came from ([`Sources::identities`]).
fn revision(store: &Store<'_>, rows: &[Memory], sources: &Sources) -> Result<String> {
    let mut lines: Vec<String> = rows
        .iter()
        .map(|m| format!("row\t{}", fingerprint(m)))
        .collect();
    for (import_id, identity) in sources.identities(store)? {
        lines.push(format!("source\t{import_id}\t{identity}"));
    }
    lines.sort_unstable();
    Ok(sha256::digest(lines.join("\n")))
}

/// The store row `m` would become: its D150 record, with the conversation's
/// id when its file was split.
fn record(m: &Memory, splits: &Splits) -> DialogRecord {
    let mut r = as_record(m);
    if let Some(id) = splits.ids.get(&m.id) {
        r.capture_id.clone_from(id);
    }
    r
}

/// Count the rows that would take a generated capture id, overall and by
/// grouping key.
fn count_minted(rows: &[Memory], splits: &Splits, report: &mut Report) {
    let mut ids: BTreeMap<&'static str, BTreeSet<String>> = BTreeMap::new();
    for m in rows {
        let (key, id) = match (splits.ids.get(&m.id), minted_capture_id(m)) {
            (Some(id), _) => ("conversation", id.clone()),
            (None, Some(id)) => (mint_group(m).0.as_str(), id),
            (None, None) => continue,
        };
        report.minted_rows += 1;
        report
            .minted_by_key
            .entry(key.to_string())
            .or_default()
            .rows += 1;
        ids.entry(key).or_default().insert(id);
    }
    for (key, set) in &ids {
        if let Some(count) = report.minted_by_key.get_mut(*key) {
            count.groups = set.len() as u64;
        }
    }
    report.minted_capture_ids = ids.values().map(|s| s.len() as u64).sum();
}

/// Scan the store, if there is one, against `movable`, removing every id it
/// holds. Returns the canonical hash of each store row.
fn compare_store(
    store: &Store<'_>,
    memories: &Memories<'_>,
    splits: &Splits,
    movable: &mut HashMap<String, Memory>,
    report: &mut Report,
) -> Result<Vec<String>> {
    let mut hashes = Vec::new();
    let Some(file) = store_file(store) else {
        return Ok(hashes);
    };
    let dialogs = SqliteDialogs::open_read_only(&file)?;
    let blobs = BlobStore::new(file.with_file_name("blobs"));
    dialogs.scan(&mut |r| {
        let hash = r.canonical_hash();
        match blob_state(&blobs, &r, Depth::Quick)? {
            Blob::Missing => report.blob_missing.push(r.id.clone()),
            Blob::Mismatch => report.blob_mismatch.push(r.id.clone()),
            Blob::Intact => {}
        }
        // A capture may commit after the `memories` read: look it up again
        // before calling the row an orphan.
        let live = match movable.remove(&r.id) {
            Some(m) => Some(m),
            None => memories
                .get_live(&r.id)?
                .filter(|m| m.category == DIALOG_CATEGORY),
        };
        match live {
            None => report.no_memory.push(r.id),
            // A stored generated id stands even when this plan would mint
            // another, such as after the export that split it is gone.
            Some(m) if record(&m, splits).canonical_hash() == hash || matches_stored(&m, &r) => {
                report.already_present += 1;
            }
            Some(_) => report.drift.push(r.id),
        }
        hashes.push(hash);
        Ok(())
    })?;
    Ok(hashes)
}

/// The `append_digest` of `appends`: [`digest`] over their records'
/// canonical hashes.
pub(crate) fn append_digest(appends: &[Append]) -> String {
    let hashes: Vec<String> = appends.iter().map(|a| a.record.canonical_hash()).collect();
    digest(&hashes)
}

/// sha256 over `hashes` sorted, one per line.
pub(crate) fn digest(hashes: &[String]) -> String {
    let mut sorted: Vec<&str> = hashes.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    content_key(sorted.join("\n").as_bytes())
}
