//! Operational status: is this working, and where is the data.
//!
//! # Reporting absence honestly
//!
//! `dashboard` is a subsystem this crate genuinely cannot answer for on its
//! own: the dashboard is a wholly separate `rusty-remind-me api` process this
//! crate has no handle to. It is reported here as
//! [`SubsystemStatus::NotImplemented`] carrying a reason, and overridden with
//! live state at the MCP dispatch layer (`remind_me_mcp`'s
//! `remind_me_server_status` arm), the same pattern `webhook`/`remote`
//! already use. A caller can tell "this crate can't see a
//! dashboard from here" apart from "the dashboard is down", which a bare
//! boolean cannot express.
//!
//! `embeddings` is different: the embedding backend's configuration
//! ([`crate::embedder::configured_embedder`]) is read from environment
//! variables the same way in every process, so this module can and does
//! answer it directly — see below.
//!
//! # No network
//!
//! Nothing in `server_status` itself makes a network call. `embeddings`
//! reflects configuration only ([`crate::embedder::configured_embedder`]),
//! naming a missing setting when a backend is chosen without one; it
//! does not prove the configured backend is actually reachable, which needs
//! a network probe ([`crate::embedder::available_embedder`]) the reference
//! itself flags as a performance concern. The MCP dispatch layer calls
//! [`crate::embedder::embedding_status`] to add that live "and reachable"
//! check on top, same as it does for `dashboard`. A status tool that hangs
//! is worse than one that omits a field.

use crate::backup::{backup_dir, list_backups, BackupInfo};
use crate::db::stats::StoreStats;
use crate::db::Result;
use crate::db::Store;
use crate::db::SCHEMA_VERSION;
use crate::embedder::ConfiguredEmbedder;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// How a subsystem stands.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SubsystemStatus {
    Active,
    /// Present in `remind_me`, not built here yet. `reason` says so, so this
    /// is distinguishable from a subsystem that exists and is merely stopped.
    NotImplemented {
        reason: String,
    },
}

impl SubsystemStatus {
    fn missing(reason: &str) -> Self {
        Self::NotImplemented {
            reason: reason.to_string(),
        }
    }
}

/// A snapshot of where the data lives and what is running.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerStatus {
    /// The build actually serving this request.
    ///
    /// Deliberately first: a stale install after a failed self-update explains
    /// more odd behaviour than anything else in this report, and it is the one
    /// fact a session otherwise has no way to observe — the reference makes the
    /// same argument for putting it on the first line of its own status output.
    pub version: String,
    /// The git commit that build came from, or `unknown`.
    pub commit: String,
    /// The live store: the engine directory (`memory.engine`). `None` for an
    /// in-memory database.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub database_path: Option<String>,
    /// Whether `database_path` exists.
    pub database_exists: bool,
    /// A legacy SQLite file (`memory.db`) still sits beside the engine
    /// directory. It is never opened again and can be archived.
    #[serde(skip_serializing_if = "std::ops::Not::not", default)]
    pub legacy_db_present: bool,
    pub database_bytes: Option<u64>,
    /// The schema version the store's records mirror (see
    /// `db::stats::StorageInfo::schema_version`).
    pub schema_version: i32,
    /// What this build's generated schema corresponds to.
    pub expected_schema_version: i32,
    /// False when the two disagree — which is what makes a database
    /// unreadable to `remind_me`, so it is worth surfacing rather than
    /// inferring.
    pub schema_current: bool,
    pub memory_count: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_dir: Option<String>,
    pub backup_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_backup: Option<BackupInfo>,
    pub mcp: SubsystemStatus,
    pub dashboard: SubsystemStatus,
    pub embeddings: SubsystemStatus,
    /// Reported by the watcher itself now that one exists, rather than as an
    /// absent subsystem.
    pub watcher: crate::watcher::WatchStatus,
    /// Whether the reminder-delivery loop's thread is actually running, and
    /// at what interval. Unlike `watcher`, always answered directly rather
    /// than falling back to a config-only guess: the scheduler has no
    /// "configured or not" state to fall back through, only "running" or not
    /// (#270).
    pub scheduler: crate::scheduler::SchedulerStatus,
    /// Whether a stuck tool call would announce itself, and how many calls are
    /// in flight right now. Process-wide state, not database state — the
    /// reference reports it from the same tool for the same reason.
    pub watchdog: crate::watchdog::WatchdogStatus,
    /// Whether a session-ladder run is due, and if not, what it waits on
    /// (Mill Board #1554, D104). Only a flag: a person starts the run.
    pub refine: crate::refine::RefineStatus,
    /// The client registry (ADR-0028 §1): its state, and how many writes
    /// this process stamped `unknown`.
    pub clients: crate::clients::ClientsStatus,
    /// The writer trust weights in force and where they came from
    /// (`trust.json`, card #1442).
    pub trust: crate::trust::TrustStatus,
    /// Mill Board's project list (ADR-0043): off, unusable, or ready with
    /// when it was fetched and whether it is stale.
    pub board_projects: serde_json::Value,
}

/// Collect the status snapshot.
///
/// Reports only what this crate actually has. Subsystems it lacks are named
/// with a reason rather than reported as stopped — shipping a field that reads
/// "not running" for something that was never built is the hollow-stub failure
/// mode, and it makes a real outage indistinguishable from an absent feature.
pub fn server_status(store: &Store<'_>) -> Result<ServerStatus> {
    let stats = StoreStats::new(store);
    let info = stats.storage_info()?;
    // The configured path is the old SQLite file; the live store is the
    // engine directory beside it. Report the directory, so the path and
    // `database_exists` describe the same thing. In memory: it exists, it
    // just has no directory.
    let configured: Option<PathBuf> = info.path;
    let database_path: Option<PathBuf> = configured.as_deref().map(|p| info.kind.dir(p));
    let database_exists = database_path.as_ref().map(|p| p.is_dir()).unwrap_or(true);
    let legacy_db_present = database_exists && configured.as_ref().is_some_and(|p| p.is_file());
    let database_bytes = database_path
        .as_ref()
        .map(|_| u64::try_from(info.size_bytes).unwrap_or(0));

    let schema_version = info.schema_version;
    let memory_count = stats.live_memories()?;

    // An in-memory database has no directory to hold backups, so this is
    // absent rather than empty.
    let dir = backup_dir(store).ok();
    let backups = dir
        .as_ref()
        .and_then(|d| list_backups(d).ok())
        .unwrap_or_default();

    Ok(ServerStatus {
        version: crate::updater::INSTALLED_VERSION.to_string(),
        commit: crate::updater::BUILD_COMMIT.to_string(),
        database_path: database_path.map(|p| p.display().to_string()),
        database_exists,
        legacy_db_present,
        database_bytes,
        schema_version,
        expected_schema_version: SCHEMA_VERSION,
        schema_current: schema_version == SCHEMA_VERSION,
        memory_count,
        backup_dir: dir.map(|d| d.display().to_string()),
        backup_count: backups.len(),
        latest_backup: backups.into_iter().next(),
        mcp: SubsystemStatus::Active,
        dashboard: SubsystemStatus::missing(
            "dashboard liveness needs a cross-process PID-file check; see remind_me_mcp's \
             remind_me_server_status override",
        ),
        embeddings: match crate::embedder::configured_embedder() {
            ConfiguredEmbedder::Ready(_) => SubsystemStatus::Active,
            ConfiguredEmbedder::Unusable { reason } => SubsystemStatus::NotImplemented { reason },
            ConfiguredEmbedder::Off => SubsystemStatus::missing(
                "no embedding backend configured; set REMIND_ME_EMBEDDING_BACKEND=ollama to \
                 enable semantic search",
            ),
        },
        // Same precedence as the tool surface: a running loop knows more than
        // a freshly-built one, which has never scanned anything (#203).
        watcher: crate::watcher::live_status()
            .or_else(|| crate::watcher::Watcher::from_env().map(|w| w.status()))
            .unwrap_or_else(crate::watcher::disabled_status),
        scheduler: crate::scheduler::live_status(),
        watchdog: crate::watchdog::status(),
        refine: crate::refine::status(store, chrono::Utc::now()),
        clients: crate::clients::status(),
        trust: crate::trust::status(),
        board_projects: crate::board_projects::status(store),
    })
}
