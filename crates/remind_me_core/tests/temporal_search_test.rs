//! Search across time (card #1724): `as_of` (record time), `valid_at` (world
//! time), `metadata.superseded_at` and the end of a supersede chain, over the
//! #59 retrieval-eval fixture.

#[path = "retrieval_eval/shared.rs"]
mod shared;
#[path = "../src/test_env.rs"]
mod test_env;

use chrono::{Duration, Utc};
use remind_me_core::db::memories::Memories;
use remind_me_core::db::queries;
use remind_me_core::temporal;
use remind_me_core::{Database, MemorySearchInput, MemoryUpdateInput};
use shared::{load, read_jsonl, FixtureMemory, Placement};

fn days_ago(n: i64) -> String {
    (Utc::now() - Duration::days(n)).to_rfc3339()
}

fn fixture() -> Database {
    let db = Database::open_in_memory().unwrap();
    let rows: Vec<FixtureMemory> = read_jsonl("memories.jsonl");
    load(&db.store(), &rows, None, Placement::Steady);
    db
}

fn ids(input: &MemorySearchInput, db: &Database) -> Vec<String> {
    let res = queries::search_with_expansions(&db.store(), input).unwrap();
    res.memories.into_iter().map(|r| r.memory.id).collect()
}

fn asking(query: &str, as_of: Option<String>, valid_at: Option<String>) -> MemorySearchInput {
    MemorySearchInput {
        query: query.into(),
        limit: 50,
        token_budget: 0,
        include_dormant: true,
        as_of,
        valid_at,
        ..Default::default()
    }
}

#[test]
fn every_supersede_stamps_the_first_time_and_keeps_it() {
    let db = fixture();
    let store = db.store();
    let memories = Memories::new(&store);
    let first = days_ago(60);
    memories
        .set_superseded_by("m-trips-postgres", "m-trips-sqlite", Some(&first))
        .unwrap();
    let stamped = |id: &str| {
        let m = memories.get_live(id).unwrap().unwrap();
        m.metadata["superseded_at"].as_str().map(str::to_string)
    };
    assert_eq!(stamped("m-trips-postgres").as_deref(), Some(first.as_str()));
    // Re-pointing later does not move it.
    memories
        .set_superseded_by("m-trips-postgres", "m-ratelimit-300", Some(&days_ago(1)))
        .unwrap();
    assert_eq!(stamped("m-trips-postgres").as_deref(), Some(first.as_str()));
    // A later edit that rewrites metadata does not lose it either.
    queries::update_memory(
        &store,
        &MemoryUpdateInput {
            project: None,
            memory_id: "m-trips-postgres".into(),
            if_version: None,
            content: None,
            category: None,
            tags: None,
            metadata: Some(serde_json::json!({ "note": "x" })),
            sensitive: None,
            clear_superseded: false,
        },
    )
    .unwrap();
    assert_eq!(stamped("m-trips-postgres").as_deref(), Some(first.as_str()));
}

#[test]
fn as_of_returns_what_was_believed_then_including_what_was_superseded_since() {
    let db = fixture();
    let store = db.store();
    Memories::new(&store)
        .set_superseded_by("m-trips-postgres", "m-trips-sqlite", Some(&days_ago(60)))
        .unwrap();
    drop(store);

    // 100 days ago: the Postgres decision stood; SQLite did not exist yet.
    let then = ids(&asking("trips storage", Some(days_ago(100)), None), &db);
    assert!(then.contains(&"m-trips-postgres".to_string()), "{then:?}");
    assert!(!then.contains(&"m-trips-sqlite".to_string()), "{then:?}");

    // Today: the replacement stands and the old one is out.
    let now = ids(&asking("trips storage", Some(days_ago(0)), None), &db);
    assert!(now.contains(&"m-trips-sqlite".to_string()), "{now:?}");
    assert!(!now.contains(&"m-trips-postgres".to_string()), "{now:?}");
}

#[test]
fn valid_at_includes_superseded_rows_pointing_at_the_replacement() {
    let db = fixture();
    let store = db.store();
    Memories::new(&store)
        .set_superseded_by("m-trips-postgres", "m-trips-sqlite", Some(&days_ago(60)))
        .unwrap();
    drop(store);
    let res = queries::search_with_expansions(
        &db.store(),
        &asking("trips storage", None, Some(days_ago(100))),
    )
    .unwrap();
    let note = res
        .temporal
        .as_ref()
        .unwrap()
        .notes
        .iter()
        .find(|n| n.id == "m-trips-postgres")
        .expect("the superseded row is returned");
    assert_eq!(note.current_id.as_deref(), Some("m-trips-sqlite"));
    assert!(
        note.approximate,
        "no validity or occurred_at: record time stood in"
    );
}

#[test]
fn a_row_with_no_stamp_falls_back_to_updated_at_and_says_so() {
    let db = fixture(); // fixture rows are superseded with no superseded_at
    let res = queries::search_with_expansions(
        &db.store(),
        &asking("rate limit", Some(days_ago(0)), None),
    )
    .unwrap();
    let report = res.temporal.unwrap();
    assert!(
        report.notes.iter().all(|n| n.id != "m-ratelimit-120"),
        "superseded by updated_at, which is its creation"
    );
    let live = report
        .notes
        .iter()
        .find(|n| n.id == "m-ratelimit-300")
        .unwrap();
    assert_eq!(live.current_id, None);
}

#[test]
fn get_names_the_end_of_the_chain() {
    let db = fixture();
    let store = db.store();
    let memories = Memories::new(&store);
    memories
        .set_superseded_by("m-trips-sqlite", "m-ratelimit-300", None)
        .unwrap();
    let old = memories.get_live("m-trips-postgres").unwrap().unwrap();
    assert_eq!(
        temporal::current_id(&store, &old).unwrap().as_deref(),
        Some("m-ratelimit-300")
    );
    let current = memories.get_live("m-ratelimit-300").unwrap().unwrap();
    assert_eq!(temporal::current_id(&store, &current).unwrap(), None);
}

#[test]
fn a_bad_instant_is_refused_naming_the_argument() {
    let db = fixture();
    let err = queries::search_with_expansions(
        &db.store(),
        &asking("trips", Some("not a time".into()), None),
    )
    .unwrap_err();
    assert!(err.to_string().contains("as_of"), "{err}");
}

#[test]
fn the_ordinary_filters_still_narrow_a_temporal_search() {
    let db = fixture();
    // Everything in the fixture is older than a day, so a window of the last
    // hour leaves nothing even though as_of would admit it.
    let mut input = asking("trips storage", Some(days_ago(0)), None);
    input.window = serde_json::from_value(serde_json::json!({ "since": "1h" })).unwrap();
    assert!(ids(&input, &db).is_empty());
    let mut input = asking("trips storage", Some(days_ago(0)), None);
    input.min_confidence = 1.5;
    assert!(ids(&input, &db).is_empty());
}

#[test]
fn an_edit_cannot_move_the_stored_stamp_with_its_own() {
    let db = fixture();
    let store = db.store();
    let first = days_ago(60);
    let memories = Memories::new(&store);
    memories
        .set_superseded_by("m-trips-postgres", "m-trips-sqlite", Some(&first))
        .unwrap();
    queries::update_memory(
        &store,
        &MemoryUpdateInput {
            project: None,
            memory_id: "m-trips-postgres".into(),
            if_version: None,
            content: None,
            category: None,
            tags: None,
            metadata: Some(serde_json::json!({ "superseded_at": null })),
            sensitive: None,
            clear_superseded: false,
        },
    )
    .unwrap();
    let m = memories.get_live("m-trips-postgres").unwrap().unwrap();
    assert_eq!(m.metadata["superseded_at"].as_str(), Some(first.as_str()));
}
