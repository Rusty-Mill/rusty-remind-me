//! `GET /api/memories/search` before and after the S2 strip (#1655, D81,
//! D212), on a synthetic vault: a stripped dialog stays findable by its body.
#![cfg(unix)]

mod common;
#[path = "../../remind_me_core/src/test_env.rs"]
mod test_env;

use common::{authed_get, authed_json, KEY};
use remind_me_api::ApiServer;
use remind_me_core::capture::auto_capture;
use remind_me_core::dialog_shadow::{ENV, MODE_ENV};
use remind_me_core::dialog_strip::{apply, plan};
use remind_me_core::wiki_fs::Wiki;
use remind_me_core::{AutoCaptureInput, Database};
use serde_json::{json, Value};
use std::sync::Arc;

/// A capture's dialog row id; `held` asks for it to be quarantined.
fn capture(db: &Database, conversation: &str, held: bool) -> String {
    let metadata = if held {
        json!({"quarantined": true})
    } else {
        json!({})
    };
    auto_capture(
        &db.store(),
        &AutoCaptureInput {
            conversation: conversation.into(),
            summary: "A talk.".into(),
            title: String::new(),
            tags: vec![],
            category: "conversation".into(),
            metadata,
            project: None,
        },
    )
    .unwrap()
    .dialog_id
}

/// One page of `osprey` hits, one per page.
fn page(server: &ApiServer, offset: usize) -> Value {
    let response = authed_get(
        server,
        &format!("/api/memories/search?q=osprey&limit=1&offset={offset}"),
    );
    assert_eq!(response.status, 200);
    response.json()
}

/// The ids on a page, with its count, total, offset and has_more.
fn shape(body: &Value) -> (Vec<String>, u64, u64, u64, bool) {
    let ids = body["memories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap().to_string())
        .collect();
    (
        ids,
        body["count"].as_u64().unwrap(),
        body["total"].as_u64().unwrap(),
        body["offset"].as_u64().unwrap(),
        body["has_more"].as_bool().unwrap(),
    )
}

/// The fact on page one, the visible dialog on page two, the held one never.
fn assert_pages(server: &ApiServer, fact: &str, dialog: &str) {
    let first = page(server, 0);
    assert_eq!(shape(&first), (vec![fact.to_string()], 1, 2, 0, true));
    let second = page(server, 1);
    assert_eq!(shape(&second), (vec![dialog.to_string()], 1, 2, 1, false));
    assert!(
        second["memories"][0]["content"]
            .as_str()
            .unwrap()
            .contains("osprey"),
        "the page carries the store text"
    );
    assert_eq!(shape(&page(server, 2)), (vec![], 0, 2, 2, false));
}

#[test]
fn a_stripped_dialog_is_still_paged_by_its_body() {
    test_env::remove_var(ENV);
    test_env::set_var(MODE_ENV, "primary");
    let root = std::env::temp_dir().join(format!("rrm_api_strip_search_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let db = Arc::new(Database::open(root.join("remind_me.db")).unwrap());
    let server = ApiServer::shared(db.clone(), Wiki::new(root.join("wiki")))
        .with_api_key(Some(KEY.to_string()));

    let fact = authed_json(
        &server,
        "POST",
        "/api/memories",
        &json!({"content": "an osprey nests by the lake", "category": "fact"}).to_string(),
    )
    .json()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let dialog = capture(&db, "user: the osprey plan\nassistant: noted", false);
    let held = capture(&db, "user: the osprey secret\nassistant: held", true);
    let held_row = remind_me_core::db::queries::get_memory_by_id(&db.store(), &held)
        .unwrap()
        .unwrap();
    assert!(
        remind_me_core::quarantine::is_quarantined(&held_row.metadata),
        "the fixture's held dialog is quarantined"
    );

    assert_pages(&server, &fact, &dialog);
    let dry = plan(&db.store()).unwrap();
    assert_eq!(dry.findings(), 0, "{dry:?}");
    apply(&db, &dry.strip_digest).unwrap();
    let stored = remind_me_core::db::queries::get_memory_by_id(&db.store(), &dialog)
        .unwrap()
        .unwrap();
    assert_eq!(stored.content, "", "the dialog is a stub");
    assert_pages(&server, &fact, &dialog);

    // A broad query pages one row at a time over every stub; a query that
    // matches nothing is an empty page.
    for i in 0..20 {
        capture(&db, &format!("user: heron count {i}\nassistant: ok"), false);
    }
    let get = |path: &str| authed_get(&server, path).json();
    let last = get("/api/memories/search?q=heron&limit=1&offset=19");
    assert_eq!(
        (last["count"].as_u64(), last["total"].as_u64()),
        (Some(1), Some(20))
    );
    assert_eq!(last["has_more"], false);
    assert_eq!(
        get("/api/memories/search?q=heron&limit=1")["has_more"],
        true
    );
    let none = get("/api/memories/search?q=zzyzx&limit=1");
    assert_eq!(
        (none["count"].as_u64(), none["total"].as_u64()),
        (Some(0), Some(0))
    );

    test_env::remove_var(MODE_ENV);
    let _ = std::fs::remove_dir_all(&root);
}
