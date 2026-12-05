//! Coverage for the Explore view's reads (#1315, D223): `GET
//! /api/topics/members` and `GET /api/graph`. The core module tests the
//! graph's shape; these check the HTTP contract: defaults, caps, filters and
//! status codes.

mod common;
use common::{get, seeded_server, server};
use remind_me_core::db::memories::{Memories, NewMemory};
use remind_me_core::topic::{self, Parent, SetInput, Status, TopicName};

fn seed(store: &remind_me_core::db::Store<'_>) {
    topic::set(
        store,
        &SetInput {
            topic: TopicName::parse("Engineering").unwrap(),
            parent: Some(Parent::Root),
            status: Some(Status::Active),
            evidence: Vec::new(),
            because: Some("test".into()),
            confirmed_by: "human".into(),
        },
    )
    .unwrap();
    for (n, category) in ["fact", "fact", "decision"].iter().enumerate() {
        let id = format!("mem_graph_{n}");
        let mut row = NewMemory::new(
            id.clone(),
            "text",
            &format!("2026-12-0{}T00:00:00+00:00", n + 1),
        );
        row.category = (*category).into();
        Memories::new(store).insert(&row).unwrap();
        topic::assign(store, &id, &TopicName::parse("Engineering").unwrap()).unwrap();
    }
}

#[test]
fn topic_members_page_and_filter() {
    let (server, root) = seeded_server("graph-members", seed);

    let page = get(&server, "/api/topics/members?topic=Engineering&limit=2").json();
    assert_eq!(page["topic"], "topic:Engineering");
    assert_eq!(page["total"], 3);
    assert_eq!(page["has_more"], true);
    assert_eq!(page["members"][0]["id"], "mem_graph_2", "newest first");

    let decisions = get(
        &server,
        "/api/topics/members?topic=Engineering&category=decision",
    )
    .json();
    assert_eq!(decisions["total"], 1);
    let recent = get(
        &server,
        "/api/topics/members?topic=Engineering&since=2026-12-02T00:00:00Z",
    )
    .json();
    assert_eq!(recent["total"], 2);

    assert_eq!(get(&server, "/api/topics/members").status, 400);
    assert_eq!(
        get(&server, "/api/topics/members?topic=Nowhere").status,
        404
    );
    assert_eq!(
        get(
            &server,
            "/api/topics/members?topic=Engineering&since=nonsense"
        )
        .status,
        400
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn graph_defaults_to_the_root_and_caps_nodes() {
    let (server, root) = seeded_server("graph-focus", seed);

    let top = get(&server, "/api/graph").json();
    assert_eq!(top["focus"], "root");
    assert_eq!(top["depth"], 1);
    assert_eq!(top["cap"], 100);
    assert_eq!(top["nodes"][1]["id"], "topic:Engineering");
    assert_eq!(top["nodes"][1]["count"], 3);

    let topic = get(&server, "/api/graph?kind=topic&id=Engineering&cap=2").json();
    assert_eq!(topic["nodes"].as_array().unwrap().len(), 2);
    assert_eq!(topic["truncated"], true);
    assert_eq!(topic["nodes"][1]["kind"], "memory");
    assert_eq!(topic["nodes"][1]["memory"]["id"], "mem_graph_2");

    let clamped = get(&server, "/api/graph?depth=7&cap=100000").json();
    assert_eq!(
        (clamped["depth"].as_u64(), clamped["cap"].as_u64()),
        (Some(2), Some(500))
    );

    assert_eq!(
        get(&server, "/api/graph?kind=memory&id=mem_nope").status,
        404
    );
    assert_eq!(get(&server, "/api/graph?kind=entity").status, 400);
    assert_eq!(get(&server, "/api/graph?kind=galaxy&id=x").status, 400);
    assert_eq!(get(&server, "/api/graph?depth=-1").status, 400);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn an_empty_graph_is_just_the_root() {
    let (server, root) = server("graph-empty");
    let response = get(&server, "/api/graph?depth=2");
    assert_eq!(response.status, 200);
    assert_eq!(response.json()["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(response.json()["edges"].as_array().unwrap().len(), 0);
    std::fs::remove_dir_all(&root).unwrap();
}
