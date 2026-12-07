//! Coverage for `GET /api/questions` (#1714, D244): the Questions screen's
//! groups, filters and answer links, and the `answers` field it adds to
//! `GET /api/decisions`.

mod common;
use common::{authed_get, KEY};
use remind_me_api::ApiServer;
use remind_me_core::db::memories::{Memories, NewMemory};
use remind_me_core::db::Store;
use serde_json::{json, Value};

fn seeded(name: &str, seed: impl FnOnce(&Store<'_>)) -> (ApiServer, std::path::PathBuf) {
    let (server, root) = common::seeded_server(name, seed);
    (server.with_api_key(Some(KEY.to_string())), root)
}

fn insert(store: &Store<'_>, id: &str, kind: &str, project: &str, metadata: Value) {
    let mut row = NewMemory::new(id, format!("text of {id}"), "2026-12-01T10:00:00Z");
    row.memory_type = kind.to_string();
    row.project = Some(project.to_string());
    row.metadata = metadata;
    Memories::new(store).insert(&row).unwrap();
}

fn seed(store: &Store<'_>) {
    let q = |n: &str, b: &str| json!({ "question_ref": n, "blocking": b });
    insert(store, "blocks", "question", "remind-me", q("Q1002", "y"));
    insert(store, "waits", "question", "remind-me", q("Q1003", "n"));
    insert(store, "answered", "question", "remind-me", q("Q1001", "y"));
    insert(store, "other", "question", "mill-board", q("Q1004", "y"));
    insert(
        store,
        "d1",
        "decision",
        "remind-me",
        json!({ "decision_ref": "D1010", "rationale": "r", "answers": ["Q1001"] }),
    );
}

fn ids(body: &Value) -> Vec<&str> {
    body["questions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| q["id"].as_str().unwrap())
        .collect()
}

#[test]
fn questions_come_blocking_first_with_their_answers() {
    let (server, root) = seeded("questions-all", seed);
    let res = authed_get(&server, "/api/questions");
    assert_eq!(res.status, 200, "{}", res.body);
    let body = res.json();
    assert_eq!(ids(&body), ["blocks", "other", "waits", "answered"]);
    assert_eq!(
        body["counts"],
        json!({ "blocking": 2, "open": 1, "answered": 1, "abandoned": 0 })
    );
    let answered = &body["questions"][3];
    assert_eq!(answered["group"], "answered");
    assert_eq!(
        answered["answered_by"],
        json!([{ "id": "d1", "ref": "D1010" }])
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn project_and_blocking_narrow_and_a_bad_flag_is_refused() {
    let (server, root) = seeded("questions-filters", seed);
    let one = authed_get(&server, "/api/questions?project=Mill-Board").json();
    assert_eq!(ids(&one), ["other"]);
    let not = authed_get(&server, "/api/questions?project=remind-me&blocking=n").json();
    assert_eq!(ids(&not), ["waits"]);
    let bad = authed_get(&server, "/api/questions?blocking=maybe");
    assert_eq!(bad.status, 400);
    assert!(bad.json()["error"].as_str().unwrap().contains("y or n"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn no_questions_is_an_empty_list_with_zero_counts() {
    let (server, root) = seeded("questions-empty", |_| {});
    let body = authed_get(&server, "/api/questions").json();
    assert_eq!(body["questions"], json!([]));
    assert_eq!(body["counts"]["blocking"], 0);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_route_needs_the_key_and_takes_no_writes() {
    let (server, root) = seeded("questions-auth", seed);
    let res = common::call(&server, "GET", "/api/questions", None, None, "");
    assert_eq!(res.status, 401);
    let post = common::authed_json(&server, "POST", "/api/questions", "{}");
    assert_ne!(post.status, 200);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_decision_lists_the_questions_it_answers() {
    let (server, root) = seeded("questions-decisions", seed);
    let body = authed_get(&server, "/api/decisions").json();
    let d1 = body["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == "d1")
        .unwrap();
    assert_eq!(d1["answers"], json!([{ "id": "answered", "ref": "Q1001" }]));
    std::fs::remove_dir_all(root).unwrap();
}
