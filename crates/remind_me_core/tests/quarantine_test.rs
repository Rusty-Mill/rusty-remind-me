//! Writer trust tiers and quarantine through the store (card #1442, D202,
//! D203): what search, listings and edits do with a held memory, and how the
//! tier weight orders otherwise equal hits.

#[path = "../src/test_env.rs"]
mod test_env;

use remind_me_core::context::WRITTEN_BY_ENV;
use remind_me_core::db::memories::{Memories, NewMemory};
use remind_me_core::db::queries::{
    get_memory_by_id, list_memories, search_memories, update_memory,
};
use remind_me_core::db::{Store, StoreError};
use remind_me_core::quarantine::{is_quarantined, release_memory, CAPTURE_REASON, RELEASE_REFUSED};
use remind_me_core::{Database, MemoryListInput, MemorySearchInput, MemoryUpdateInput};
use serde_json::{json, Value};
use std::sync::Mutex;

/// Guards `REMIND_ME_WRITTEN_BY` and `REMIND_ME_CLIENT`: every test here
/// writes, and a write is stamped from them.
static ENV: Mutex<()> = Mutex::new(());

fn seed(
    store: &Store<'_>,
    id: &str,
    content: &str,
    written_by: &str,
    client: &str,
    metadata: Value,
) {
    let now = chrono::Utc::now().to_rfc3339();
    Memories::new(store)
        .insert(&NewMemory {
            written_by: written_by.to_string(),
            client: client.to_string(),
            metadata,
            ..NewMemory::new(id, content, &now)
        })
        .unwrap();
}

fn search(store: &Store<'_>, query: &str, include_quarantined: bool) -> Vec<String> {
    let input = MemorySearchInput {
        query: query.to_string(),
        include_dormant: true,
        token_budget: 100_000,
        include_quarantined,
        ..Default::default()
    };
    search_memories(store, &input)
        .unwrap()
        .into_iter()
        .map(|r| r.memory.id)
        .collect()
}

fn set_metadata(store: &Store<'_>, id: &str, metadata: Value) -> remind_me_core::db::Result<()> {
    let input: MemoryUpdateInput =
        serde_json::from_value(json!({"memory_id": id, "metadata": metadata})).unwrap();
    update_memory(store, &input).map(|_| ())
}

fn metadata(store: &Store<'_>, id: &str) -> Value {
    get_memory_by_id(store, id).unwrap().unwrap().metadata
}

#[test]
fn search_and_listings_leave_held_memories_out() {
    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    seed(
        &store,
        "mem_ok",
        "wombat burrow survey",
        "model",
        "claude-code/2",
        json!({}),
    );
    seed(
        &store,
        "mem_held",
        "wombat burrow rumour",
        "model",
        "claude-code/2",
        json!({"quarantined": true}),
    );

    assert_eq!(search(&store, "wombat", false), vec!["mem_ok"]);
    let mut both = search(&store, "wombat", true);
    both.sort();
    assert_eq!(both, vec!["mem_held", "mem_ok"]);

    let listed = list_memories(&store, &MemoryListInput::default()).unwrap();
    assert_eq!(listed.total, 1, "COUNT agrees with the page");
    assert_eq!(listed.memories[0].id, "mem_ok");

    // `get` by id still returns it, with the flag and a server record.
    let held = metadata(&store, "mem_held");
    assert!(is_quarantined(&held));
    assert_eq!(held["quarantine"]["by"], "model");
}

#[test]
fn capture_token_writes_are_held_but_dialogs_are_not() {
    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let pin = "remind-me-capture-token/0";
    seed(
        &store,
        "mem_cap",
        "a decision from a hosted session",
        "hook",
        pin,
        json!({}),
    );
    let now = chrono::Utc::now().to_rfc3339();
    Memories::new(&store)
        .insert(&NewMemory {
            category: "dialog".to_string(),
            client: pin.to_string(),
            ..NewMemory::new("mem_dialog", "user: hello", &now)
        })
        .unwrap();

    let cap = metadata(&store, "mem_cap");
    assert!(is_quarantined(&cap));
    assert_eq!(cap["quarantine"]["reason"], CAPTURE_REASON);
    assert_eq!(cap["quarantine"]["by"], "capture-token");
    assert!(!is_quarantined(&metadata(&store, "mem_dialog")));
}

#[test]
fn a_bad_flag_is_refused_at_write() {
    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let now = chrono::Utc::now().to_rfc3339();
    let err = Memories::new(&store)
        .insert(&NewMemory {
            metadata: json!({"quarantined": "yes"}),
            ..NewMemory::new("mem_bad", "text", &now)
        })
        .unwrap_err();
    assert!(matches!(err, StoreError::Invalid(_)), "{err:?}");
}

#[test]
fn only_a_person_releases_and_a_replacement_keeps_the_hold() {
    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    seed(
        &store,
        "mem_q",
        "platypus egg count",
        "hook",
        "claude-code/2",
        json!({}),
    );

    test_env::set_var(WRITTEN_BY_ENV, "model");
    set_metadata(
        &store,
        "mem_q",
        json!({"quarantined": true, "quarantine": {"reason": "odd"}}),
    )
    .unwrap();
    let held = metadata(&store, "mem_q");
    assert_eq!(held["quarantine"]["reason"], "odd");

    // Leaving the keys out is not a release.
    set_metadata(&store, "mem_q", json!({"note": "x"})).unwrap();
    assert!(is_quarantined(&metadata(&store, "mem_q")));
    assert_eq!(metadata(&store, "mem_q")["note"], "x");

    // A model cannot release, either by update or by the release call.
    let err = set_metadata(&store, "mem_q", json!({"quarantined": false})).unwrap_err();
    assert!(err.to_string().contains(RELEASE_REFUSED), "{err}");
    assert!(release_memory(&store, "mem_q").is_err());
    assert!(search(&store, "platypus", false).is_empty());

    test_env::set_var(WRITTEN_BY_ENV, "human");
    let released = release_memory(&store, "mem_q").unwrap().unwrap();
    test_env::remove_var(WRITTEN_BY_ENV);
    assert!(!is_quarantined(&released.metadata));
    assert_eq!(released.metadata["quarantine"]["released_by"], "human");
    assert_eq!(released.metadata["note"], "x");
    assert_eq!(search(&store, "platypus", false), vec!["mem_q"]);

    // Releasing what is not held is refused; a missing id is None.
    assert!(release_memory(&store, "mem_q").is_err());
    assert!(release_memory(&store, "mem_none").unwrap().is_none());
}

#[test]
fn a_higher_tier_outranks_an_otherwise_equal_hit() {
    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    seed(
        &store,
        "mem_hook",
        "echidna spine length",
        "hook",
        "claude-code/2",
        json!({}),
    );
    seed(
        &store,
        "mem_human",
        "echidna spine length",
        "human",
        "claude-code/2",
        json!({}),
    );
    seed(
        &store,
        "mem_import",
        "echidna spine length",
        "importer:x",
        "claude-code/2",
        json!({}),
    );
    assert_eq!(
        search(&store, "echidna", false),
        vec!["mem_human", "mem_hook", "mem_import"]
    );
}

#[test]
fn facts_from_a_capture_token_session_are_held_and_supersede_nothing() {
    use remind_me_core::capture::decompose;
    use remind_me_core::quarantine::DERIVED_REASON;
    use remind_me_core::{AtomicFact, DecomposeInput};

    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());

    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let now = chrono::Utc::now().to_rfc3339();
    for (id, capture, client) in [
        ("mem_trusted_dialog", "cap_trusted", "claude-code/2"),
        ("mem_token_dialog", "cap_token", "remind-me-capture-token/0"),
    ] {
        Memories::new(&store)
            .insert(&NewMemory {
                category: "dialog".to_string(),
                client: client.to_string(),
                capture_id: Some(capture.to_string()),
                ..NewMemory::new(id, "user: where do you live", &now)
            })
            .unwrap();
    }
    let lives_in = |content: &str, object: &str| AtomicFact {
        content: content.to_string(),
        memory_type: None,
        extra_tags: vec![],
        subject: Some("Bailey".into()),
        predicate: Some("lives_in".into()),
        object: Some(object.into()),
        entities: vec![],
        metadata: None,
    };
    let run = |capture: &str, fact: AtomicFact| {
        decompose(
            &store,
            &DecomposeInput {
                capture_id: capture.to_string(),
                facts: vec![fact],
                capture_revision: None,
            },
        )
        .unwrap()
        .unwrap()
    };

    let trusted = run("cap_trusted", lives_in("I live in Seattle", "Seattle"));
    assert!(!is_quarantined(&metadata(&store, &trusted.fact_ids[0])));

    let planted = run("cap_token", lives_in("I moved to Nowhere", "Nowhere"));
    assert!(planted.superseded_ids.is_empty());
    let held = metadata(&store, &planted.fact_ids[0]);
    assert!(is_quarantined(&held));
    assert_eq!(held["quarantine"]["reason"], DERIVED_REASON);
    let kept = get_memory_by_id(&store, &trusted.fact_ids[0])
        .unwrap()
        .unwrap();
    assert!(kept.superseded_by.is_none());
}

#[test]
fn expansions_leave_held_memories_out_unless_asked() {
    use remind_me_core::db::queries::{add_memory, search_with_expansions};
    use remind_me_core::{EntityInput, MemoryAddInput};

    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());

    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let add = |content: &str, metadata: Value| {
        add_memory(
            &store,
            MemoryAddInput {
                content: content.to_string(),
                category: "fact".into(),
                source: "manual".into(),
                metadata,
                entities: vec![EntityInput {
                    name: "Tasmania".into(),
                    kind: None,
                    aliases: vec![],
                }],
                ..Default::default()
            },
        )
        .unwrap()
        .id
    };
    add("quokka sighting", json!({}));
    let held = add("unrelated wording entirely", json!({"quarantined": true}));
    let open = add("other plain words", json!({}));
    for (id, index, metadata) in [
        ("mem_c0", 0, json!({})),
        ("mem_c1", 1, json!({"quarantined": true})),
    ] {
        Memories::new(&store)
            .insert(&NewMemory {
                doc_id: Some("doc".into()),
                chunk_index: Some(index),
                metadata,
                ..NewMemory::new(id, format!("bilby chunk {index}"), "2026-01-01T00:00:00Z")
            })
            .unwrap();
    }

    let expanded = |query: &str, include_quarantined: bool| {
        let input = MemorySearchInput {
            query: query.to_string(),
            include_dormant: true,
            token_budget: 100_000,
            expand_entities: true,
            include_neighbors: true,
            include_quarantined,
            ..Default::default()
        };
        search_with_expansions(&store, &input).unwrap()
    };
    let ids = |items: Option<Vec<remind_me_core::expansion::RelatedMemory>>| -> Vec<String> {
        let mut ids: Vec<String> = items.unwrap().into_iter().map(|m| m.id).collect();
        ids.sort();
        ids
    };

    assert_eq!(
        ids(expanded("quokka", false).related_via_entities),
        vec![open.clone()]
    );
    let mut both = vec![held, open];
    both.sort();
    assert_eq!(ids(expanded("quokka", true).related_via_entities), both);
    assert!(ids(expanded("bilby", false).related_via_neighbors).is_empty());
}

#[test]
fn a_revert_keeps_the_hold() {
    use remind_me_core::history::{history, revert};

    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    seed(
        &store,
        "mem_r",
        "numbat diet",
        "model",
        "claude-code/2",
        json!({}),
    );
    test_env::set_var(WRITTEN_BY_ENV, "model");
    set_metadata(&store, "mem_r", json!({"quarantined": true})).unwrap();
    let before_hold = history(&store, "mem_r", 10).unwrap();
    let revision = before_hold.last().unwrap().id;

    // Back to the metadata it had before the hold: the hold stays.
    revert(&store, "mem_r", revision, None).unwrap();
    test_env::remove_var(WRITTEN_BY_ENV);
    let after = metadata(&store, "mem_r");
    assert!(is_quarantined(&after), "{after}");
    assert_eq!(after["quarantine"]["by"], "model");
    assert!(search(&store, "numbat", false).is_empty());
}

#[test]
fn a_held_fact_is_no_promotion_evidence() {
    use remind_me_core::promotion::{promote, PromotionError};
    use remind_me_core::{PromoteInput, Rung, FACT_CATEGORY};

    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());

    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let now = chrono::Utc::now().to_rfc3339();
    for (id, metadata) in [
        ("mem_f1", json!({})),
        ("mem_f2", json!({"quarantined": true})),
    ] {
        Memories::new(&store)
            .insert(&NewMemory {
                category: FACT_CATEGORY.to_string(),
                metadata,
                ..NewMemory::new(id, "kakapo nests on islands", &now)
            })
            .unwrap();
    }
    let err = promote(
        &store,
        &PromoteInput {
            rung: Rung::FactToScenario,
            source_ids: vec!["mem_f1".into(), "mem_f2".into()],
            content: "Kakapo nest on islands".into(),
            refreshes: None,
        },
    )
    .unwrap_err();
    assert!(
        matches!(err, PromotionError::HeldSource(ref id) if id == "mem_f2"),
        "{err}"
    );
}

#[test]
fn a_capture_token_refresh_holds_the_summary_again() {
    use remind_me_core::sync::CLIENT_ENV;
    use remind_me_core::transcript::{capture_transcript, TranscriptRequest};

    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let line = |text: &str| {
        json!({
            "type": "assistant",
            "uuid": format!("u-{text}"),
            "parentUuid": "00000000-0000-0000-0000-000000000000",
            "sessionId": "sess_q",
            "timestamp": "2026-08-10T12:00:00Z",
            "cwd": "/home/user/project",
            "message": {"role": "assistant", "content": [{"type": "text", "text": text}]}
        })
        .to_string()
    };
    let request = TranscriptRequest {
        session_id: "sess_q",
        cwd: None,
        reason: Some("stop"),
        context: None,
    };
    let first = line("first answer");
    test_env::remove_var(CLIENT_ENV);
    let made = capture_transcript(&store, &first, &request).unwrap();
    assert!(!is_quarantined(&metadata(&store, &made.summary_id)));

    test_env::set_var(CLIENT_ENV, "remind-me-capture-token/0");
    let grown = format!("{first}\n{}", line("second answer"));
    let refreshed = capture_transcript(&store, &grown, &request);
    test_env::remove_var(CLIENT_ENV);
    let refreshed = refreshed.unwrap();
    assert_eq!(refreshed.summary_id, made.summary_id);
    let held = metadata(&store, &made.summary_id);
    assert!(is_quarantined(&held), "{held}");
    assert_eq!(held["quarantine"]["reason"], CAPTURE_REASON);
}

#[test]
fn the_paged_api_search_leaves_held_memories_out() {
    use remind_me_core::db::queries::search_paginated;
    use remind_me_core::SearchPageInput;

    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    seed(
        &store,
        "mem_open",
        "dingo howl",
        "model",
        "claude-code/2",
        json!({}),
    );
    seed(
        &store,
        "mem_held",
        "dingo howl",
        "model",
        "claude-code/2",
        json!({"quarantined": true}),
    );
    let page = search_paginated(
        &store,
        &SearchPageInput {
            query: "dingo".into(),
            category: None,
            tags: None,
            entity: None,
            chips: Default::default(),
            limit: 10,
            offset: 0,
        },
    )
    .unwrap();
    assert_eq!(page.total, 1, "the count agrees with the page");
    assert_eq!(page.memories[0].id, "mem_open");
}

#[test]
fn an_annotated_held_fact_supersedes_nothing() {
    use remind_me_core::db::queries::annotate_memories;
    use remind_me_core::{AnnotateInput, MemoryAnnotation};

    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let now = chrono::Utc::now().to_rfc3339();
    Memories::new(&store)
        .insert(&NewMemory {
            category: "fact".into(),
            subject: Some("Bailey".into()),
            predicate: Some("lives_in".into()),
            object: Some("Seattle".into()),
            ..NewMemory::new("mem_true", "Bailey lives in Seattle", &now)
        })
        .unwrap();
    seed(
        &store,
        "mem_held",
        "Bailey moved",
        "model",
        "claude-code/2",
        json!({"quarantined": true}),
    );
    let result = annotate_memories(
        &store,
        &AnnotateInput {
            annotations: vec![MemoryAnnotation {
                memory_id: "mem_held".into(),
                subject: Some("Bailey".into()),
                predicate: Some("lives_in".into()),
                object: Some("Nowhere".into()),
                entities: vec![],
            }],
        },
    )
    .unwrap();
    assert_eq!(result.annotated, 1, "{:?}", result.errors);
    assert!(result.results.iter().all(|a| a.superseded_ids.is_empty()));
    let kept = get_memory_by_id(&store, "mem_true").unwrap().unwrap();
    assert!(kept.superseded_by.is_none());
}

#[test]
fn every_edit_path_keeps_the_hold() {
    use remind_me_core::db::memories::MemoryEdit;

    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    seed(
        &store,
        "mem_log",
        "work log",
        "hook",
        "claude-code/2",
        json!({"quarantined": true}),
    );
    let before = metadata(&store, "mem_log");
    // As a work-log refresh does: fresh metadata straight to the store.
    Memories::new(&store)
        .apply_edit(
            "mem_log",
            &MemoryEdit {
                metadata: Some(json!({"work_log": "x"})),
                ..MemoryEdit::at(chrono::Utc::now().to_rfc3339())
            },
        )
        .unwrap();
    let after = metadata(&store, "mem_log");
    assert!(is_quarantined(&after), "{after}");
    assert_eq!(after["quarantine"], before["quarantine"]);
    assert_eq!(after["work_log"], "x");

    test_env::set_var(WRITTEN_BY_ENV, "model");
    let refused = Memories::new(&store).apply_edit(
        "mem_log",
        &MemoryEdit {
            metadata: Some(json!({"quarantined": false})),
            ..MemoryEdit::at(chrono::Utc::now().to_rfc3339())
        },
    );
    test_env::remove_var(WRITTEN_BY_ENV);
    assert!(
        matches!(refused, Err(StoreError::Invalid(_))),
        "{refused:?}"
    );
}
