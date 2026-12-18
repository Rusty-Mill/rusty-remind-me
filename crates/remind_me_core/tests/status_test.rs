//! Coverage for `remind_me_server_status`.

#![cfg(feature = "engine")]

#[path = "../src/test_env.rs"]
mod test_env;

use remind_me_core::backup::create_backup;
use remind_me_core::db::queries;
use remind_me_core::db::Store;
use remind_me_core::db::SCHEMA_VERSION;
use remind_me_core::embedder::EMBEDDING_BACKEND_ENV;
use remind_me_core::status::{server_status, SubsystemStatus};
use remind_me_core::testing;
use remind_me_core::{Database, MemoryAddInput};
use std::sync::Mutex;

/// Held by every test in this file that reads `report.embeddings`: that
/// field now reflects `REMIND_ME_EMBEDDING_BACKEND`, a process-global env
/// var, so a test asserting the unset (default) case must not race a test
/// that sets it to `"ollama"` — same convention as the other env tests'
/// `ENV_LOCK`.
static ENV_LOCK: Mutex<()> = Mutex::new(());

fn add(store: &Store<'_>, content: &str) {
    queries::add_memory(
        store,
        MemoryAddInput {
            sensitive: false,
            content: content.to_string(),
            category: "general".into(),
            tags: vec![],
            source: "manual".into(),
            metadata: serde_json::json!({}),
            subject: None,
            predicate: None,
            object: None,
            entities: vec![],
            ..Default::default()
        },
    )
    .unwrap();
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rrm_status_{}_{}", name, std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn is_missing(status: &SubsystemStatus) -> bool {
    matches!(status, SubsystemStatus::NotImplemented { .. })
}

#[test]
fn a_fresh_store_reports_a_current_schema() {
    let db = Database::open_in_memory().unwrap();

    let report = server_status(&db.store()).unwrap();

    assert_eq!(report.schema_version, SCHEMA_VERSION);
    assert_eq!(report.expected_schema_version, SCHEMA_VERSION);
    assert!(report.schema_current);
    assert_eq!(report.memory_count, 0);
}

/// #270: `scheduler.running` must say `false` when no loop has been started
/// for this process, not merely omit the field or default to `true`.
/// `background_loop_liveness_test.rs` covers the loop actually running;
/// this is the shape `server_status` reports it in.
#[test]
fn a_fresh_process_reports_the_scheduler_as_not_running() {
    let db = Database::open_in_memory().unwrap();

    let report = server_status(&db.store()).unwrap();

    assert!(!report.scheduler.running);
    assert!(report.scheduler.poll_interval_seconds > 0);
}

#[test]
fn deleted_memories_are_not_counted() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    add(&store, "kept");
    add(&store, "going");
    let doomed = testing::memory_ids(&store)
        .unwrap()
        .into_iter()
        .find(|id| {
            testing::memory_text(&store, id, "content")
                .unwrap()
                .as_deref()
                == Some("going")
        })
        .unwrap();
    queries::delete_memory(&store, &doomed).unwrap();

    assert_eq!(server_status(&store).unwrap().memory_count, 1);
}

#[test]
fn an_in_memory_database_has_no_path_or_backup_directory() {
    let db = Database::open_in_memory().unwrap();

    let report = server_status(&db.store()).unwrap();

    assert!(report.database_path.is_none());
    assert!(report.database_exists, "it exists, it just has no file");
    assert!(report.database_bytes.is_none());
    // Absent rather than empty: there is no directory to hold backups.
    assert!(report.backup_dir.is_none());
    assert_eq!(report.backup_count, 0);
}

#[test]
fn an_on_disk_database_reports_its_path_and_size() {
    let dir = scratch("ondisk");
    let path = dir.join("memories.db");
    let db = Database::open_engine(&path).unwrap();
    let store = db.store();
    add(&store, "a memory");

    let report = server_status(&store).unwrap();

    assert_eq!(
        report.database_path.as_deref(),
        Some(
            remind_me_core::db::engine_dir(&path)
                .display()
                .to_string()
                .as_str()
        ),
        "the live store is the engine directory, not the legacy file"
    );
    assert!(report.database_exists);
    assert!(!report.legacy_db_present);
    assert!(report.database_bytes.unwrap() > 0);
    assert!(report.backup_dir.is_some());

    // `store` holds the database's lock -- dropping it only releases that.
    // The engine tables (and their open handles under `path`) live inside
    // `db` itself, so `db` has to go too before Windows will allow deleting
    // the directory that holds them.
    drop(store);
    drop(db);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn backups_are_inventoried_newest_first() {
    let dir = scratch("backups");
    let path = dir.join("memories.db");
    let db = Database::open_engine(&path).unwrap();
    let store = db.store();
    add(&store, "a memory");

    assert_eq!(server_status(&store).unwrap().backup_count, 0);
    create_backup(&store, "first").unwrap();
    create_backup(&store, "second").unwrap();

    let report = server_status(&store).unwrap();
    assert_eq!(report.backup_count, 2);
    let latest = report.latest_backup.unwrap();
    assert!(
        latest.filename.contains("second"),
        "newest first, got {}",
        latest.filename
    );

    // See the matching comment in `an_on_disk_database_reports_its_path_and_size`.
    drop(store);
    drop(db);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn absent_subsystems_are_named_with_a_reason() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    crate::test_env::remove_var(EMBEDDING_BACKEND_ENV);
    let db = Database::open_in_memory().unwrap();

    let report = server_status(&db.store()).unwrap();

    assert!(matches!(report.mcp, SubsystemStatus::Active));
    // `dashboard` is genuinely cross-process (a separate `rusty-remind-me
    // api` process) -- `server_status` alone can never answer for it, which
    // is why it stays reported as not-implemented with a reason here (the MCP
    // dispatch layer overrides it with live state; see `remind_me_mcp`'s
    // `remind_me_server_status` arm and `crates/remind_me_mcp/tests`).
    assert!(is_missing(&report.dashboard));
    if let SubsystemStatus::NotImplemented { reason } = &report.dashboard {
        assert!(!reason.is_empty(), "a reason must say something");
    }
    // `embeddings`, unlike that, is config read the same way in every
    // process -- with no backend configured, `server_status` itself already
    // reports it accurately, no override needed to prove this case.
    assert!(is_missing(&report.embeddings));
}

#[test]
fn embeddings_status_is_active_when_a_backend_is_configured() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    crate::test_env::set_var(EMBEDDING_BACKEND_ENV, "ollama");
    let db = Database::open_in_memory().unwrap();

    let report = server_status(&db.store()).unwrap();

    crate::test_env::remove_var(EMBEDDING_BACKEND_ENV);
    assert!(
        matches!(report.embeddings, SubsystemStatus::Active),
        "expected Active, got {:?}",
        report.embeddings
    );
}

#[test]
fn embeddings_status_is_not_implemented_without_a_configured_backend() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    crate::test_env::remove_var(EMBEDDING_BACKEND_ENV);
    let db = Database::open_in_memory().unwrap();

    let report = server_status(&db.store()).unwrap();

    assert!(is_missing(&report.embeddings));
    if let SubsystemStatus::NotImplemented { reason } = &report.embeddings {
        assert!(reason.contains(EMBEDDING_BACKEND_ENV));
    }
}

#[test]
fn the_report_serialises_with_the_subsystem_state_tagged() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    crate::test_env::remove_var(EMBEDDING_BACKEND_ENV);
    let db = Database::open_in_memory().unwrap();

    let report = server_status(&db.store()).unwrap();
    let json = serde_json::to_value(&report).unwrap();

    assert_eq!(json["mcp"]["state"], "active");
    assert_eq!(json["embeddings"]["state"], "not_implemented");
    assert!(json["embeddings"]["reason"].is_string());
    // The watcher exists now, so it reports its own state rather than being
    // listed as an absent subsystem.
    assert_eq!(json["watcher"]["enabled"], false);
    assert!(json["watcher"]["hint"].is_string());
    assert_eq!(json["schema_current"], true);
}

#[test]
fn the_report_names_the_build_that_produced_it() {
    // Gap T10, issue #104. A stale install after a failed self-update explains
    // more odd behaviour than anything else this report covers, and it is the
    // one fact a calling session has no other way to observe — so the value has
    // to be the real compiled-in version, not a placeholder that would make a
    // stale build look current.
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::open_in_memory().unwrap();

    let report = server_status(&db.store()).unwrap();

    assert_eq!(report.version, env!("CARGO_PKG_VERSION"));
    assert!(
        !report.version.is_empty(),
        "an empty version reads as 'no information' rather than 'up to date'"
    );

    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));
}

#[test]
fn a_legacy_file_beside_the_engine_directory_is_flagged() {
    let dir = scratch("legacy");
    let path = dir.join("memories.db");
    let db = Database::open_engine(&path).unwrap();
    let store = db.store();
    add(&store, "a memory");
    // Opened and copied once, then left behind: the stale SQLite file.
    std::fs::write(&path, b"stale").unwrap();

    let report = server_status(&store).unwrap();

    assert!(report.database_exists);
    assert!(report.legacy_db_present);
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["legacy_db_present"], true);
    drop(store);
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}
