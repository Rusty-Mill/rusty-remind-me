//! #1650, D172: a dated dialog listing (no query, bounded window, category
//! dialog) reads the dialog store beside the database. `since` is inclusive,
//! `until` exclusive; a missing store is an error, not a fall back.

use chrono::{DateTime, Utc};
use remind_me_core::blobs::BlobStore;
use remind_me_core::db::dialogs::{dir_beside, DialogLog, NewDialog};
use remind_me_core::db::queries;
use remind_me_core::db::sqlite::SqliteDialogs;
use remind_me_core::db::Store;
use remind_me_core::time_window::{RawTimeWindow, TimeWindow};
use remind_me_core::{Database, MemorySearchInput};
use std::path::{Path, PathBuf};

const T1: &str = "2026-11-01T00:00:00+00:00";
const T2: &str = "2026-11-02T00:00:00+00:00";
const T3: &str = "2026-11-03T00:00:00+00:00";

fn fresh() -> (PathBuf, Database) {
    let dir = std::env::temp_dir().join(format!("rrm_listing_{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = Database::open(dir.join("remind_me.db")).unwrap();
    (dir, db)
}

/// Append a dialog straight to the store beside `dir`'s database: it has no
/// `memories` row, so a hit proves the listing read the store.
fn append(dir: &Path, id: &str, session: Option<&str>, project: Option<&str>, at: &str) {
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
        body: &format!("body of {id}"),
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

fn seeded() -> (PathBuf, Database) {
    let (dir, db) = fresh();
    append(&dir, "one", Some("s1"), Some("alpha"), T1);
    append(&dir, "two", Some("s2"), Some("beta"), T2);
    append(&dir, "three", Some("s1"), Some("alpha"), T3);
    (dir, db)
}

#[test]
fn a_missing_store_is_reported_not_replaced_by_memories() {
    let (_dir, db) = fresh();
    let err = queries::search_memories(&db.store(), &input(window(Some(T1), None))).unwrap_err();
    assert!(err.to_string().contains("dialog store is missing"), "{err}");
}

#[test]
fn an_empty_store_lists_nothing() {
    let (dir, db) = fresh();
    SqliteDialogs::open(&dir_beside(&dir.join("remind_me.db")).unwrap()).unwrap();
    assert!(ids(&db.store(), &input(window(Some(T1), None))).is_empty());
}

#[test]
fn the_store_is_listed_newest_first_with_capture_id_source_and_time() {
    let (_dir, db) = seeded();
    let found = queries::search_memories(&db.store(), &input(window(Some(T1), None))).unwrap();
    let got: Vec<_> = found.iter().map(|r| r.memory.id.as_str()).collect();
    assert_eq!(got, ["three", "two", "one"]);
    let top = &found[0].memory;
    assert_eq!(top.capture_id.as_deref(), Some("cap_three"));
    assert_eq!(top.source, "dialog_store");
    assert_eq!(top.created_at, T3);
    assert_eq!(top.content, "body of three");
}

#[test]
fn a_range_with_no_dialogs_is_empty() {
    let (_dir, db) = seeded();
    let range = window(Some("2026-11-10T00:00:00Z"), Some("2026-11-11T00:00:00Z"));
    assert!(ids(&db.store(), &input(range)).is_empty());
}

#[test]
fn since_is_inclusive_and_until_is_exclusive() {
    let (_dir, db) = seeded();
    let store = db.store();
    assert_eq!(ids(&store, &input(window(Some(T2), Some(T3)))), ["two"]);
    assert_eq!(
        ids(&store, &input(window(Some(T2), None))),
        ["three", "two"]
    );
    assert_eq!(ids(&store, &input(window(None, Some(T2)))), ["one"]);
}

#[test]
fn project_session_and_limit_narrow_the_listing() {
    let (_dir, db) = seeded();
    let store = db.store();
    let mut by_project = input(window(Some(T1), None));
    by_project.scope.project = Some("alpha".into());
    assert_eq!(ids(&store, &by_project), ["three", "one"]);
    let mut by_session = input(window(Some(T1), None));
    by_session.scope.session_id = Some("s2".into());
    assert_eq!(ids(&store, &by_session), ["two"]);
    let mut limited = input(window(Some(T1), None));
    limited.limit = 1;
    assert_eq!(ids(&store, &limited), ["three"]);
}

#[test]
fn a_search_the_store_cannot_answer_keeps_the_memories_path() {
    // Tags are not in the store, so a tagged listing reads `memories`: no
    // dialog store is needed and nothing is reported missing.
    let (_dir, db) = fresh();
    let mut tagged = input(window(Some(T1), None));
    tagged.tags = Some(vec!["x".into()]);
    assert!(ids(&db.store(), &tagged).is_empty());
}
