//! The Search screen's chips on `GET /api/memories/search` and on saved
//! searches (#1689, D237): project, `written_by`, `memory_type` and a
//! `since`/`until` window, with or without a query.

mod common;
use common::{authed_get, authed_json, authed_server};
use remind_me_api::ApiServer;
use serde_json::{json, Value};

fn add(server: &ApiServer, body: Value) -> Value {
    authed_json(server, "POST", "/api/memories", &body.to_string()).json()
}

/// Two quokkas, one per project and type, and an unrelated alpha memory.
fn seeded(name: &str) -> (ApiServer, std::path::PathBuf, String) {
    let (server, root) = authed_server(name);
    let first = add(
        &server,
        json!({ "content": "quokka on Rottnest", "project": "alpha", "memory_type": "decision", "metadata": { "rationale": "seen there" } }),
    );
    add(
        &server,
        json!({ "content": "quokka in a zoo", "project": "beta", "memory_type": "fact" }),
    );
    add(
        &server,
        json!({ "content": "harbour ferry times", "project": "alpha", "memory_type": "fact" }),
    );
    let id = first["id"].as_str().unwrap();
    let stored = authed_get(&server, &format!("/api/memories/{id}")).json();
    let writer = stored["written_by"]
        .as_str()
        .unwrap_or_else(|| panic!("{stored}"))
        .to_string();
    (server, root, writer)
}

fn total(server: &ApiServer, query: &str) -> u64 {
    let response = authed_get(server, &format!("/api/memories/search?{query}"));
    assert_eq!(response.status, 200, "{query}: {:?}", response.body);
    response.json()["total"].as_u64().unwrap()
}

#[test]
fn project_and_type_narrow_a_query() {
    let (server, root, _) = seeded("chips-project-type");
    assert_eq!(total(&server, "q=quokka"), 2);
    assert_eq!(
        total(&server, "q=quokka&project=ALPHA"),
        1,
        "project ignores case"
    );
    assert_eq!(total(&server, "q=quokka&memory_type=fact"), 1);
    assert_eq!(total(&server, "q=quokka&project=alpha&memory_type=fact"), 0);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_chip_without_a_query_lists_its_memories_newest_first() {
    let (server, root, _) = seeded("chips-no-query");
    let body = authed_get(&server, "/api/memories/search?project=alpha").json();
    assert_eq!(body["total"], 2);
    assert_eq!(body["memories"][0]["content"], "harbour ferry times");
    assert_eq!(
        authed_get(&server, "/api/memories/search").status,
        400,
        "nothing at all is still a 400"
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn the_writer_chip_matches_written_by_exactly() {
    let (server, root, writer) = seeded("chips-writer");
    assert_eq!(total(&server, &format!("written_by={writer}")), 3);
    let other = if writer == "hook" { "human" } else { "hook" };
    assert_eq!(total(&server, &format!("q=quokka&written_by={other}")), 0);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn date_chips_take_plain_english_phrases() {
    let (server, root, _) = seeded("chips-dates");
    assert_eq!(total(&server, "q=quokka&since=today"), 2);
    assert_eq!(total(&server, "q=quokka&since=past+7+days"), 2);
    assert_eq!(
        total(&server, "q=quokka&since=yesterday"),
        0,
        "yesterday ends where today starts"
    );
    assert_eq!(
        total(
            &server,
            "since=2000-01-01T00:00:00Z&until=2000-01-02T00:00:00Z"
        ),
        0
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_bad_chip_is_a_400_naming_it() {
    let (server, root, _) = seeded("chips-bad");
    for (query, names) in [
        ("q=quokka&written_by=nobody", "written_by"),
        ("q=quokka&memory_type=bogus", "bogus"),
        ("q=quokka&since=whenever", "since"),
    ] {
        let response = authed_get(&server, &format!("/api/memories/search?{query}"));
        assert_eq!(response.status, 400, "{query}");
        assert!(
            response.json()["error"].as_str().unwrap().contains(names),
            "{query}: {:?}",
            response.body
        );
    }
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_saved_search_keeps_and_runs_its_chips() {
    let (server, root, _) = seeded("chips-saved");
    let saved = authed_json(
        &server,
        "POST",
        "/api/saved-searches",
        &json!({ "name": "alpha quokkas", "query": "quokka", "project": "alpha", "memory_type": "decision", "since": "past 7 days", "watch": true })
            .to_string(),
    );
    assert_eq!(saved.status, 200, "{:?}", saved.body);
    let filters = &saved.json()["filters"];
    assert_eq!(filters["project"], "alpha");
    assert_eq!(filters["memory_type"], "decision");
    assert_eq!(
        filters["since"], "past 7 days",
        "kept as typed, so it stays rolling"
    );

    let run = authed_get(&server, "/api/saved-searches/alpha%20quokkas/run").json();
    assert_eq!(run["count"], 1, "{run}");
    assert_eq!(run["results"][0]["memory"]["content"], "quokka on Rottnest");

    let bad = authed_json(
        &server,
        "POST",
        "/api/saved-searches",
        &json!({ "name": "bad", "query": "quokka", "written_by": "nobody" }).to_string(),
    );
    assert_eq!(bad.status, 400);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_sensitive_memory_stays_out_of_paged_search() {
    let (server, root, _) = seeded("chips-sensitive");
    add(
        &server,
        json!({ "content": "quokka keeper pin", "project": "alpha", "sensitive": true }),
    );
    assert_eq!(total(&server, "q=quokka"), 2, "a typed query");
    assert_eq!(total(&server, "project=alpha"), 2, "a chip alone");
    let listed = authed_get(&server, "/api/memories?project=alpha").json();
    assert_eq!(listed["total"], 2, "as the list hides it");
    std::fs::remove_dir_all(&root).unwrap();
}
