//! #1650, D172, D175: a dated dialog listing (no query, bounded window,
//! category dialog) lists only dialogs the dialog store holds in the window,
//! and `memories` stays the authority on what a caller may see. `since` is
//! inclusive, `until` exclusive; a missing store is an error, not a fall back.

#[path = "../src/test_env.rs"]
mod test_env;

use chrono::{DateTime, Utc};
use remind_me_core::blobs::BlobStore;
use remind_me_core::capture::auto_capture;
use remind_me_core::db::dialogs::{dir_beside, DialogLog, NewDialog};
use remind_me_core::db::queries;
use remind_me_core::db::sqlite::SqliteDialogs;
use remind_me_core::db::Store;
use remind_me_core::dialog_shadow::ENV;
use remind_me_core::retrieval::Deadline;
use remind_me_core::testing;
use remind_me_core::time_window::{RawTimeWindow, TimeWindow};
use remind_me_core::{AutoCaptureInput, Database, MemorySearchInput};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const T1: &str = "2026-11-01T00:00:00+00:00";
const T2: &str = "2026-11-02T00:00:00+00:00";
const T3: &str = "2026-11-03T00:00:00+00:00";

/// The shadow flag is process-global.
static LOCK: Mutex<()> = Mutex::new(());

fn fresh() -> (PathBuf, Database) {
    let dir = std::env::temp_dir().join(format!("rrm_listing_{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = Database::open(dir.join("remind_me.db")).unwrap();
    (dir, db)
}

/// A dialog in `memories` only, created at `at`. Its id.
fn memory_row(db: &Database, text: &str, at: &str) -> String {
    test_env::set_var(ENV, "0");
    let input = AutoCaptureInput {
        conversation: format!("user: {text}\nassistant: noted"),
        summary: format!("About {text}."),
        title: String::new(),
        tags: vec![],
        category: "conversation".into(),
        metadata: serde_json::json!({}),
        project: None,
    };
    let store = db.store();
    let id = auto_capture(&store, &input).unwrap().dialog_id;
    testing::set_memory_column(&store, &id, "created_at", at.to_string()).unwrap();
    id
}

/// The same dialog in the dialog store beside `dir`'s database.
fn store_row(dir: &Path, id: &str, session: Option<&str>, project: Option<&str>, at: &str) {
    let store = dir_beside(&dir.join("remind_me.db")).unwrap();
    let mut log = DialogLog::new(
        SqliteDialogs::open(&store).unwrap(),
        BlobStore::new(store.join("blobs")),
    );
    log.record(&NewDialog {
        id,
        capture_id: &format!("cap_{id}"),
        session_id: session,
        project,
        created_at: at,
        body: "body",
    })
    .unwrap();
}

fn window(since: Option<&str>, until: Option<&str>) -> TimeWindow {
    let raw = RawTimeWindow {
        since: since.map(str::to_string),
        until: until.map(str::to_string),
        time_field: None,
    };
    TimeWindow::resolve(
        &raw,
        "2026-12-01T00:00:00Z".parse::<DateTime<Utc>>().unwrap(),
    )
    .unwrap()
}

fn input(window: TimeWindow) -> MemorySearchInput {
    MemorySearchInput {
        query: String::new(),
        limit: 50,
        token_budget: 100_000,
        include_dormant: true,
        category: Some("dialog".into()),
        window,
        ..Default::default()
    }
}

fn ids(store: &Store<'_>, input: &MemorySearchInput) -> Vec<String> {
    queries::search_memories(store, input)
        .unwrap()
        .into_iter()
        .map(|r| r.memory.id)
        .collect()
}

/// Three dialogs at T1..T3, in `memories` and in the store. Their ids.
fn seeded() -> (PathBuf, Database, [String; 3]) {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh();
    let ids = [("one", T1), ("two", T2), ("three", T3)].map(|(text, at)| {
        let id = memory_row(&db, text, at);
        store_row(&dir, &id, None, None, at);
        id
    });
    (dir, db, ids)
}

#[test]
fn a_missing_store_is_reported_not_replaced_by_memories() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, db) = fresh();
    memory_row(&db, "one", T1);
    let err = queries::search_memories(&db.store(), &input(window(Some(T1), None))).unwrap_err();
    assert!(err.to_string().contains("dialog store is missing"), "{err}");
}

#[test]
fn an_empty_store_lists_nothing_even_when_memories_has_dialogs() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh();
    memory_row(&db, "one", T1);
    SqliteDialogs::open(&dir_beside(&dir.join("remind_me.db")).unwrap()).unwrap();
    assert!(ids(&db.store(), &input(window(Some(T1), None))).is_empty());
}

#[test]
fn the_window_is_listed_newest_first_with_capture_id_source_and_time() {
    let (_dir, db, [one, two, three]) = seeded();
    let found = queries::search_memories(&db.store(), &input(window(Some(T1), None))).unwrap();
    let got: Vec<_> = found.iter().map(|r| r.memory.id.clone()).collect();
    assert_eq!(got, [three, two, one]);
    let top = &found[0].memory;
    assert!(top.capture_id.is_some() && !top.source.is_empty());
    assert_eq!(top.created_at, T3);
}

#[test]
fn a_range_with_no_dialogs_is_empty() {
    let (_dir, db, _) = seeded();
    let range = window(Some("2026-11-10T00:00:00Z"), Some("2026-11-11T00:00:00Z"));
    assert!(ids(&db.store(), &input(range)).is_empty());
}

#[test]
fn since_is_inclusive_and_until_is_exclusive() {
    let (_dir, db, [one, two, three]) = seeded();
    let store = db.store();
    assert_eq!(
        ids(&store, &input(window(Some(T2), Some(T3)))),
        std::slice::from_ref(&two)
    );
    assert_eq!(ids(&store, &input(window(Some(T2), None))), [three, two]);
    assert_eq!(ids(&store, &input(window(None, Some(T2)))), [one]);
}

#[test]
fn a_dialog_the_store_lacks_or_memories_lacks_is_not_listed() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh();
    let both = memory_row(&db, "both", T2);
    store_row(&dir, &both, None, None, T2);
    memory_row(&db, "memories only", T3);
    store_row(&dir, "orphan", None, None, T1);
    assert_eq!(ids(&db.store(), &input(window(Some(T1), None))), [both]);
}

#[test]
fn a_sensitive_dialog_stays_hidden_unless_asked_for() {
    let (_dir, db, [one, two, three]) = seeded();
    let store = db.store();
    testing::set_memory_column(&store, &two, "sensitive", 1).unwrap();
    let mut open = input(window(Some(T1), None));
    assert_eq!(ids(&store, &open), [three.clone(), one.clone()]);
    open.include_sensitive = true;
    assert_eq!(ids(&store, &open), [three, two, one]);
}

#[test]
fn project_session_and_limit_narrow_the_listing() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh();
    let a = memory_row(&db, "a", T1);
    let b = memory_row(&db, "b", T2);
    let store = db.store();
    for (id, at, session, project) in [(&a, T1, "s1", "alpha"), (&b, T2, "s2", "beta")] {
        testing::set_memory_column(&store, id, "project", project.to_string()).unwrap();
        testing::set_memory_column(&store, id, "session_id", session.to_string()).unwrap();
        store_row(&dir, id, Some(session), Some(project), at);
    }
    let mut by_project = input(window(Some(T1), None));
    by_project.scope.project = Some("alpha".into());
    assert_eq!(ids(&store, &by_project), std::slice::from_ref(&a));
    let mut mixed_case = input(window(Some(T1), None));
    mixed_case.scope.project = Some("ALPHA".into());
    assert_eq!(ids(&store, &mixed_case), std::slice::from_ref(&a));
    let mut by_session = input(window(Some(T1), None));
    by_session.scope.session_id = Some("s2".into());
    assert_eq!(ids(&store, &by_session), std::slice::from_ref(&b));
    let mut limited = input(window(Some(T1), None));
    limited.limit = 1;
    assert_eq!(ids(&store, &limited), [b]);
}

#[test]
fn a_scan_past_the_deadline_is_an_error() {
    let (_dir, db, _) = seeded();
    let err = queries::search_memories_deadlined(
        &db.store(),
        &input(window(Some(T1), None)),
        None,
        Deadline::already_passed(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("deadline"), "{err}");
}

#[test]
fn a_locked_store_waits_no_longer_than_the_deadline() {
    let (dir, db, _) = seeded();
    // Hold the store's lock the way a second owner would: exclusive locking
    // in WAL mode refuses every other connection.
    let file = dir_beside(&dir.join("remind_me.db"))
        .unwrap()
        .join("dialogs.sqlite3");
    let holder = rusqlite::Connection::open(&file).unwrap();
    holder
        .execute_batch("PRAGMA locking_mode = EXCLUSIVE; BEGIN EXCLUSIVE; COMMIT;")
        .unwrap();
    let started = std::time::Instant::now();
    let err = queries::search_memories_deadlined(
        &db.store(),
        &input(window(Some(T1), None)),
        None,
        Deadline::starting_now(Some(std::time::Duration::from_millis(200))),
    )
    .unwrap_err();
    assert!(
        started.elapsed() < std::time::Duration::from_secs(3),
        "waited past the deadline"
    );
    // SQLite may refuse at once or after the capped wait, depending on the
    // platform: either way the search fails, and fails within the budget.
    let msg = err.to_string();
    assert!(msg.contains("deadline") || msg.contains("locked"), "{msg}");
}

#[test]
fn a_search_the_store_cannot_bound_keeps_the_memories_path() {
    // Tags are not in the store, so a tagged listing reads `memories`: no
    // dialog store is needed and nothing is reported missing.
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, db) = fresh();
    memory_row(&db, "one", T1);
    let mut tagged = input(window(Some(T1), None));
    tagged.tags = Some(vec!["x".into()]);
    assert!(ids(&db.store(), &tagged).is_empty());
}

#[test]
fn a_memory_type_filter_narrows_the_store_bounded_listing() {
    let (_dir, db, [one, two, _three]) = seeded();
    let store = db.store();
    testing::set_memory_column(&store, &two, "memory_type", "fact".to_string()).unwrap();
    let typed = |kind: &str| {
        let mut input = input(window(Some(T1), None));
        input.filters.memory_type = Some(kind.into());
        ids(&store, &input)
    };
    assert_eq!(
        typed("fact"),
        std::slice::from_ref(&two),
        "only the fact, never more"
    );
    assert!(typed("decision").is_empty());
    assert!(!typed("fact").contains(&one));
}
