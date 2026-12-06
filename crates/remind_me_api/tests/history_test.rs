//! Coverage for `GET /api/memories/{memory_id}/history` (Mill Board #1691,
//! approved read-only on #764, D235): a memory's revisions, newest first,
//! with its topics, entities and references.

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
