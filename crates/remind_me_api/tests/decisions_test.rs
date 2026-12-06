//! Coverage for `GET /api/decisions` (#1692, approved read-only on #764):
//! the Decisions screen's groups, counts and filters.

mod common;
use common::{authed_get, authed_json, KEY};
use remind_me_api::ApiServer;
use remind_me_core::db::memories::{Memories, NewMemory};
use remind_me_core::db::Store;
use serde_json::json;

fn seeded(name: &str, seed: impl FnOnce(&Store<'_>)) -> (ApiServer, std::path::PathBuf) {
    let (server, root) = common::seeded_server(name, seed);
    (server.with_api_key(Some(KEY.to_string())), root)
}

fn decision(store: &Store<'_>, id: &str, edit: impl FnOnce(&mut NewMemory)) {
    let mut row = NewMemory::new(id, format!("we chose {id}"), "2026-12-01T10:00:00Z");
    row.memory_type = "decision".to_string();
    row.project = Some("remind-me".to_string());
    row.metadata = json!({ "rationale": "cheaper", "decision_ref": "D1001" });
    edit(&mut row);
    Memories::new(store).insert(&row).unwrap();
}

fn seed(store: &Store<'_>) {
    decision(store, "open", |_| {});
    decision(store, "due", |r| {
        r.metadata = json!({ "review": { "due": "2026-01-01T00:00:00Z" } });
    });
    decision(store, "done", |r| r.outcome = Some("done".to_string()));
    decision(store, "gone", |r| r.outcome = Some("abandoned".to_string()));
    decision(store, "secret", |r| r.sensitive = true);
    decision(store, "other", |r| {
        r.project = Some("mill-board".to_string())
    });
}

fn ids(body: &serde_json::Value) -> Vec<String> {
    let mut ids: Vec<String> = body["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap().to_string())
        .collect();
    ids.sort();
    ids
}

#[test]
fn live_decisions_by_default_with_counts_per_group() {
    let (server, root) = seeded("decisions-live", seed);
    let res = authed_get(&server, "/api/decisions");
    assert_eq!(res.status, 200);
    let body = res.json();
    assert_eq!(ids(&body), ["done", "due", "open", "other"]);
    assert_eq!(
        body["counts"],
        json!({ "open": 2, "due": 1, "contradicted": 0, "resolved": 1 })
    );
    let open = body["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == "open")
        .unwrap();
    assert_eq!(open["rationale"], "cheaper");
    assert_eq!(open["decision_ref"], "D1001");
    assert_eq!(open["group"], "open");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn include_resolved_and_project_narrow_as_asked_and_sensitive_never_shows() {
    let (server, root) = seeded("decisions-filters", seed);
    let all = authed_get(&server, "/api/decisions?include_resolved=1").json();
    assert_eq!(ids(&all), ["done", "due", "gone", "open", "other"]);
    assert_eq!(all["counts"]["resolved"], 2);
    let one = authed_get(&server, "/api/decisions?project=Mill-Board").json();
    assert_eq!(ids(&one), ["other"]);
    let blank = authed_get(&server, "/api/decisions?project=").json();
    assert_eq!(ids(&blank).len(), 4, "a blank project is no filter");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_route_needs_the_key_once_one_is_set() {
    let (server, root) = seeded("decisions-auth", seed);
    let res = common::call(&server, "GET", "/api/decisions", None, None, "");
    assert_eq!(res.status, 401);
    std::fs::remove_dir_all(root).unwrap();
}

// ---------------------------------------------------------------------------
// POST /api/memories/{id}/review and /resolve (Nano, 2026-12-06)
// ---------------------------------------------------------------------------

fn group_of(server: &ApiServer, id: &str) -> serde_json::Value {
    let body = authed_get(server, "/api/decisions?include_resolved=1").json();
    body["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["id"] == id)
        .map(|d| d["group"].clone())
        .unwrap_or(json!(null))
}

#[test]
fn a_held_review_takes_a_decision_off_the_due_list() {
    let (server, root) = seeded("decisions-review", seed);
    let res = authed_json(
        &server,
        "POST",
        "/api/memories/due/review",
        r#"{"review":"held","note":"fine"}"#,
    );
    assert_eq!(res.status, 200, "{}", res.body);
    let memory = res.json();
    assert_eq!(memory["metadata"]["review"]["outcome"], "held");
    assert_eq!(memory["metadata"]["review"]["note"], "fine");
    assert!(memory["version"].is_string());
    assert_eq!(group_of(&server, "due"), "open");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_reverted_review_also_resolves_the_decision() {
    let (server, root) = seeded("decisions-revert", seed);
    let res = authed_json(
        &server,
        "POST",
        "/api/memories/due/review",
        r#"{"review":"reverted"}"#,
    );
    assert_eq!(res.json()["outcome"], "reverted");
    assert_eq!(group_of(&server, "due"), "resolved");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn resolve_closes_a_decision() {
    let (server, root) = seeded("decisions-resolve", seed);
    let res = authed_json(
        &server,
        "POST",
        "/api/memories/open/resolve",
        r#"{"outcome":"done"}"#,
    );
    assert_eq!(res.status, 200, "{}", res.body);
    assert_eq!(res.json()["outcome"], "done");
    assert_eq!(group_of(&server, "open"), "resolved");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn bad_writes_are_refused_and_change_nothing() {
    let (server, root) = seeded("decisions-refused", seed);
    let cases = [
        ("/api/memories/open/resolve", r#"{"outcome":"maybe"}"#, 400),
        (
            "/api/memories/open/resolve",
            r#"{"outcome":"done","superseded_by":"due"}"#,
            400,
        ),
        (
            "/api/memories/open/resolve",
            r#"{"outcome":"done","extra":1}"#,
            400,
        ),
        ("/api/memories/open/review", r#"{"review":"fine"}"#, 400),
        ("/api/memories/open/review", "not json", 400),
        (
            "/api/memories/missing/resolve",
            r#"{"outcome":"done"}"#,
            404,
        ),
        ("/api/memories/missing/review", r#"{"review":"held"}"#, 404),
    ];
    for (path, body, status) in cases {
        assert_eq!(
            authed_json(&server, "POST", path, body).status,
            status,
            "{path} {body}"
        );
    }
    assert_eq!(group_of(&server, "open"), "open");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_review_only_applies_to_decisions() {
    let (server, root) = seeded("decisions-kind", |store| {
        let mut row = NewMemory::new("fact", "the sky is blue", "2026-12-01T10:00:00Z");
        row.memory_type = "fact".to_string();
        Memories::new(store).insert(&row).unwrap();
    });
    let res = authed_json(
        &server,
        "POST",
        "/api/memories/fact/review",
        r#"{"review":"held"}"#,
    );
    assert_eq!(res.status, 400);
    let res = authed_json(
        &server,
        "POST",
        "/api/memories/fact/resolve",
        r#"{"outcome":"done"}"#,
    );
    assert_eq!(res.status, 400);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn writes_need_the_key() {
    let (server, root) = seeded("decisions-write-auth", seed);
    let res = common::call(
        &server,
        "POST",
        "/api/memories/open/resolve",
        None,
        Some("application/json"),
        r#"{"outcome":"done"}"#,
    );
    assert_eq!(res.status, 401);
    assert_eq!(group_of(&server, "open"), "open");
    std::fs::remove_dir_all(root).unwrap();
}
