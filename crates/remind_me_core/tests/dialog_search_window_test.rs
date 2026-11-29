//! #1650: a search over dialogs takes `since`/`until` and, with no query,
//! lists them newest first with their capture id, source and timestamp.
//! Dialogs are asked for by category, as `ranks_raw` requires; `since` is
//! inclusive and `until` exclusive.

use chrono::{DateTime, Utc};
use remind_me_core::capture::auto_capture;
use remind_me_core::db::queries;
use remind_me_core::db::Store;
use remind_me_core::testing;
use remind_me_core::time_window::{RawTimeWindow, TimeWindow};
use remind_me_core::{AutoCaptureInput, Database, Memory, MemorySearchInput};

const T1: &str = "2026-11-01T00:00:00+00:00";
const T2: &str = "2026-11-02T00:00:00+00:00";
const T3: &str = "2026-11-03T00:00:00+00:00";

fn capture(store: &Store<'_>, text: &str, at: &str) -> String {
    let input = AutoCaptureInput {
        conversation: format!("user: {text}\nassistant: noted"),
        summary: format!("About {text}."),
        title: String::new(),
        tags: vec![],
        category: "conversation".into(),
        metadata: serde_json::json!({}),
        project: None,
    };
    let id = auto_capture(store, &input).unwrap().dialog_id;
    testing::set_memory_column(store, &id, "created_at", at.to_string()).unwrap();
    id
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

fn dialogs(store: &Store<'_>, window: TimeWindow) -> Vec<Memory> {
    let input = MemorySearchInput {
        query: String::new(),
        limit: 50,
        token_budget: 100_000,
        include_dormant: true,
        category: Some("dialog".into()),
        window,
        ..Default::default()
    };
    queries::search_memories(store, &input)
        .unwrap()
        .into_iter()
        .map(|r| r.memory)
        .collect()
}

fn seeded() -> (Database, [String; 3]) {
    let db = Database::open_in_memory().unwrap();
    let ids = {
        let store = db.store();
        [("one", T1), ("two", T2), ("three", T3)].map(|(text, at)| capture(&store, text, at))
    };
    (db, ids)
}

#[test]
fn an_empty_store_lists_nothing() {
    let db = Database::open_in_memory().unwrap();
    assert!(dialogs(&db.store(), window(Some(T1), None)).is_empty());
}

#[test]
fn the_window_lists_dialogs_newest_first_with_capture_id_and_timestamp() {
    let (db, [one, two, three]) = seeded();
    let found = dialogs(&db.store(), window(Some(T1), None));
    let ids: Vec<_> = found.iter().map(|m| m.id.clone()).collect();
    assert_eq!(ids, [three, two, one]);
    assert!(found
        .iter()
        .all(|m| m.capture_id.is_some() && !m.source.is_empty()));
    assert_eq!(found[0].created_at, T3);
}

#[test]
fn a_range_with_no_dialogs_is_empty() {
    let (db, _) = seeded();
    let range = window(Some("2026-11-10T00:00:00Z"), Some("2026-11-11T00:00:00Z"));
    assert!(dialogs(&db.store(), range).is_empty());
}

#[test]
fn since_is_inclusive_and_until_is_exclusive() {
    let (db, [_, two, _]) = seeded();
    let store = db.store();
    let only_two = |found: Vec<Memory>| found.into_iter().map(|m| m.id).collect::<Vec<_>>();
    assert_eq!(
        only_two(dialogs(&store, window(Some(T2), Some(T3)))),
        std::slice::from_ref(&two)
    );
    assert!(dialogs(&store, window(Some(T2), None))
        .iter()
        .any(|m| m.id == two));
    assert!(dialogs(&store, window(None, Some(T2)))
        .iter()
        .all(|m| m.id != two));
}
