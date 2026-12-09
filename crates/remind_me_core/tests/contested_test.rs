//! Contested memories (Mill Board #1725): a contradiction the writer left
//! unsuperseded stays visible to readers until it is resolved or dismissed.

use remind_me_core::contested;
use remind_me_core::context_brief::{self, ContextRequest, Mode, Outcome};
use remind_me_core::contradictions::check_on_save;
use remind_me_core::db::queries;
use remind_me_core::db::Store;
use remind_me_core::kinds::StructuredFields;
use remind_me_core::{
    Database, EntityInput, Memory, MemoryAddInput, MemorySearchInput, MemoryUpdateInput,
};
use serde_json::json;

fn decision(store: &Store<'_>, content: &str, supersedes: &[&str]) -> String {
    let add = MemoryAddInput {
        content: content.to_string(),
        metadata: json!({ "rationale": "because" }),
        entities: vec![EntityInput {
            name: "Postgres".into(),
            kind: None,
            aliases: vec![],
        }],
        extract: false,
        supersedes: supersedes.iter().map(|s| s.to_string()).collect(),
        ..Default::default()
    };
    let fields = StructuredFields {
        memory_type: Some("decision".into()),
        ..Default::default()
    };
    let id = queries::add_memory_with(store, add, &fields).unwrap().id;
    check_on_save(store, &id);
    id
}

fn get(store: &Store<'_>, id: &str) -> Memory {
    queries::get_memory_by_id(store, id).unwrap().unwrap()
}

fn pair(store: &Store<'_>) -> (String, String) {
    let a = decision(store, "Use Postgres for the session store", &[]);
    let b = decision(store, "Use Redis for the session store", &[]);
    (a, b)
}

fn search(store: &Store<'_>, include_sensitive: bool) -> Vec<(String, f64)> {
    let input = MemorySearchInput {
        query: "session store".into(),
        include_sensitive,
        ..serde_json::from_value(json!({"query": "session store"})).unwrap()
    };
    queries::search_memories_with_embedder(store, &input, None)
        .unwrap()
        .into_iter()
        .map(|r| (r.memory.id, r.score))
        .collect()
}

#[test]
fn an_unsuperseded_conflict_marks_both_rows() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (a, b) = pair(&store);
    assert_eq!(
        contested::partners(&get(&store, &a)),
        std::slice::from_ref(&b)
    );
    assert_eq!(contested::partners(&get(&store, &b)), [a]);
}

#[test]
fn superseding_marks_nothing() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let a = decision(&store, "Use Postgres for the session store", &[]);
    let b = decision(&store, "Use Redis for the session store", &[&a]);
    assert!(!contested::is_contested(&get(&store, &b)));
}

#[test]
fn a_later_supersede_clears_the_partner() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (a, b) = pair(&store);
    decision(&store, "Use Valkey for the session store", &[&a]);
    assert!(!contested::partners(&get(&store, &b)).contains(&a));
}

#[test]
fn search_labels_and_demotes_but_does_not_hide() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (a, b) = pair(&store);
    let hits = search(&store, false);
    assert!(hits.iter().any(|(id, _)| *id == a));
    assert!(hits.iter().any(|(id, _)| *id == b));
    let m = get(&store, &a);
    assert_eq!(contested::rank_factor(&m), contested::RANK_FACTOR);
    let json = remind_me_core::reminders::compact_hit_json(&remind_me_core::MemorySearchResult {
        memory: m.clone(),
        score: 1.0,
        fts_score: None,
        vec_score: None,
        recency_score: None,
        vitality_score: None,
        idf_score: None,
        feedback_adjustment: None,
        rerank_score: None,
        search_method: None,
    });
    assert_eq!(json["contested"], true);
    assert!(remind_me_core::kinds::header_marks(&m, chrono::Utc::now())
        .contains(&"contested".to_string()));
}

#[test]
fn an_update_cannot_forge_the_label_and_an_empty_list_dismisses_both_sides() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (a, b) = pair(&store);
    let update = |metadata| MemoryUpdateInput {
        memory_id: a.clone(),
        metadata: Some(metadata),
        ..serde_json::from_value(json!({"memory_id": a})).unwrap()
    };
    let fields = StructuredFields::default();
    queries::update_memory_with(&store, &update(json!({"rationale": "x"})), &fields).unwrap();
    assert!(
        contested::is_contested(&get(&store, &a)),
        "kept across edits"
    );

    queries::update_memory_with(
        &store,
        &update(json!({"rationale": "x", "contested_with": []})),
        &fields,
    )
    .unwrap();
    assert!(!contested::is_contested(&get(&store, &a)));
    assert!(!contested::is_contested(&get(&store, &b)));

    // The dismissed pair is not flagged again; a new pair still is.
    check_on_save(&store, &b);
    assert!(!contested::is_contested(&get(&store, &b)));
    let c = decision(&store, "Use Memcached for the session store", &[]);
    assert!(contested::is_contested(&get(&store, &c)));
}

#[test]
fn a_sensitive_row_is_never_marked_and_leaves_its_partners() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (a, b) = pair(&store);
    let hide = MemoryUpdateInput {
        sensitive: Some(true),
        ..serde_json::from_value(json!({"memory_id": b})).unwrap()
    };
    queries::update_memory_with(&store, &hide, &StructuredFields::default()).unwrap();
    assert!(!contested::is_contested(&get(&store, &a)), "label dropped");
    assert!(!contested::is_contested(&get(&store, &b)));
    check_on_save(&store, &a);
    assert!(!contested::is_contested(&get(&store, &a)), "not re-marked");
}

#[test]
fn deleting_a_row_clears_its_partner() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (a, b) = pair(&store);
    queries::delete_memory(&store, &b).unwrap();
    assert!(!contested::is_contested(&get(&store, &a)));
}

fn brief_items(store: &Store<'_>) -> (Vec<String>, usize) {
    let request = ContextRequest {
        mode: Mode::Session,
        budget: 0,
        ..ContextRequest::default()
    };
    let Outcome::Brief(b) = context_brief::build(store, &request).unwrap() else {
        panic!("brief");
    };
    b.sections
        .iter()
        .filter(|s| s.name == "contested")
        .map(|s| (s.items.iter().map(|i| i.text.clone()).collect(), s.omitted))
        .next()
        .unwrap_or_default()
}

#[test]
fn the_brief_lists_contested_rows_up_to_the_cap() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    assert!(brief_items(&store).0.is_empty(), "no section when none");
    pair(&store);
    let (items, omitted) = brief_items(&store);
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|t| t.contains("contested with")));
    assert_eq!(omitted, 0);

    decision(&store, "Use Memcached for the session store", &[]);
    decision(&store, "Use Valkey for the session store", &[]);
    let (items, omitted) = brief_items(&store);
    assert_eq!(items.len(), contested::BRIEF_CAP);
    assert!(omitted >= 1);
}

#[test]
fn quarantining_a_row_releases_its_partner() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (a, b) = pair(&store);
    let hold = MemoryUpdateInput {
        metadata: Some(json!({"rationale": "x", "quarantined": true})),
        ..serde_json::from_value(json!({"memory_id": b})).unwrap()
    };
    queries::update_memory_with(&store, &hold, &StructuredFields::default()).unwrap();
    assert!(!contested::is_contested(&get(&store, &a)));
}

#[test]
fn resolving_one_side_as_superseded_releases_the_other() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (a, b) = pair(&store);
    let c = decision(
        &store,
        "Use Valkey for the session store unrelatedly zzz",
        &[],
    );
    remind_me_core::resolve::resolve_memory_superseded_by(&store, &a, "superseded", None, &c)
        .unwrap();
    assert!(!contested::partners(&get(&store, &b)).contains(&a));
}

#[test]
fn a_dismiss_in_a_quarantining_update_is_remembered() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (a, b) = pair(&store);
    let both = MemoryUpdateInput {
        metadata: Some(json!({"rationale": "x", "quarantined": true, "contested_with": []})),
        ..serde_json::from_value(json!({"memory_id": b})).unwrap()
    };
    queries::update_memory_with(&store, &both, &StructuredFields::default()).unwrap();
    assert!(!contested::is_contested(&get(&store, &a)));
    let kept = get(&store, &a).metadata["contested_dismissed"].clone();
    assert_eq!(kept, json!([b]));
}
