//! Raw transcript retention: keeping the bytes an import was derived from.
//!
//! # What this exists to recover
//!
//! [`crate::importer::extract_messages`] pulls `{role, content}` out of a chat
//! export and [`crate::importer`]'s `text_of` then drops `tool_use`,
//! `tool_result`, `thinking` and image blocks. That flattening is correct —
//! storing tool chatter as memories would bury recallable facts under
//! transcript noise — but it is also *terminal*: the discarded material is
//! gone, and the envelope's own fields (`uuid`, `parentUuid`, `sessionId`,
//! per-message timestamps, token usage) were never read at all.
//!
//! This module makes the flattening lossless at the file level. The import
//! still produces exactly the same memories; the source bytes are additionally
//! set aside, and each memory records the byte span it came from. Nothing here
//! changes what a search returns.
//!
//! # Off unless configured
//!
//! [`archive_root`] returns `None` unless [`ARCHIVE_DIR_ENV`] is set, matching
//! the folder watcher (#55), webhook (#56) and embedder convention: the
//! disk-consuming thing stays off until asked for. Every function below is a
//! no-op in that state, so an import with archiving off is byte-identical to
//! one from before this module existed.
//!
//! # Its own tables
//!
//! `import_archives` and `import_archive_spans` are this crate's own, on the
//! engine (`db::archives`, `db::engine::archives`). They were kept apart
//! from the Python reference's tables while the schema was generated from
//! it, and stayed their own group when the store moved (ADR-0023).
//!
//! # Content-addressed, so a re-import costs nothing
//!
//! Blobs are stored at `<root>/<hash[0..2]>/<hash>` keyed on the same content
//! hash `chat_imports.hash` already uses. Importing the same file twice writes
//! one blob, through [`crate::blobs::BlobStore`]. That also makes the write
//! idempotent, which matters because the folder watcher re-scans the same
//! directory forever.
//!
//! # Not synced
//!
//! Archives are node-local by construction: they are large, and they describe
//! files that exist on one machine. Nothing here is reachable from the sync
//! outbox — these tables carry no triggers, and `sync/` enumerates the
//! reference's tables, not this one's.

use crate::blobs::BlobStore;
use crate::db::archives::{ArchiveRow, Archives, SpanSource};
use crate::db::memories::Memories;
use crate::db::Result as SqlResult;
use crate::db::Store;
use std::path::PathBuf;

/// Directory raw transcripts are retained under. Unset disables retention.
pub const ARCHIVE_DIR_ENV: &str = "REMIND_ME_ARCHIVE_DIR";

/// Most bytes [`source_for`] will return in one call.
///
/// A session transcript can run to tens of megabytes, and the caller is
/// usually assembling an LLM context. Truncation is reported rather than
/// silent — see [`ArchiveSource::truncated`].
pub const MAX_SOURCE_BYTES: usize = 256 * 1024;

/// The configured archive directory, or `None` when retention is off.
///
/// Read at call time rather than cached, matching [`crate::wiki_fs::Wiki`]'s
/// `from_env`, so a caller can relocate or disable it without restarting.
///
/// Deliberately **not** run through [`crate::import_paths::is_contained`].
/// That check guards paths an LLM can supply through a tool argument; this is
/// operator configuration at the same trust level as `REMIND_ME_DB_PATH` and
/// `REMIND_ME_WIKI_DIR`, neither of which is contained either.
pub fn archive_root() -> Option<PathBuf> {
    std::env::var(ARCHIVE_DIR_ENV)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(|v| PathBuf::from(crate::import_paths::expand_home(&v)))
}

/// Whether raw transcripts are being retained.
pub fn is_enabled() -> bool {
    archive_root().is_some()
}

/// Why a retention operation could not complete.
///
/// Every variant is something a caller degrades on rather than fails for: an
/// import whose archive could not be written is still a successful import.
#[derive(Debug)]
pub enum ArchiveError {
    Io(std::io::Error),
    Db(crate::db::StoreError),
}

impl std::fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{}", e),
            Self::Db(e) => write!(f, "{}", e),
        }
    }
}

impl std::error::Error for ArchiveError {}

impl From<std::io::Error> for ArchiveError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<crate::db::StoreError> for ArchiveError {
    fn from(e: crate::db::StoreError) -> Self {
        Self::Db(e)
    }
}

/// Retain `raw` as the source of `import_id`, if retention is on.
///
/// Returns the blob path when something was retained, `None` when retention is
/// off. Writing the blob is idempotent: an existing blob with this hash is
/// left alone rather than rewritten, since the hash is over these exact bytes.
pub fn store(
    store: &Store<'_>,
    import_id: &str,
    filename: &str,
    hash: &str,
    raw: &[u8],
) -> Result<Option<PathBuf>, ArchiveError> {
    let Some(root) = archive_root() else {
        return Ok(None);
    };
    // The raw copies are files outside the main store's fence.
    if store.is_read_only() {
        return Err(crate::db::node_mode::refusal().into());
    }

    let path = BlobStore::new(root).put_keyed(hash, raw)?;

    Archives::new(store).record(&ArchiveRow {
        import_id: import_id.to_string(),
        hash: hash.to_string(),
        filename: filename.to_string(),
        archive_path: path.to_string_lossy().into_owned(),
        byte_len: raw.len() as i64,
        archived_at: chrono::Utc::now().to_rfc3339(),
    })?;

    // Enforce retention at the point of growth, so an archive cannot outrun
    // its ceiling between manual passes. A no-op unless a limit is set, and a
    // failure is swallowed for the same reason the write above is: retention
    // housekeeping must never fail the import it is decorating.
    let _ = prune(store, false);

    Ok(Some(path))
}

/// The archive id a session's transcript is kept under.
pub fn session_import_id(session_id: &str) -> String {
    format!("session:{session_id}")
}

/// The archive id one memory's own source is kept under: a namespace apart
/// from [`session_import_id`], keyed by the row, so no session id can name
/// it and no other row shares it.
pub fn row_import_id(memory_id: &str) -> String {
    format!("row:{memory_id}")
}

/// Retain `raw` as the one copy of `import_id`, if retention is on,
/// replacing its previous copy.
///
/// A session is captured again on every hook firing, so one archive per
/// import is kept rather than one per firing: the new blob is written, the
/// row is replaced, and the old blob is unlinked unless another archive
/// still points at it. Spans are the caller's: it replaces a copy only with
/// one its recorded spans still read correctly.
pub fn replace(
    store: &Store<'_>,
    import_id: &str,
    raw: &[u8],
) -> Result<Option<PathBuf>, ArchiveError> {
    if !is_enabled() {
        return Ok(None);
    }
    // The raw copies are files outside the main store's fence.
    if store.is_read_only() {
        return Err(crate::db::node_mode::refusal().into());
    }
    let archives = Archives::new(store);
    let previous = archives.blob_of(import_id)?;
    let hash = sha256::digest(raw)[..16].to_string();
    let path = self::store(store, import_id, "transcript.jsonl", &hash, raw)?;

    if let Some((old_path, old_hash)) = previous {
        if old_hash != hash && archives.count_with_hash(&old_hash)? == 0 {
            // Already gone (pruned, or removed by hand) is the state wanted.
            match std::fs::remove_file(old_path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
    }
    Ok(path)
}

/// The bytes archived for `import_id`, or `None` when it has no archive or
/// its blob is gone.
pub fn archived_bytes(store: &Store<'_>, import_id: &str) -> Result<Option<Vec<u8>>, ArchiveError> {
    let Some((path, _)) = Archives::new(store).blob_of(import_id)? else {
        return Ok(None);
    };
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Record which bytes of an archived import produced `memory_id`.
///
/// A no-op when retention is off, so callers do not have to check first.
pub fn record_span(
    store: &Store<'_>,
    memory_id: &str,
    import_id: &str,
    byte_start: usize,
    byte_end: usize,
) -> SqlResult<()> {
    if !is_enabled() {
        return Ok(());
    }
    Archives::new(store).record_span(memory_id, import_id, byte_start as i64, byte_end as i64)
}

/// The raw source behind one memory.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ArchiveSource {
    pub memory_id: String,
    pub import_id: String,
    /// The originating file's name, as imported.
    pub filename: String,
    /// Byte offsets of this memory's span within the archived file.
    pub byte_start: usize,
    pub byte_end: usize,
    /// The span's bytes, lossily decoded as UTF-8.
    pub content: String,
    /// Whether `content` was cut at [`MAX_SOURCE_BYTES`].
    pub truncated: bool,
}

/// The raw envelope(s) behind a memory, or `None` when there is no archived
/// source for it — retention was off at import time, this memory did not come
/// from a file import, or the blob has since been pruned.
///
/// A missing blob reads as `None` rather than an error: an archive is a cache
/// of something already distilled into memories, and losing it must never turn
/// a working read path into a failing one.
///
/// # Sensitive memories
///
/// A memory marked `sensitive` yields `None` unless `include_sensitive`.
/// The raw source is strictly *more* than the memory distilled from it — it
/// carries the tool calls, file paths and reasoning that the flattening
/// removed — so a flag meaning "do not surface this by default" has to cover
/// the larger disclosure at least as well as the smaller one.
///
/// This mirrors [`crate::models::MemorySearchInput::include_sensitive`] rather
/// than [`crate::digest`]'s no-override exclusion. Digest is ambient and
/// scheduled, with no per-call intent to opt back in against; this is a
/// by-id read, which is a deliberate act by a caller who already has the id.
pub fn source_for(
    store: &Store<'_>,
    memory_id: &str,
    include_sensitive: bool,
) -> SqlResult<Option<ArchiveSource>> {
    if !include_sensitive {
        let sensitive = Memories::new(store).sensitivity(memory_id)?;
        if sensitive.unwrap_or(false) {
            return Ok(None);
        }
    }

    let Some(SpanSource {
        import_id,
        byte_start: start,
        byte_end: end,
        archive_path,
        filename,
    }) = Archives::new(store).span_source(memory_id)?
    else {
        return Ok(None);
    };

    let Ok(bytes) = std::fs::read(&archive_path) else {
        return Ok(None);
    };

    let start = (start.max(0) as usize).min(bytes.len());
    let end = (end.max(0) as usize).min(bytes.len());
    if end <= start {
        return Ok(None);
    }

    let span = &bytes[start..end];
    let truncated = span.len() > MAX_SOURCE_BYTES;
    let span = if truncated {
        &span[..MAX_SOURCE_BYTES]
    } else {
        span
    };

    Ok(Some(ArchiveSource {
        memory_id: memory_id.to_string(),
        import_id,
        filename,
        byte_start: start,
        byte_end: end,
        content: String::from_utf8_lossy(span).into_owned(),
        truncated,
    }))
}

/// The largest span [`span_bytes`] reads. A transcript is bounded at
/// [`crate::transcript::MAX_TRANSCRIPT_BYTES`] where it arrives, and its
/// redacted archive may grow by its replacements, so twice that.
pub(crate) const MAX_SPAN_BYTES: u64 = 2 * crate::transcript::MAX_TRANSCRIPT_BYTES as u64;

/// What [`span_bytes`] read.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SpanRead {
    /// The span's bytes, uncut.
    Bytes(Vec<u8>),
    /// No span is recorded, or its blob is gone.
    Missing,
    /// A span that is not read: inverted, outside its blob, or over
    /// [`MAX_SPAN_BYTES`]. Says which.
    Unsupported(String),
}

/// The span recorded for `memory_id`, reading only its own range of the
/// archive blob. For internal checks (D133) only: it ignores `sensitive`,
/// which [`source_for`], the read path, honours.
pub(crate) fn span_bytes(store: &Store<'_>, memory_id: &str) -> Result<SpanRead, ArchiveError> {
    use std::io::{Read, Seek, SeekFrom};
    let Some(span) = Archives::new(store).span_source(memory_id)? else {
        return Ok(SpanRead::Missing);
    };
    let mut file = match std::fs::File::open(&span.archive_path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(SpanRead::Missing),
        Err(e) => return Err(e.into()),
    };
    let blob_len = file.metadata()?.len();
    let (Ok(start), Ok(end)) = (u64::try_from(span.byte_start), u64::try_from(span.byte_end))
    else {
        return Ok(unsupported(&span, "negative offset"));
    };
    if start > end || end > blob_len {
        return Ok(unsupported(
            &span,
            &format!("outside a {blob_len}-byte blob"),
        ));
    }
    if end - start > MAX_SPAN_BYTES {
        return Ok(unsupported(&span, &format!("over {MAX_SPAN_BYTES} bytes")));
    }
    file.seek(SeekFrom::Start(start))?;
    // Bounded above, so the length fits in memory and in usize.
    let mut bytes = vec![0; (end - start) as usize];
    file.read_exact(&mut bytes)?;
    Ok(SpanRead::Bytes(bytes))
}

fn unsupported(span: &SpanSource, why: &str) -> SpanRead {
    SpanRead::Unsupported(format!(
        "span {}..{} of {}: {why}",
        span.byte_start, span.byte_end, span.import_id
    ))
}

/// Drop an import's archive: its spans, its row, and its blob.
///
/// Called from [`crate::undo_import`]. Undoing an import deletes the
/// `chat_imports` tracking row so the content becomes re-importable; leaving
/// the archive behind would strand a blob nothing references.
///
/// The blob is only unlinked when no *other* import still points at it —
/// content-addressed storage means two imports of the same file share one.
///
/// Returns the number of blobs actually removed.
pub fn forget_import(store: &Store<'_>, import_id: &str) -> SqlResult<usize> {
    let archives = Archives::new(store);
    let row = archives.blob_of(import_id)?;
    archives.remove(import_id)?;

    let Some((archive_path, hash)) = row else {
        return Ok(0);
    };

    if archives.count_with_hash(&hash)? > 0 {
        return Ok(0);
    }

    Ok(usize::from(std::fs::remove_file(&archive_path).is_ok()))
}

/// Retain nothing older than this many days. Unset means no age limit.
pub const ARCHIVE_MAX_AGE_DAYS_ENV: &str = "REMIND_ME_ARCHIVE_MAX_AGE_DAYS";
/// Keep total archive bytes at or under this. Unset means no size limit.
pub const ARCHIVE_MAX_BYTES_ENV: &str = "REMIND_ME_ARCHIVE_MAX_BYTES";

fn env_u64(key: &str) -> Option<u64> {
    std::env::var(key)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
}

/// What a prune pass did, or would do.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct PruneReport {
    /// Archived imports considered.
    pub examined: usize,
    pub removed_for_age: usize,
    pub removed_for_size: usize,
    /// Distinct blob bytes freed. Two imports of one file share a blob, so
    /// this is disk reclaimed, not the sum of the rows' `byte_len`.
    pub bytes_reclaimed: u64,
    /// Distinct blob bytes still retained afterwards.
    pub bytes_remaining: u64,
    /// Whether either limit is configured at all. False means this pass could
    /// never remove anything, which is worth saying out loud — a report of
    /// zero removals otherwise reads as "nothing was old enough".
    pub limits_configured: bool,
    pub dry_run: bool,
}

/// One archived import, as retention sees it.
struct Retained {
    import_id: String,
    hash: String,
    byte_len: u64,
    archived_at: chrono::DateTime<chrono::Utc>,
}

/// Enforce the configured age and size ceilings.
///
/// # What "size" means here
///
/// Blobs are content-addressed, so two imports of the same file are two rows
/// pointing at one file. Totals are therefore summed over **distinct hashes**,
/// not over rows — summing rows would over-count a duplicated import and
/// evict history to reclaim bytes that were never on disk.
///
/// # Eviction order
///
/// Oldest first, by `archived_at`. That keeps the newest transcript — the one
/// most likely to be drilled into — and means a just-written archive survives
/// unless it alone exceeds the ceiling.
///
/// # Unset means unlimited
///
/// Neither limit has a default. Someone already running with
/// `REMIND_ME_ARCHIVE_DIR` set has an archive they chose to keep, and turning
/// on silent deletion underneath them during an upgrade would be the wrong
/// way round. `limits_configured` reports which state the caller is in.
///
/// Pruning drops the archive only — the memories derived from it are
/// untouched, and [`source_for`] already reads a missing blob as "no source"
/// rather than an error, so a pruned import degrades exactly like one imported
/// before retention was switched on.
pub fn prune(store: &Store<'_>, dry_run: bool) -> Result<PruneReport, ArchiveError> {
    if !dry_run && store.is_read_only() {
        return Err(crate::db::node_mode::refusal().into());
    }
    let max_age_days = env_u64(ARCHIVE_MAX_AGE_DAYS_ENV);
    let max_bytes = env_u64(ARCHIVE_MAX_BYTES_ENV);

    let mut report = PruneReport {
        dry_run,
        limits_configured: max_age_days.is_some() || max_bytes.is_some(),
        ..Default::default()
    };

    let rows: Vec<Retained> = Archives::new(store)
        .oldest_first()?
        .into_iter()
        .map(|row| Retained {
            // An unparseable timestamp is treated as epoch, so it sorts
            // oldest and is the first thing an age limit removes. A row
            // whose date cannot be read is exactly the row least worth
            // keeping, and skipping it would make it permanently
            // unprunable.
            archived_at: chrono::DateTime::parse_from_rfc3339(&row.archived_at)
                .map(|t| t.with_timezone(&chrono::Utc))
                .unwrap_or(chrono::DateTime::UNIX_EPOCH),
            import_id: row.import_id,
            hash: row.hash,
            byte_len: row.byte_len.max(0) as u64,
        })
        .collect();

    report.examined = rows.len();
    if !report.limits_configured {
        report.bytes_remaining = distinct_bytes(rows.iter());
        return Ok(report);
    }

    let now = chrono::Utc::now();
    let mut doomed: Vec<&Retained> = Vec::new();
    let mut keeping: Vec<&Retained> = Vec::new();

    for row in &rows {
        let too_old =
            max_age_days.is_some_and(|days| (now - row.archived_at).num_days() > days as i64);
        if too_old {
            doomed.push(row);
        } else {
            keeping.push(row);
        }
    }
    report.removed_for_age = doomed.len();

    if let Some(ceiling) = max_bytes {
        // `keeping` is oldest-first, so advancing the window start evicts in
        // the right order. Recomputed per step rather than subtracted: a blob
        // shared by two retained imports only stops costing bytes when the
        // *last* of them goes, and running-total arithmetic gets that wrong.
        let mut cut = 0;
        while cut < keeping.len() && distinct_bytes(keeping[cut..].iter().copied()) > ceiling {
            doomed.push(keeping[cut]);
            report.removed_for_size += 1;
            cut += 1;
        }
        keeping.drain(..cut);
    }

    report.bytes_remaining = distinct_bytes(keeping.iter().copied());
    report.bytes_reclaimed = distinct_bytes(rows.iter()) - report.bytes_remaining;

    if dry_run {
        return Ok(report);
    }

    for row in doomed {
        forget_import(store, &row.import_id)?;
    }
    Ok(report)
}

/// Total bytes on disk for a set of retained imports, counting each distinct
/// blob once.
fn distinct_bytes<'a>(rows: impl Iterator<Item = &'a Retained>) -> u64 {
    let mut seen = std::collections::HashSet::new();
    rows.filter(|r| seen.insert(r.hash.clone()))
        .map(|r| r.byte_len)
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One synthetic archive blob and its row, with spans for `rows`.
    fn shared_archive(
        store: &Store<'_>,
        dir: &std::path::Path,
        bytes: &[u8],
        rows: &[(&str, i64, i64)],
    ) {
        let path = dir.join("blob");
        std::fs::write(&path, bytes).unwrap();
        let archives = Archives::new(store);
        archives
            .record(&ArchiveRow {
                import_id: "session:s".into(),
                hash: "h".into(),
                filename: "transcript.jsonl".into(),
                archive_path: path.to_string_lossy().into_owned(),
                byte_len: bytes.len() as i64,
                archived_at: "2026-11-27T00:00:00Z".into(),
            })
            .unwrap();
        for (id, start, end) in rows {
            archives.record_span(id, "session:s", *start, *end).unwrap();
        }
    }

    #[test]
    fn rows_sharing_an_archive_each_read_only_their_range() {
        let dir = std::env::temp_dir().join(format!("span_{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::Database::open(dir.join("remind_me.db")).unwrap();
        let store = db.store();
        shared_archive(
            &store,
            &dir,
            b"0123456789",
            &[
                ("mem_a", 0, 4),
                ("mem_b", 4, 10),
                ("mem_out", 6, 11),
                ("mem_inv", 5, 2),
            ],
        );

        assert_eq!(
            span_bytes(&store, "mem_a").unwrap(),
            SpanRead::Bytes(b"0123".to_vec())
        );
        assert_eq!(
            span_bytes(&store, "mem_b").unwrap(),
            SpanRead::Bytes(b"456789".to_vec())
        );
        for id in ["mem_out", "mem_inv"] {
            assert!(
                matches!(span_bytes(&store, id).unwrap(), SpanRead::Unsupported(_)),
                "{id}"
            );
        }
        assert_eq!(span_bytes(&store, "mem_none").unwrap(), SpanRead::Missing);
        let _ = std::fs::remove_dir_all(dir);
    }
}
