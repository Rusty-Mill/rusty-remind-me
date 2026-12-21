//! Coverage for `GET /api/candidates` (card #1878, D1192): the Candidates
//! screen's held-back list, stated before inferred.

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

fn candidate(store: &Store<'_>, id: &str, project: &str, basis: &str, state: &str, at: &str) {
    let mut row = NewMemory::new(id, format!("text of {id}"), at);
    row.memory_type = "decision".to_string();
    row.project = Some(project.to_string());
    row.tags = vec!["candidate".to_string()];
    row.metadata = json!({
        "quarantined": true,
        "basis": basis,
        "candidate": { "state": state, "key": id, "capture_id": "cap1", "turn": 2,
                       "quote": format!("quote of {id}"), "found_at": at, "similar": ["other"] },
    });
    Memories::new(store).insert(&row).unwrap();
}

fn seed(store: &Store<'_>) {
    candidate(
        store,
        "old-inferred",
        "remind-me",
        "inferred",
        "held",
        "2026-12-18T10:00:00Z",
    );
    candidate(
        store,
        "new-stated",
        "remind-me",
        "stated",
        "held",
        "2026-12-19T10:00:00Z",
    );
    candidate(
        store,
        "other-project",
        "mill-board",
        "stated",
        "held",
        "2026-12-17T10:00:00Z",
    );
    candidate(
        store,
        "kept",
        "remind-me",
        "stated",
        "kept",
        "2026-12-16T10:00:00Z",
    );
    candidate(
        store,
        "dropped",
        "remind-me",
        "stated",
        "dropped",
        "2026-12-15T10:00:00Z",
    );
}

fn ids(body: &Value) -> Vec<&str> {
    body["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["id"].as_str().unwrap())
        .collect()
}

#[test]
fn held_candidates_come_stated_first_and_kept_or_dropped_are_not_listed() {
    let (server, root) = seeded("candidates-all", seed);
    let res = authed_get(&server, "/api/candidates");
    assert_eq!(res.status, 200, "{}", res.body);
    let body = res.json();
    assert_eq!(ids(&body), ["new-stated", "other-project", "old-inferred"]);
    assert_eq!(body["counts"], json!({ "stated": 2, "inferred": 1 }));
    let first = &body["candidates"][0];
    assert_eq!(first["quote"], "quote of new-stated");
    assert_eq!(first["capture_id"], "cap1");
    assert_eq!(first["similar"], json!(["other"]));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn project_narrows_case_insensitively() {
    let (server, root) = seeded("candidates-project", seed);
    let one = authed_get(&server, "/api/candidates?project=Mill-Board").json();
    assert_eq!(ids(&one), ["other-project"]);
    assert_eq!(one["counts"], json!({ "stated": 1, "inferred": 0 }));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn no_candidates_is_an_empty_list_with_zero_counts_and_a_key_is_required() {
    let (server, root) = seeded("candidates-empty", |_| {});
    let body = authed_get(&server, "/api/candidates").json();
    assert_eq!(body["candidates"], json!([]));
    assert_eq!(body["counts"], json!({ "stated": 0, "inferred": 0 }));
    let anon = common::get(&server, "/api/candidates");
    assert_eq!(anon.status, 401);
    std::fs::remove_dir_all(root).unwrap();
}
