//! Watched-folder ingestion: files appear in a directory, memories appear in
//! the store.
//!
//! # Polling, deliberately
//!
//! Directories are scanned on an interval rather than watched through
//! filesystem events. That is a choice, not a limitation: it needs no
//! additional dependency, it behaves identically on every platform, and it
//! matches the background-loop shape the rest of the system uses. An
//! event-based watcher would be a defensible alternative; it would also be a
//! new dependency and a new class of platform-specific failure.
//!
//! # The debounce is the subtle part
//!
//! A file whose modification time is younger than [`DEFAULT_GRACE_SECONDS`] is
//! **deferred** until a later scan observes the same `(mtime, size)`
//! signature. That is what stops a file being ingested while it is still being
//! written — a half-flushed export would otherwise become a truncated memory
//! that dedup then pins in place, because its hash is stable and wrong.
//!
//! A file modified *before* the grace window — the ordinary startup-backlog
//! case — ingests immediately. Only implementing the delay would give you a
//! watcher that waits a minute before touching anything on every restart.
//!
//! # Changed files supersede their previous import
//!
//! Re-importing an edited file leaves the previous version's chunks in the
//! store, where they would keep matching searches. Those memories are marked
//! superseded, which every read path already excludes. A memory the user
//! explicitly deleted is left alone — a re-import must not resurrect or
//! silently alter something someone chose to remove.
//!
//! Supersession depends on remembering, per watched path, which import
//! produced it — see [`Watcher::imports`] — for as long as that path might
//! plausibly come back changed. "Plausibly" is bounded rather than
//! unconditional: an entry is evicted once its file has been missing for
//! [`DEFAULT_IMPORTS_STALE_SCANS`] consecutive scans, so a watch directory
//! with years of churn does not carry one entry forever for every filename
//! ever seen.
//!
//! # Claude Code sessions are captured, not imported
//!
//! The transcripts directory ([`WATCH_CLAUDE_PROJECTS_ENV`]) is watched in
//! [`Ingest::Sessions`] mode: each `<project>/<session>.jsonl` goes through
//! [`crate::session_ops::sync_session`], the per-session capture the plugin
//! hooks write, so a session is stored once whichever of the two saw it
//! first, and a growing one is refreshed in place rather than re-imported.
//! The first scan therefore backfills every older session the hooks never
//! saw. A live session appends on every turn, so it is left until it has
//! been idle for [`DEFAULT_SESSION_IDLE_SECONDS`] ([`WATCH_IDLE_ENV`]).

use crate::db::memories::Memories;
use crate::db::Result;
use crate::db::{SecondarySource, Store};
use crate::import_paths::{
    import_roots, is_contained, resolve_lexically, split_path_list, SUPPORTED_SUFFIXES,
};
use crate::importer::import_file;
use crate::models::{ImportKind, ImportOutcome};
use crate::session_ops::{session_files, sync_session, SessionSync};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Directories to watch, in the platform's own `PATH`-list syntax (see
/// [`crate::import_paths::split_path_list`]).
pub const WATCH_DIRS_ENV: &str = "REMIND_ME_WATCH_DIRS";
/// Seconds between scans.
pub const WATCH_INTERVAL_ENV: &str = "REMIND_ME_WATCH_INTERVAL";
/// Seconds a file must be untouched before it is considered stable.
pub const WATCH_GRACE_ENV: &str = "REMIND_ME_WATCH_GRACE";
/// Seconds a file must have been idle before it is ingested at all. Defaults
/// to `0` for watch directories and [`DEFAULT_SESSION_IDLE_SECONDS`] for
/// Claude Code sessions.
pub const WATCH_IDLE_ENV: &str = "REMIND_ME_WATCH_IDLE";

/// `1` makes Claude Code's session-transcript directory (`.claude/projects`
/// under the home directory) the watch root when [`WATCH_DIRS_ENV`] is unset.
/// Off by default: transcripts hold everything said in a session, so reading
/// them is an explicit choice.
pub const WATCH_CLAUDE_PROJECTS_ENV: &str = "REMIND_ME_WATCH_CLAUDE_PROJECTS";

pub const DEFAULT_INTERVAL_SECONDS: u64 = 60;
pub const DEFAULT_GRACE_SECONDS: u64 = 5;
/// Ten minutes: long enough that a session paused between turns is not
/// captured on every pause, short enough that a finished one lands soon.
pub const DEFAULT_SESSION_IDLE_SECONDS: u64 = 600;

/// How a watcher turns a settled file into memories.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ingest {
    /// Any supported file, through the chat importer.
    #[default]
    Files,
    /// Claude Code `<project>/<session>.jsonl` transcripts, through the
    /// per-session capture.
    Sessions,
}

/// Consecutive absent scans after which an `imports` entry is evicted.
///
/// At the default one-minute interval that is a day's worth of scans: long
/// enough that an ordinary blip (a sync client pausing, a file briefly moved
/// out and back) does not cost a file its supersession history, short enough
/// that a directory with years of churn does not grow `imports` by one entry
/// per filename ever seen. See the comment on [`Watcher::imports`] for what
/// eviction means for a file that does eventually come back.
pub const DEFAULT_IMPORTS_STALE_SCANS: u32 = 1_440;

/// Recent errors kept for the status report.
const ERROR_HISTORY: usize = 10;

/// What one scan pass did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanCounts {
    /// Files imported this pass.
    pub ingested: usize,
    /// Files the importer recognised as already-imported content.
    pub skipped: usize,
    /// Files too fresh to trust yet; they will be reconsidered next pass.
    pub debounced: usize,
    /// Memories superseded because their file changed.
    pub superseded: usize,
    pub errors: usize,
}

/// A watch directory that was refused, and why.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RejectedDir {
    pub path: String,
    pub reason: String,
}

/// The watcher's state, for `remind_me_watch_status`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchStatus {
    /// Whether any watch directory is configured at all.
    pub enabled: bool,
    /// Whether a scan loop is actually running (#203).
    ///
    /// Distinct from `enabled`, which only says directories are configured.
    /// The two were indistinguishable until the loop existed, and every
    /// counter below was structurally zero because the status surface built a
    /// fresh `Watcher` to report on rather than reaching the running one.
    ///
    /// `true` only when [`live_status`] answered — that is, when this process
    /// holds a registered loop whose thread has not been joined.
    pub running: bool,
    pub watch_dirs: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rejected_dirs: Vec<RejectedDir>,
    pub interval_seconds: u64,
    pub grace_seconds: u64,
    pub idle_seconds: u64,
    pub ingest: Ingest,
    pub scans: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_scan_at: Option<String>,
    pub files_ingested: usize,
    pub files_skipped: usize,
    pub memories_superseded: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub recent_errors: Vec<String>,
    /// Memories not yet folded into the wiki. Filled in by the tool layer,
    /// which has the connection; the watcher itself does not (#201).
    pub pending_wiki_compile: usize,
    /// Says what to configure when nothing is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

fn env_seconds(key: &str, default: u64) -> u64 {
    std::env::var(key)
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(default)
}

/// Configured watch directories, split into accepted and refused.
///
/// A directory outside the import roots is **refused** — the watcher ingests
/// through the same importer as `remind_me_import_chat`, so it inherits the
/// same containment rule (`SE-02`). Letting a watch directory sit outside the
/// roots would be a way to import from anywhere by configuration, which is the
/// boundary the roots exist to draw.
///
/// A directory that does not exist yet is **accepted**: someone may create it
/// later, and scans skip what is not there.
pub fn validate_watch_dirs(dirs: &[PathBuf]) -> (Vec<PathBuf>, Vec<RejectedDir>) {
    let roots = import_roots();
    let mut accepted = Vec::new();
    let mut rejected = Vec::new();

    for dir in dirs {
        let resolved = resolve_lexically(dir);
        if is_contained(&resolved, &roots) {
            accepted.push(resolved);
        } else {
            rejected.push(RejectedDir {
                path: resolved.display().to_string(),
                reason: "watch dir not in allowed import roots".to_string(),
            });
        }
    }
    (accepted, rejected)
}

/// Watch directories from the environment: [`WATCH_DIRS_ENV`] when set,
/// else the Claude Code transcripts directory when
/// [`WATCH_CLAUDE_PROJECTS_ENV`] is `1`, else none.
pub fn configured_watch_dirs() -> Vec<PathBuf> {
    configured_watch().0
}

/// [`configured_watch_dirs`], with how they are ingested.
fn configured_watch() -> (Vec<PathBuf>, Ingest) {
    let explicit = std::env::var(WATCH_DIRS_ENV)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(|raw| {
            split_path_list(&raw)
                .into_iter()
                .map(PathBuf::from)
                .collect::<Vec<_>>()
        });
    match explicit {
        Some(dirs) => (dirs, Ingest::Files),
        None => (claude_projects_dir(), Ingest::Sessions),
    }
}

/// The transcripts directory when [`WATCH_CLAUDE_PROJECTS_ENV`] is `1` and a
/// home directory is known, else empty.
fn claude_projects_dir() -> Vec<PathBuf> {
    let flag = std::env::var(WATCH_CLAUDE_PROJECTS_ENV).ok();
    claude_projects_in(flag.as_deref(), dirs::home_dir())
}

fn claude_projects_in(flag: Option<&str>, home: Option<PathBuf>) -> Vec<PathBuf> {
    if flag != Some("1") {
        return Vec::new();
    }
    home.map(|home| home.join(".claude").join("projects"))
        .into_iter()
        .collect()
}

/// Mark a previous import's memories superseded by a newer one.
///
/// Returns how many were superseded.
///
/// **A soft-deleted memory is left alone.** Re-importing a changed file must
/// not touch something the user explicitly removed — superseding it would be a
/// silent write to a record they had already decided about.
///
/// The value written is an *import* id rather than a memory id. Both satisfy
/// the `superseded_by IS NULL` filter every read path uses, so stale chunks
/// drop out of search while staying in the database for audit.
///
/// Dialog rows are skipped: the verbatim record is never retired
/// automatically (D13, [`crate::dialog`]), so after a re-import the old
/// dialogs stay live beside the new ones.
pub fn supersede_import(
    store: &Store<'_>,
    old_import_id: &str,
    new_import_id: &str,
) -> Result<usize> {
    Memories::new(store).supersede_import(old_import_id, new_import_id, &Utc::now().to_rfc3339())
}

/// A file's identity for change detection.
type Signature = (u64, u64);

/// Polls watch directories and ingests files that have settled.
///
/// One scan pass is [`Watcher::scan_once`], which is where all the behaviour
/// lives — the interval loop only calls it. Keeping the pass separately
/// callable is what makes the debounce testable without waiting on wall-clock
/// time.
pub struct Watcher {
    watch_dirs: Vec<PathBuf>,
    rejected: Vec<RejectedDir>,
    interval: u64,
    grace: u64,
    /// Seconds since its last write before a file is considered at all.
    idle: u64,
    ingest: Ingest,
    category: String,
    tags: Vec<String>,
    extract_mode: String,
    max_length: usize,

    /// Signature last *attempted*, so an unchanged file is not retried.
    attempted: HashMap<PathBuf, Signature>,
    /// Signature seen but not yet trusted, pending a second identical sighting.
    pending: HashMap<PathBuf, Signature>,
    /// The import each path most recently produced, for supersession.
    ///
    /// Deliberately *not* pruned to `seen` every scan the way `attempted` and
    /// `pending` are (see `scan_once`): a file that comes back changed still
    /// has to supersede its previous import's memories, and that requires
    /// remembering the import across however many scans the file was absent.
    ///
    /// That memory is bounded, not indefinite. `imports_absent` counts each
    /// entry's consecutive absent-from-`seen` scans; once a path reaches
    /// [`DEFAULT_IMPORTS_STALE_SCANS`] (or `imports_stale_after_scans`, in a
    /// test) absences in a row, its `imports` entry is evicted on the
    /// assumption the file is gone for good rather than merely late to
    /// return. A file that *does* reappear after eviction still gets
    /// ingested — it just does so as a fresh import with nothing to
    /// supersede, exactly like a path never seen before. That is judged an
    /// acceptable trade for keeping this map's size bounded by recent churn
    /// rather than by every distinct filename the process has ever observed
    /// over months or years of runtime.
    imports: HashMap<PathBuf, String>,
    /// Consecutive scans each `imports` entry's path has been missing from
    /// `seen`. Only holds entries currently absent; a path that is seen
    /// again has its counter removed (equivalent to resetting it to zero).
    imports_absent: HashMap<PathBuf, u32>,
    /// Absence threshold for evicting an `imports` entry. Defaults to
    /// [`DEFAULT_IMPORTS_STALE_SCANS`]; overridable so tests do not have to
    /// run a real day's worth of scans to exercise eviction.
    imports_stale_after_scans: u32,

    scans: usize,
    last_scan_at: Option<String>,
    files_ingested: usize,
    files_skipped: usize,
    memories_superseded: usize,
    errors: std::collections::VecDeque<String>,
}

impl Watcher {
    /// Build a watcher over already-validated directories.
    pub fn new(watch_dirs: Vec<PathBuf>, rejected: Vec<RejectedDir>) -> Self {
        Self {
            watch_dirs,
            rejected,
            interval: env_seconds(WATCH_INTERVAL_ENV, DEFAULT_INTERVAL_SECONDS),
            grace: env_seconds(WATCH_GRACE_ENV, DEFAULT_GRACE_SECONDS),
            idle: env_seconds(WATCH_IDLE_ENV, 0),
            ingest: Ingest::Files,
            category: "chat_import".to_string(),
            tags: Vec::new(),
            extract_mode: "assistant_messages".to_string(),
            max_length: 10_000,
            attempted: HashMap::new(),
            pending: HashMap::new(),
            imports: HashMap::new(),
            imports_absent: HashMap::new(),
            imports_stale_after_scans: DEFAULT_IMPORTS_STALE_SCANS,
            scans: 0,
            last_scan_at: None,
            files_ingested: 0,
            files_skipped: 0,
            memories_superseded: 0,
            errors: std::collections::VecDeque::new(),
        }
    }

    /// Build a watcher from the environment, or `None` when nothing is
    /// configured or every configured directory was refused.
    ///
    /// Gated on configuration for the same reason the webhook endpoint is: a
    /// watcher with no directories is not a running feature, and reporting it
    /// as one would be misleading.
    pub fn from_env() -> Option<Self> {
        let (configured, ingest) = configured_watch();
        if configured.is_empty() {
            return None;
        }
        let (accepted, rejected) = validate_watch_dirs(&configured);
        if accepted.is_empty() {
            return None;
        }
        let watcher = Self::new(accepted, rejected);
        Some(match ingest {
            Ingest::Files => watcher,
            Ingest::Sessions => watcher.with_sessions(),
        })
    }

    /// Ingest the watch directories as Claude Code session folders, with the
    /// idle period defaulting to [`DEFAULT_SESSION_IDLE_SECONDS`].
    pub fn with_sessions(mut self) -> Self {
        self.ingest = Ingest::Sessions;
        self.idle = env_seconds(WATCH_IDLE_ENV, DEFAULT_SESSION_IDLE_SECONDS);
        self
    }

    /// Override the idle period.
    pub fn with_idle(mut self, seconds: u64) -> Self {
        self.idle = seconds;
        self
    }

    /// Seconds between scans.
    pub fn interval(&self) -> u64 {
        self.interval
    }

    pub fn with_grace(mut self, seconds: u64) -> Self {
        self.grace = seconds;
        self
    }

    /// Override how many consecutive absent scans an `imports` entry
    /// survives before eviction. Test-only in practice — production takes
    /// [`DEFAULT_IMPORTS_STALE_SCANS`].
    pub fn with_imports_stale_after_scans(mut self, scans: u32) -> Self {
        self.imports_stale_after_scans = scans;
        self
    }

    /// Supported, non-hidden files under every watch directory.
    ///
    /// Hidden entries are judged **relative to the watch directory**, so
    /// watching `~/.notes` works while `~/notes/.git/` is still skipped.
    ///
    /// In [`Ingest::Sessions`] mode only `<project>/<session>.jsonl` counts:
    /// deeper files are a session's subagent transcripts, not sessions.
    fn candidates(&mut self) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let mut errors = Vec::new();
        for root in &self.watch_dirs {
            if !root.is_dir() {
                // May be created later; scans skip what is not there.
                continue;
            }
            match self.ingest {
                Ingest::Files => collect(root, root, &mut files),
                Ingest::Sessions => match session_files(root) {
                    Ok(found) => {
                        files.extend(found.files);
                        errors.extend(
                            found
                                .failed
                                .into_iter()
                                .map(|(dir, e)| format!("{}: {e}", dir.display())),
                        );
                    }
                    Err(e) => errors.push(e.to_string()),
                },
            }
        }
        for error in errors {
            self.record_error(error);
        }
        files.sort();
        files.dedup();
        files
    }

    /// Run one scan pass.
    pub fn scan_once(&mut self, store: &Store<'_>) -> ScanCounts {
        let _span = crate::telemetry::maybe_span("watcher.scan");
        let mut counts = ScanCounts::default();
        let now = now_seconds();
        let mut seen: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();

        for path in self.candidates() {
            let Some(signature) = signature_of(&path) else {
                continue; // vanished mid-scan
            };
            seen.insert(path.clone());

            if self.attempted.get(&path) == Some(&signature) {
                // Unchanged since the last attempt: not work, and not counted.
                continue;
            }
            let age = now.saturating_sub(signature.0);
            if age < self.idle {
                // Still being written to, by this measure; not even pending.
                counts.debounced += 1;
                continue;
            }
            if age < self.grace && self.pending.get(&path) != Some(&signature) {
                // Too fresh, and this is the first sighting at this signature.
                self.pending.insert(path.clone(), signature);
                counts.debounced += 1;
                continue;
            }

            self.ingest(store, &path, signature, &mut counts);
            self.pending.remove(&path);
        }

        // Forget per-path state for files that vanished, so a recreated file
        // debounces again. `imports` is kept deliberately: a file that comes
        // back changed still has to supersede its previous import's memories.
        self.pending.retain(|path, _| seen.contains(path));
        self.attempted.retain(|path, _| seen.contains(path));

        // `imports` is bounded rather than kept forever: track each entry's
        // consecutive absence from `seen`, and evict once that streak reaches
        // `imports_stale_after_scans`. A path seen this scan has its streak
        // cleared, so a file that keeps returning never ages out no matter
        // how long the process has been running.
        for path in self.imports.keys() {
            if seen.contains(path) {
                self.imports_absent.remove(path);
            } else {
                *self.imports_absent.entry(path.clone()).or_insert(0) += 1;
            }
        }
        let stale_after = self.imports_stale_after_scans;
        let imports_absent = &self.imports_absent;
        self.imports
            .retain(|path, _| imports_absent.get(path).copied().unwrap_or(0) < stale_after);
        self.imports_absent
            .retain(|path, _| self.imports.contains_key(path));

        self.scans += 1;
        self.last_scan_at = Some(Utc::now().to_rfc3339());
        self.files_ingested += counts.ingested;
        self.files_skipped += counts.skipped;
        self.memories_superseded += counts.superseded;
        counts
    }

    fn ingest(
        &mut self,
        store: &Store<'_>,
        path: &Path,
        signature: Signature,
        counts: &mut ScanCounts,
    ) {
        if self.ingest == Ingest::Sessions {
            self.ingest_session(store, path, signature, counts);
            return;
        }
        let outcome = import_file(
            store,
            path,
            &self.category,
            &self.tags,
            &self.extract_mode,
            self.max_length,
            ImportKind::Auto,
        );

        // Record the signature whatever happened, including on failure: a file
        // that cannot be parsed should not be retried every minute until
        // someone changes it.
        self.attempted.insert(path.to_path_buf(), signature);

        match outcome {
            Ok(ImportOutcome::Imported { import_id, .. }) => {
                let superseded = match self.imports.get(path) {
                    Some(previous) if *previous != import_id => {
                        supersede_import(store, previous, &import_id).unwrap_or(0)
                    }
                    _ => 0,
                };
                self.imports.insert(path.to_path_buf(), import_id);
                counts.ingested += 1;
                counts.superseded += superseded;
            }
            Ok(ImportOutcome::Skipped { import_id, .. }) => {
                // Adopt the existing import so a later edit supersedes it —
                // this is the first-scan-after-restart case.
                self.imports.insert(path.to_path_buf(), import_id);
                counts.skipped += 1;
            }
            Ok(ImportOutcome::Failed { reason, .. }) => {
                counts.errors += 1;
                self.record_error(format!("{}: {}", path.display(), reason));
            }
            Err(e) => {
                counts.errors += 1;
                self.record_error(format!("{}: {}", path.display(), e));
            }
        }
    }

    fn ingest_session(
        &mut self,
        store: &Store<'_>,
        path: &Path,
        signature: Signature,
        counts: &mut ScanCounts,
    ) {
        // Recorded whatever happened, as for a file: see `ingest`.
        self.attempted.insert(path.to_path_buf(), signature);
        match sync_session(store, path) {
            Ok(SessionSync::Captured | SessionSync::Refreshed) => counts.ingested += 1,
            Ok(SessionSync::Unchanged | SessionSync::Empty) => counts.skipped += 1,
            Err(e) => {
                counts.errors += 1;
                self.record_error(format!("{}: {}", path.display(), e));
            }
        }
    }

    fn record_error(&mut self, message: String) {
        if self.errors.len() >= ERROR_HISTORY {
            self.errors.pop_front();
        }
        self.errors.push_back(message);
    }

    /// A status snapshot.
    ///
    /// `running` is `false` here and set by [`live_status`] for the watcher
    /// that is actually looping — a `Watcher` built to be inspected is not
    /// running by virtue of existing, which is the distinction #203 was about.
    pub fn status(&self) -> WatchStatus {
        WatchStatus {
            enabled: true,
            running: false,
            pending_wiki_compile: 0,
            watch_dirs: self
                .watch_dirs
                .iter()
                .map(|d| d.display().to_string())
                .collect(),
            rejected_dirs: self.rejected.clone(),
            interval_seconds: self.interval,
            grace_seconds: self.grace,
            idle_seconds: self.idle,
            ingest: self.ingest,
            scans: self.scans,
            last_scan_at: self.last_scan_at.clone(),
            files_ingested: self.files_ingested,
            files_skipped: self.files_skipped,
            memories_superseded: self.memories_superseded,
            recent_errors: self.errors.iter().cloned().collect(),
            hint: None,
        }
    }
}

/// The status of a watcher that is not configured.
///
/// Distinguishable from a configured-but-idle one: it says what to set rather
/// than reporting a bare `false`, which could not tell "no watcher here" apart
/// from "the watcher stopped".
pub fn disabled_status() -> WatchStatus {
    let configured = configured_watch_dirs();
    let (_, rejected) = validate_watch_dirs(&configured);
    WatchStatus {
        enabled: false,
        running: false,
        pending_wiki_compile: 0,
        watch_dirs: Vec::new(),
        rejected_dirs: rejected,
        interval_seconds: env_seconds(WATCH_INTERVAL_ENV, DEFAULT_INTERVAL_SECONDS),
        grace_seconds: env_seconds(WATCH_GRACE_ENV, DEFAULT_GRACE_SECONDS),
        idle_seconds: env_seconds(WATCH_IDLE_ENV, 0),
        ingest: Ingest::Files,
        scans: 0,
        last_scan_at: None,
        files_ingested: 0,
        files_skipped: 0,
        memories_superseded: 0,
        recent_errors: Vec::new(),
        hint: Some(format!(
            "set {} to colon-separated directories inside the import roots to \
             enable the folder watcher",
            WATCH_DIRS_ENV
        )),
    }
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        // Hidden relative to the watch root, so watching a hidden directory
        // still works while `.git` inside it does not.
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with('.'))
            && path != root
        {
            continue;
        }
        if path.is_dir() {
            collect(root, &path, out);
        } else if path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_lowercase())
            .is_some_and(|s| SUPPORTED_SUFFIXES.contains(&s.as_str()))
        {
            out.push(path);
        }
    }
}

fn signature_of(path: &Path) -> Option<Signature> {
    let metadata = std::fs::metadata(path).ok()?;
    let mtime = metadata
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    Some((mtime, metadata.len()))
}

fn now_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// The scan loop
// ---------------------------------------------------------------------------

/// The watcher this process is running, if any.
///
/// A process-global rather than state threaded through `McpServer`, because
/// `remind_me_watch_status` is dispatched deep inside the tool match with no
/// route back to whatever `main` is holding. The alternative — plumbing a
/// handle through the server, the dispatcher and every tool arm — would touch
/// far more code to serve one status surface.
///
/// `Mutex<Option<..>>` rather than `OnceLock`, because a stopped watcher must
/// be able to clear itself: a `running: true` that outlived its thread would
/// be exactly the misreport this whole change exists to remove.
///
/// The paired [`crate::scheduler::Liveness`] answers a narrower question than
/// this registration existing at all does (#270): the entry can still be
/// here — `scans`, `last_scan_at` and the other counters below are worth
/// reporting even after the thread is gone — while `Liveness::is_alive`
/// alone says whether that thread panicked out from under it.
static LIVE: std::sync::Mutex<
    Option<(
        std::sync::Arc<std::sync::Mutex<Watcher>>,
        crate::scheduler::Liveness,
    )>,
> = std::sync::Mutex::new(None);

/// Handle to a running scan loop. Dropping it does **not** stop the thread;
/// call [`WatcherHandle::stop`], which joins, so an in-flight scan cannot
/// still be writing while the caller tears the database down underneath it.
///
/// Same shape as [`crate::scheduler::SchedulerHandle`], deliberately: two
/// background loops in one process should not have two different lifecycles.
pub struct WatcherHandle {
    stop: std::sync::Arc<crate::scheduler::Stop>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl WatcherHandle {
    pub fn stop(mut self) {
        self.stop.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        // Cleared after the join, not before: until the thread has actually
        // finished, it is still running and the status surface should say so.
        *LIVE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// Start the folder-watch loop for the database `store` is attached to.
///
/// Returns `None` when there is nothing to run: no watch directories
/// configured (or none usable), or an in-memory database. The in-memory case
/// matters for the same reason it does for the scheduler — the loop's thread
/// lives only as long as its `Database`, so there is nothing a background
/// thread could outlive it on.
///
/// Conditional, unlike the scheduler: the watcher has an explicit enable
/// switch in `REMIND_ME_WATCH_DIRS`, and a watcher with no directories is not
/// a feature to run.
pub fn start_watcher_for(store: &Store<'_>) -> Option<WatcherHandle> {
    if store.is_read_only() {
        return None;
    }
    let watcher = Watcher::from_env()?;
    Some(start_watcher(watcher, store.secondary_source()?))
}

fn start_watcher(watcher: Watcher, source: SecondarySource) -> WatcherHandle {
    let interval = std::time::Duration::from_secs(watcher.interval().max(1));
    let shared = std::sync::Arc::new(std::sync::Mutex::new(watcher));
    let (liveness, liveness_guard) = crate::scheduler::Liveness::new();
    *LIVE.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((std::sync::Arc::clone(&shared), liveness));

    let stop = std::sync::Arc::new(crate::scheduler::Stop::new());
    let loop_stop = std::sync::Arc::clone(&stop);
    let loop_shared = std::sync::Arc::clone(&shared);

    let thread = std::thread::Builder::new()
        .name("folder-watcher".to_string())
        .spawn(move || {
            let _liveness_guard = liveness_guard;
            // Its own store over the shared engine tables, holding no lock
            // across a scan.
            let store = source.store();
            while !loop_stop.is_stopped() {
                {
                    // Scoped so the lock is released before the sleep — a
                    // status call must not block for a whole interval.
                    let mut guard = loop_shared.lock().unwrap_or_else(|e| e.into_inner());
                    let counts = guard.scan_once(&store);
                    if counts.ingested > 0 || counts.superseded > 0 {
                        eprintln!(
                            "folder watcher: ingested {}, superseded {}",
                            counts.ingested, counts.superseded
                        );
                    }
                }
                loop_stop.wait(interval);
            }
        })
        .expect("spawning the folder watcher thread");

    WatcherHandle {
        stop,
        thread: Some(thread),
    }
}

/// The running watcher's status, or `None` when no loop has ever been
/// registered in this process.
///
/// This is what makes `running` mean something. Before it, the status surface
/// built a *fresh* `Watcher::from_env()` and reported on an object that had
/// never scanned anything, so `scans` and the file counters were structurally
/// zero while `enabled: true` read like a working feature.
///
/// `running` itself reflects the paired [`crate::scheduler::Liveness`]
/// (#270), not the mere presence of this registration: a scan loop that
/// panicked mid-run still has a live entry here — its counters are worth
/// reporting — but its thread is gone, and `running` now says so instead of
/// unconditionally claiming the loop is still going.
pub fn live_status() -> Option<WatchStatus> {
    let live = LIVE.lock().unwrap_or_else(|e| e.into_inner());
    let (shared, liveness) = live.as_ref()?;
    let alive = liveness.is_alive();
    let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
    let mut status = guard.status();
    status.running = alive;
    Some(status)
}

#[cfg(test)]
mod claude_projects_tests {
    use super::*;

    #[test]
    fn transcripts_are_watched_only_when_switched_on_and_home_is_known() {
        let home = Some(PathBuf::from("/home/u"));
        assert_eq!(
            claude_projects_in(Some("1"), home.clone()),
            vec![PathBuf::from("/home/u/.claude/projects")]
        );
        assert!(claude_projects_in(None, home.clone()).is_empty());
        assert!(claude_projects_in(Some("0"), home).is_empty());
        assert!(claude_projects_in(Some("1"), None).is_empty());
    }
}
