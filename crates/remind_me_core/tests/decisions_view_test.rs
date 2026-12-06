//! The Decisions screen's groups read from a real store (card #1692): its
//! batched contradiction pass must find exactly the decisions the on-save
//! check finds one at a time (D232).

use remind_me_core::contradictions::check_on_save;
use remind_me_core::db::queries;
use remind_me_core::db::Store;
use remind_me_core::decisions_view::{view, DecisionGroup, ViewQuery};
use remind_me_core::kinds::StructuredFields;
use remind_me_core::resolve::resolve_memory;
use remind_me_core::{Database, EntityInput, MemoryAddInput};
use serde_json::json;
use std::collections::BTreeSet;

fn add(
    store: &Store<'_>,
    content: &str,
    entities: &[&str],
    triple: Option<(&str, &str)>,
) -> String {
    let input = MemoryAddInput {
        content: content.to_string(),
        metadata: json!({ "rationale": "because" }),
        entities: entities
            .iter()
            .map(|name| EntityInput {
                name: name.to_string(),
                kind: None,
                aliases: vec![],
            })
            .collect(),
        subject: triple.map(|_| "session store".to_string()),
        predicate: triple.map(|_| "uses".to_string()),
        object: triple.map(|(_, object)| object.to_string()),
        extract: false,
        ..Default::default()
    };
    let kind = StructuredFields {
        memory_type: Some("decision".to_string()),
        ..Default::default()
    };
    queries::add_memory_with(store, input, &kind).unwrap().id
}

#[test]
fn the_batched_pass_matches_the_on_save_check_decision_by_decision() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let ids = [
        add(
            &store,
            "Use Postgres for the session store",
            &["Postgres"],
            None,
        ),
        add(
            &store,
            "Use Redis for the session store",
            &["Postgres"],
            None,
        ),
        add(
            &store,
            "Release every second Tuesday",
            &["Release train"],
            None,
        ),
        add(
            &store,
            "Release train leaves on Fridays now",
            &["Release train"],
            None,
        ),
        add(&store, "We picked Postgres", &[], Some(("", "Postgres"))),
        add(&store, "Switching over", &[], Some(("", "Redis"))),
        add(
            &store,
            "Keep the dashboard in plain JS",
            &["Dashboard"],
            None,
        ),
    ];
    // A resolved decision is no partner, as on save.
    let gone = add(
        &store,
        "Use Redis for the session store, really",
        &["Postgres"],
        None,
    );
    resolve_memory(&store, &gone, "abandoned", None).unwrap();

    let expected: BTreeSet<String> = ids
        .iter()
        .filter(|id| {
            !check_on_save(&store, id)
                .contradiction_candidates
                .is_empty()
        })
        .cloned()
        .collect();
    let screen = view(
        &store,
        &ViewQuery {
            project: None,
            include_resolved: true,
        },
    )
    .unwrap();
    let contradicted: BTreeSet<String> = screen
        .decisions
        .iter()
        .filter(|d| d.group == DecisionGroup::Contradicted)
        .map(|d| d.id.clone())
        .collect();

    assert!(
        expected.len() >= 4,
        "the fixture has conflicts: {expected:?}"
    );
    assert_eq!(contradicted, expected);
    let resolved = screen.decisions.iter().find(|d| d.id == gone).unwrap();
    assert_eq!(resolved.group, DecisionGroup::Resolved);
    assert_eq!(screen.counts.contradicted, expected.len());
}

#[test]
fn a_live_view_leaves_out_what_is_no_longer_live() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let kept = add(&store, "Keep it", &[], None);
    let dropped = add(&store, "Drop it", &[], None);
    resolve_memory(&store, &dropped, "abandoned", None).unwrap();

    let live = view(&store, &ViewQuery::default()).unwrap();
    let listed: Vec<&str> = live.decisions.iter().map(|d| d.id.as_str()).collect();
    assert_eq!(listed, [kept.as_str()]);
}
