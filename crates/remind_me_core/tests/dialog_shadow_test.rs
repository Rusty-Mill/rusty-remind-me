//! The dialog store write modes (#528, #1655; D82, D211): shadow by default,
//! where a failure never fails the capture; off by setting; primary, where the
//! store is written first and a failure fails the capture (D76).

#[path = "../src/test_env.rs"]
mod test_env;

use remind_me_core::capture::auto_capture;
use remind_me_core::db::dialogs::DialogStore;
use remind_me_core::db::sqlite::SqliteDialogs;
use remind_me_core::dialog_shadow::{failures, mode, Mode, ENV, MODE_ENV};
use remind_me_core::{AutoCaptureInput, Database};
use std::path::PathBuf;
use std::sync::Mutex;

/// The flag is process-global.
static ENV_LOCK: Mutex<()> = Mutex::new(());

fn input() -> AutoCaptureInput {
    AutoCaptureInput {
        conversation: "user: hi\nassistant: hello".into(),
        summary: "A greeting.".into(),
        title: String::new(),
        tags: vec![],
        category: "conversation".into(),
        metadata: serde_json::json!({}),
        project: None,
    }
}

fn fresh(name: &str) -> (PathBuf, Database) {
    let dir = std::env::temp_dir().join(format!("rrm_shadow_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Database::open(dir.join("remind_me.db")).unwrap();
    (dir, db)
}

/// Run `f` with the two settings as given (`None` unset), then unset both.
fn with_settings<T>(store: Option<&str>, shadow: Option<&str>, f: impl FnOnce() -> T) -> T {
    let set = |key: &str, value: Option<&str>| match value {
        Some(v) => test_env::set_var(key, v),
        None => test_env::remove_var(key),
    };
    set(MODE_ENV, store);
    set(ENV, shadow);
    let out = f();
    test_env::remove_var(MODE_ENV);
    test_env::remove_var(ENV);
    out
}

#[test]
fn the_mode_settings_read_as_documented() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    assert_eq!(with_settings(None, None, mode), Mode::Shadow, "the default");
    assert_eq!(with_settings(None, Some("1"), mode), Mode::Shadow);
    assert_eq!(with_settings(None, Some("0"), mode), Mode::Off);
    assert_eq!(
        with_settings(Some("primary"), Some("0"), mode),
        Mode::Primary,
        "new wins"
    );
    assert_eq!(
        with_settings(Some("off"), Some("1"), mode),
        Mode::Off,
        "new wins"
    );
    assert_eq!(
        with_settings(Some("primry"), None, mode),
        Mode::Shadow,
        "typo keeps memories the record"
    );
}

#[test]
fn shadow_by_default_appends_the_dialog() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("default");
    let made = with_settings(None, None, || auto_capture(&db.store(), &input()).unwrap());
    let dialogs = SqliteDialogs::open(&dir.join("remind_me.db.dialogs")).unwrap();
    assert_eq!(dialogs.for_capture(&made.capture_id).unwrap().len(), 1);
}

#[test]
fn off_touches_no_dialog_file() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for (store, shadow) in [(Some("off"), None), (None, Some("0"))] {
        let (dir, db) = fresh("off");
        with_settings(store, shadow, || {
            auto_capture(&db.store(), &input()).unwrap()
        });
        assert!(
            !dir.join("remind_me.db.dialogs").exists(),
            "{store:?} {shadow:?}"
        );
    }
}

#[test]
fn primary_writes_the_store_and_memories_and_checks_clean() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("primary");
    let (made, report) = with_settings(Some("primary"), None, || {
        let made = auto_capture(&db.store(), &input()).unwrap();
        let report = remind_me_core::dialog_reconcile::check(
            &db.store(),
            remind_me_core::dialog_reconcile::Depth::Full,
        )
        .unwrap()
        .unwrap();
        (made, report)
    });
    let dialogs = SqliteDialogs::open(&dir.join("remind_me.db.dialogs")).unwrap();
    let rows = dialogs.for_capture(&made.capture_id).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, made.dialog_id);
    assert_eq!(report.findings(), 0, "{report:?}");
    assert!(report.store_only.is_empty());
    assert_eq!(report.not_migrated, 0);
}

#[test]
fn primary_fails_the_capture_and_writes_nothing_when_the_store_fails() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("primary_fail");
    std::fs::write(dir.join("remind_me.db.dialogs"), b"in the way").unwrap();
    let before = failures();
    let made = with_settings(Some("primary"), None, || {
        auto_capture(&db.store(), &input())
    });
    assert!(made.is_err(), "fail-closed");
    assert_eq!(failures(), before, "an error, not a counted shadow failure");
    let rows = remind_me_core::db::memories::Memories::new(&db.store())
        .exportable(true, None, &[])
        .unwrap();
    assert!(rows.is_empty(), "no dialog and no summary: {rows:?}");
}

#[test]
fn a_store_row_with_no_memories_row_is_store_only_in_primary() {
    use remind_me_core::blobs::BlobStore;
    use remind_me_core::db::dialogs::{DialogLog, NewDialog};
    use remind_me_core::dialog_reconcile::{check, Depth};
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("store_only");
    let store_dir = dir.join("remind_me.db.dialogs");
    // A capture that crashed after its store write: the row is the store's alone.
    let mut log = DialogLog::new(
        SqliteDialogs::open(&store_dir).unwrap(),
        BlobStore::new(store_dir.join("blobs")),
    );
    let now = chrono::Utc::now().to_rfc3339();
    for (id, at) in [
        ("mem_young", now.as_str()),
        ("mem_old", "2026-01-01T00:00:00Z"),
    ] {
        log.record(&NewDialog {
            id,
            capture_id: "cap_1",
            session_id: None,
            project: None,
            created_at: at,
            body: "user: hi",
        })
        .unwrap();
    }
    drop(log);
    let primary = with_settings(Some("primary"), None, || check(&db.store(), Depth::Quick))
        .unwrap()
        .unwrap();
    assert!(primary.no_memory.is_empty());
    assert_eq!(primary.store_only.len(), 2);
    assert_eq!(primary.store_only_stale, ["mem_old"]);
    assert_eq!(primary.findings(), 1, "only the one past the grace");
    let shadow = with_settings(Some("shadow"), None, || check(&db.store(), Depth::Quick))
        .unwrap()
        .unwrap();
    assert_eq!(
        shadow.no_memory.len(),
        2,
        "memories is the record in shadow"
    );
    assert!(shadow.store_only.is_empty());
}

#[test]
fn a_retried_capture_covers_the_orphan_its_crash_left() {
    use remind_me_core::blobs::BlobStore;
    use remind_me_core::db::dialogs::{DialogLog, NewDialog};
    use remind_me_core::dialog_reconcile::{check, Depth};
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("covered");
    let store_dir = dir.join("remind_me.db.dialogs");
    let conversation = input().conversation;
    // The crashed first try: its store row has no memories row, and is old.
    let mut log = DialogLog::new(
        SqliteDialogs::open(&store_dir).unwrap(),
        BlobStore::new(store_dir.join("blobs")),
    );
    log.record(&NewDialog {
        id: "mem_crashed",
        capture_id: "cap_crashed",
        session_id: None,
        project: None,
        created_at: "2026-01-01T00:00:00Z",
        body: &conversation,
    })
    .unwrap();
    drop(log);
    let before = with_settings(Some("primary"), None, || check(&db.store(), Depth::Quick))
        .unwrap()
        .unwrap();
    assert_eq!(before.store_only_stale, ["mem_crashed"]);
    // The retry mints new ids and writes the same text again.
    let retry = with_settings(Some("primary"), None, || {
        auto_capture(&db.store(), &input())
    })
    .unwrap();
    assert_ne!(retry.dialog_id, "mem_crashed");
    let after = with_settings(Some("primary"), None, || check(&db.store(), Depth::Quick))
        .unwrap()
        .unwrap();
    assert_eq!(
        after.store_only,
        ["mem_crashed"],
        "never adopted or deleted"
    );
    assert_eq!(after.store_only_covered, ["mem_crashed"]);
    assert_eq!(after.findings(), 0, "{after:?}");
}

#[test]
fn on_appends_the_dialog_keyed_by_its_memory_id() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    test_env::set_var(ENV, "1");
    let (dir, db) = fresh("on");
    let made = auto_capture(&db.store(), &input()).unwrap();
    test_env::remove_var(ENV);
    let dialogs = SqliteDialogs::open(&dir.join("remind_me.db.dialogs")).unwrap();
    assert_eq!(dialogs.count().unwrap(), 1);
    let rows = dialogs.for_capture(&made.capture_id).unwrap();
    assert_eq!(rows[0].id, made.dialog_id);
}

#[test]
fn a_failing_store_leaves_the_capture_intact_and_is_counted() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    test_env::set_var(ENV, "1");
    let (dir, db) = fresh("fail");
    std::fs::write(dir.join("remind_me.db.dialogs"), b"in the way").unwrap();
    let before = failures();
    let made = auto_capture(&db.store(), &input()).unwrap();
    test_env::remove_var(ENV);
    assert_eq!(failures(), before + 1);
    assert!(!made.dialog_id.is_empty());
}

#[test]
fn two_databases_in_one_directory_keep_separate_shadow_stores() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    test_env::set_var(ENV, "1");
    let (dir, a) = fresh("two");
    let b = Database::open(dir.join("other.db")).unwrap();
    let made_a = auto_capture(&a.store(), &input()).unwrap();
    let made_b = auto_capture(&b.store(), &input()).unwrap();
    test_env::remove_var(ENV);
    let in_a = SqliteDialogs::open(&dir.join("remind_me.db.dialogs")).unwrap();
    let in_b = SqliteDialogs::open(&dir.join("other.db.dialogs")).unwrap();
    assert_eq!(in_a.for_capture(&made_a.capture_id).unwrap().len(), 1);
    assert!(in_a.for_capture(&made_b.capture_id).unwrap().is_empty());
    assert_eq!(in_b.for_capture(&made_b.capture_id).unwrap().len(), 1);
    assert!(in_b.for_capture(&made_a.capture_id).unwrap().is_empty());
}

fn transcript(session: &str, turns: &[&str]) -> String {
    turns
        .iter()
        .enumerate()
        .map(|(i, text)| {
            let role = if i % 2 == 0 { "user" } else { "assistant" };
            format!(
                "{}\n",
                serde_json::json!({"type": role, "sessionId": session,
                    "message": {"role": role, "content": text}})
            )
        })
        .collect()
}

#[test]
fn a_first_capture_and_its_continuation_land_together_redacted() {
    use remind_me_core::transcript::{capture_transcript, TranscriptRequest};
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    test_env::set_var(ENV, "1");
    let (dir, db) = fresh("cont");
    let secret = format!("ghp_{}", "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6q7R8");
    let request = TranscriptRequest {
        session_id: "s1",
        cwd: None,
        reason: None,
        context: None,
    };
    let first = transcript("s1", &["hello", "hi there"]);
    capture_transcript(&db.store(), &first, &request).unwrap();
    let grown = transcript(
        "s1",
        &[
            "hello",
            "hi there",
            &format!("my token is {secret}"),
            "noted",
        ],
    );
    capture_transcript(&db.store(), &grown, &request).unwrap();
    test_env::remove_var(ENV);

    let dialogs = SqliteDialogs::open(&dir.join("remind_me.db.dialogs")).unwrap();
    assert_eq!(
        dialogs.count().unwrap(),
        2,
        "first row and one continuation"
    );
    let blobs =
        remind_me_core::blobs::BlobStore::new(dir.join("remind_me.db.dialogs").join("blobs"));
    let mut seen = String::new();
    for id in all_ids(&db) {
        let rec = dialogs.get(&id).unwrap().unwrap();
        seen.push_str(&String::from_utf8(blobs.get(&rec.body_hash).unwrap().unwrap()).unwrap());
    }
    assert!(
        !seen.contains(&secret),
        "the secret never reaches the shadow store"
    );
    assert!(seen.contains("REDACTED"));
}

/// Ids of the dialog rows the engine holds for session `s1`.
fn all_ids(db: &Database) -> Vec<String> {
    remind_me_core::episodes::session_memories(&db.store(), "s1")
        .unwrap()
        .into_iter()
        .filter(|m| m.category == remind_me_core::DIALOG_CATEGORY)
        .map(|m| m.id)
        .collect()
}

#[test]
fn a_summary_whose_category_is_dialog_is_not_shadowed_only_the_transcript() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    test_env::set_var(ENV, "1");
    let (dir, db) = fresh("role");
    let mut odd = input();
    odd.category = "dialog".into();
    let made = auto_capture(&db.store(), &odd).unwrap();
    test_env::remove_var(ENV);
    let dialogs = SqliteDialogs::open(&dir.join("remind_me.db.dialogs")).unwrap();
    let rows = dialogs.for_capture(&made.capture_id).unwrap();
    assert_eq!(rows.len(), 1, "the summary is not a transcript");
    assert_eq!(rows[0].id, made.dialog_id);
}

#[test]
fn a_committed_row_that_cannot_be_read_back_is_counted_not_dropped() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    test_env::set_var(ENV, "1");
    let (dir, db) = fresh("lookup");
    let before = failures();
    remind_me_core::dialog_shadow::record_committed(&db.store(), "mem_missing");
    test_env::remove_var(ENV);
    assert_eq!(failures(), before + 1);
    assert!(!dir.join("remind_me.db.dialogs").exists());
    // Off: no lookup, no count.
    let before = failures();
    with_settings(Some("off"), None, || {
        remind_me_core::dialog_shadow::record_committed(&db.store(), "mem_missing");
    });
    assert_eq!(failures(), before);
}

#[test]
fn primary_writes_a_continuation_to_the_store_first_and_checks_clean() {
    use remind_me_core::dialog_reconcile::{check, Depth};
    use remind_me_core::transcript::{capture_transcript, TranscriptRequest};
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("primary_cont");
    let request = TranscriptRequest {
        session_id: "s1",
        cwd: None,
        reason: None,
        context: None,
    };
    let report = with_settings(Some("primary"), None, || {
        capture_transcript(
            &db.store(),
            &transcript("s1", &["hello", "hi there"]),
            &request,
        )
        .unwrap();
        let grown = transcript("s1", &["hello", "hi there", "more", "noted"]);
        capture_transcript(&db.store(), &grown, &request).unwrap();
        check(&db.store(), Depth::Full).unwrap().unwrap()
    });
    let dialogs = SqliteDialogs::open(&dir.join("remind_me.db.dialogs")).unwrap();
    assert_eq!(
        dialogs.count().unwrap(),
        2,
        "first row and one continuation"
    );
    for id in all_ids(&db) {
        assert!(dialogs.get(&id).unwrap().is_some(), "{id} in the store");
    }
    assert_eq!(report.findings(), 0, "{report:?}");
}

#[test]
fn primary_refuses_a_continuation_the_store_does_not_take() {
    use remind_me_core::transcript::{capture_transcript, TranscriptRequest};
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("primary_cont_fail");
    let request = TranscriptRequest {
        session_id: "s1",
        cwd: None,
        reason: None,
        context: None,
    };
    with_settings(Some("primary"), None, || {
        capture_transcript(
            &db.store(),
            &transcript("s1", &["hello", "hi there"]),
            &request,
        )
        .unwrap();
    });
    // The store becomes unwritable: its file is replaced by a directory.
    let file = dir.join("remind_me.db.dialogs").join("dialogs.sqlite3");
    std::fs::remove_file(&file).unwrap();
    let _ = std::fs::remove_file(file.with_extension("sqlite3-wal"));
    let _ = std::fs::remove_file(file.with_extension("sqlite3-shm"));
    std::fs::create_dir(&file).unwrap();
    let grown = transcript("s1", &["hello", "hi there", "more", "noted"]);
    let result = with_settings(Some("primary"), None, || {
        capture_transcript(&db.store(), &grown, &request)
    });
    assert!(result.is_err(), "fail-closed");
    assert_eq!(all_ids(&db).len(), 1, "no continuation row in memories");
}
