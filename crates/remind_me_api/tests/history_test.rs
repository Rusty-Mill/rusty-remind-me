//! Coverage for the Item screen's routes (Mill Board #1691):
//! `GET /api/memories/{memory_id}/history` (approved read-only on #764,
//! D235), a memory's revisions, newest first, with its topics, entities and
//! references; and `POST .../revert` and `POST .../feedback` (approved by
//! Nano 2026-12-06), thin wrappers over `history::revert` and
//! `vitality::record_feedback`.

mod common;
use common::{authed_get, authed_json, KEY};
use remind_me_api::ApiServer;
use remind_me_core::db::memories::{Memories, NewMemory};
use remind_me_core::db::references::{NewReference, References};
use remind_me_core::db::Store;
use remind_me_core::entity::{link_memory_entity, upsert_entity};
use remind_me_core::models::EntityInput;
use remind_me_core::topic::{self, Parent, SetInput, Status, TopicName};
use serde_json::json;

const AT: &str = "2026-12-01T10:00:00+00:00";

fn seeded(name: &str, seed: impl FnOnce(&Store<'_>)) -> (ApiServer, std::path::PathBuf) {
    let (server, root) = common::seeded_server(name, seed);
    (server.with_api_key(Some(KEY.to_string())), root)
}

fn memory(store: &Store<'_>, id: &str, body: &str) {
    Memories::new(store)
        .insert(&NewMemory::new(id, body, AT))
        .unwrap();
}

fn entity(store: &Store<'_>, memory_id: &str, name: &str, kind: &str) {
    let e = upsert_entity(
        store,
        &EntityInput {
            name: name.into(),
            kind: Some(kind.into()),
            aliases: Vec::new(),
        },
    )
    .unwrap();
    link_memory_entity(store, memory_id, &e.id).unwrap();
}

fn under_topic(store: &Store<'_>, memory_id: &str, label: &str) {
    let name = TopicName::parse(label).unwrap();
    topic::set(
        store,
        &SetInput {
            topic: name.clone(),
            parent: Some(Parent::Root),
            status: Some(Status::Active),
            evidence: Vec::new(),
            because: Some("test".into()),
            confirmed_by: "human".into(),
        },
    )
    .unwrap();
    topic::assign(store, memory_id, &name).unwrap();
}

fn edit(server: &ApiServer, id: &str, content: &str) {
    let body = json!({ "content": content }).to_string();
    let response = authed_json(server, "PUT", &format!("/api/memories/{id}"), &body);
    assert_eq!(response.status, 200, "{}", response.body);
}

fn done(root: std::path::PathBuf) {
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn an_unedited_memory_has_no_revisions_and_names_what_it_links() {
    let (server, root) = seeded("history-links", |store| {
        memory(store, "mem_a", "SQLite becomes the store backend");
        entity(store, "mem_a", "SQLite", "tool");
        entity(store, "mem_a", "attest", "project");
        under_topic(store, "mem_a", "Store and schema");
        References::new(store)
            .insert(&NewReference::new(
                "mem_a",
                "pull",
                "Rusty-Mill/rusty-remind-me#425",
                AT,
            ))
            .unwrap();
    });
    let response = authed_get(&server, "/api/memories/mem_a/history");
    assert_eq!(response.status, 200, "{}", response.body);
    let body = response.json();
    assert_eq!(body["memory_id"], "mem_a");
    assert_eq!(body["revisions"], json!([]));
    assert_eq!(body["topics"], json!(["Store and schema"]));
    let names: Vec<&str> = body["entities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["attest", "SQLite"], "sorted, topics left out");
    assert_eq!(body["entities"][1]["kind"], "tool");
    assert_eq!(body["references"][0]["kind"], "pull");
    assert_eq!(
        body["references"][0]["value"],
        "Rusty-Mill/rusty-remind-me#425"
    );
    done(root);
}

#[test]
fn each_edit_leaves_a_revision_of_what_it_replaced_newest_first() {
    let (server, root) = seeded("history-edits", |store| {
        memory(store, "mem_b", "first");
    });
    edit(&server, "mem_b", "second");
    edit(&server, "mem_b", "third");
    let body = authed_get(&server, "/api/memories/mem_b/history").json();
    let contents: Vec<&str> = body["revisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["content"].as_str().unwrap())
        .collect();
    assert_eq!(contents, ["second", "first"]);
    assert!(body["revisions"][0]["id"].is_i64());
    assert!(body["revisions"][0]["edited_at"].is_string());

    let one = authed_get(&server, "/api/memories/mem_b/history?limit=1").json();
    assert_eq!(one["revisions"].as_array().unwrap().len(), 1);
    done(root);
}

#[test]
fn the_limit_is_capped_at_fifty() {
    let (server, root) = seeded("history-cap", |store| {
        memory(store, "mem_c", "v0");
    });
    for i in 1..=52 {
        edit(&server, "mem_c", &format!("v{i}"));
    }
    let body = authed_get(&server, "/api/memories/mem_c/history?limit=500").json();
    assert_eq!(body["revisions"].as_array().unwrap().len(), 50);
    done(root);
}

#[test]
fn an_unknown_or_deleted_memory_is_not_found() {
    let (server, root) = seeded("history-missing", |store| {
        memory(store, "mem_d", "to delete");
    });
    assert_eq!(
        authed_get(&server, "/api/memories/mem_nope/history").status,
        404
    );
    let deleted = authed_json(&server, "DELETE", "/api/memories/mem_d", "");
    assert_eq!(deleted.status, 200, "{}", deleted.body);
    assert_eq!(
        authed_get(&server, "/api/memories/mem_d/history").status,
        404
    );
    done(root);
}

#[test]
fn a_limit_that_is_not_a_number_is_refused() {
    let (server, root) = seeded("history-bad-limit", |store| {
        memory(store, "mem_e", "x");
    });
    assert_eq!(
        authed_get(&server, "/api/memories/mem_e/history?limit=lots").status,
        400
    );
    done(root);
}

#[test]
fn the_route_needs_the_key() {
    let (server, root) = seeded("history-auth", |store| {
        memory(store, "mem_f", "x");
    });
    assert_eq!(
        common::get(&server, "/api/memories/mem_f/history").status,
        401
    );
    done(root);
}

// ---------------------------------------------------------------------------
// POST /api/memories/{memory_id}/revert and /feedback
// ---------------------------------------------------------------------------

fn revisions(server: &ApiServer, id: &str) -> Vec<serde_json::Value> {
    authed_get(server, &format!("/api/memories/{id}/history")).json()["revisions"]
        .as_array()
        .unwrap()
        .clone()
}

fn post(server: &ApiServer, path: &str, body: serde_json::Value) -> common::Response {
    authed_json(server, "POST", path, &body.to_string())
}

#[test]
fn a_revert_restores_the_version_and_can_itself_be_reverted() {
    let (server, root) = seeded("revert-ok", |store| {
        memory(store, "mem_r", "first");
    });
    edit(&server, "mem_r", "second");
    let first = revisions(&server, "mem_r")[0]["id"].as_i64().unwrap();
    let response = post(
        &server,
        "/api/memories/mem_r/revert",
        json!({ "revision_id": first, "reason": "typo" }),
    );
    assert_eq!(response.status, 200, "{}", response.body);
    assert_eq!(response.json()["status"], "reverted");
    let now = authed_get(&server, "/api/memories/mem_r").json();
    assert_eq!(now["content"], "first");
    let after = revisions(&server, "mem_r");
    assert_eq!(after[0]["content"], "second", "the state before the revert");
    assert_eq!(after[0]["revision_reason"], "typo");

    let again = post(
        &server,
        "/api/memories/mem_r/revert",
        json!({ "revision_id": first }),
    );
    assert_eq!(again.status, 200);
    assert_eq!(again.json()["status"], "no_change");
    done(root);
}

#[test]
fn a_revert_to_a_missing_memory_or_revision_is_not_found() {
    let (server, root) = seeded("revert-missing", |store| {
        memory(store, "mem_s", "one");
        memory(store, "mem_t", "two");
    });
    edit(&server, "mem_t", "two, edited");
    let others = revisions(&server, "mem_t")[0]["id"].as_i64().unwrap();
    let body = json!({ "revision_id": others });
    assert_eq!(
        post(&server, "/api/memories/mem_s/revert", body.clone()).status,
        404,
        "another memory's revision"
    );
    assert_eq!(
        post(&server, "/api/memories/mem_nope/revert", body).status,
        404
    );
    done(root);
}

#[test]
fn a_revert_body_must_name_a_revision_and_nothing_else() {
    let (server, root) = seeded("revert-body", |store| {
        memory(store, "mem_u", "x");
    });
    for bad in [
        json!({}),
        json!({ "revision_id": "one" }),
        json!({ "revision_id": 1, "force": true }),
    ] {
        assert_eq!(post(&server, "/api/memories/mem_u/revert", bad).status, 400);
    }
    done(root);
}

#[test]
fn feedback_moves_vitality_and_is_refused_for_a_bad_signal_or_memory() {
    let (server, root) = seeded("feedback", |store| {
        memory(store, "mem_v", "useful thing");
    });
    let before = authed_get(&server, "/api/memories/mem_v").json()["vitality"]
        .as_f64()
        .unwrap();
    let up = post(
        &server,
        "/api/memories/mem_v/feedback",
        json!({ "signal": "helpful" }),
    );
    assert_eq!(up.status, 200, "{}", up.body);
    assert_eq!(up.json()["signal"], "helpful");
    assert!(up.json()["vitality"].as_f64().unwrap() > before);
    let down = post(
        &server,
        "/api/memories/mem_v/feedback",
        json!({ "signal": "unhelpful" }),
    );
    assert_eq!(down.status, 200);
    assert!(down.json()["vitality"].as_f64().unwrap() < up.json()["vitality"].as_f64().unwrap());

    assert_eq!(
        post(
            &server,
            "/api/memories/mem_v/feedback",
            json!({ "signal": "meh" })
        )
        .status,
        400
    );
    assert_eq!(
        post(
            &server,
            "/api/memories/mem_nope/feedback",
            json!({ "signal": "helpful" })
        )
        .status,
        404
    );
    done(root);
}

#[test]
fn the_write_routes_need_the_key() {
    let (server, root) = seeded("writes-auth", |store| {
        memory(store, "mem_w", "x");
    });
    for path in ["/api/memories/mem_w/revert", "/api/memories/mem_w/feedback"] {
        let response = common::unauthed_json(&server, "POST", path, r#"{"signal":"helpful"}"#);
        assert_eq!(response.status, 401, "{path}");
    }
    done(root);
}
