//! Decision numbers assigned on write: legacy per-project refs (pack
//! D192, D193) and the global log from D1001 (D205, D207 to D210).

use remind_me_core::db::memories::Memories;
use remind_me_core::db::queries;
use remind_me_core::db::{Store, StoreError};
use remind_me_core::kinds::StructuredFields;
use remind_me_core::models::{
    MemoryClassification, MemoryUpdateInput, ReclassifyInput, UpdateOutcome,
};
use remind_me_core::project::{self, ClaimValue, SetInput, Stage, Status};
use remind_me_core::{Database, Memory, MemoryAddInput};
use serde_json::{json, Value};

/// Register `name` in the project registry (ADR-0027), as a person would.
fn register(store: &Store<'_>, name: &str) {
    project::set(
        store,
        &SetInput {
            project: name.into(),
            claims: vec![
                ClaimValue::Stage(Stage::Built),
                ClaimValue::Status(Status::Active),
            ],
            evidence: Vec::new(),
            because: Some(format!("{name} is a project in this test")),
            confirmed_by: "human".into(),
            proposal: None,
        },
    )
    .unwrap();
}

fn add(
    store: &Store<'_>,
    memory_type: &str,
    project: &str,
    metadata: Value,
) -> Result<Memory, StoreError> {
    let input = MemoryAddInput {
        content: format!("decision in {project}"),
        project: Some(project.to_string()),
        metadata,
        extract: false,
        ..Default::default()
    };
    let fields = StructuredFields {
        memory_type: Some(memory_type.to_string()),
        ..Default::default()
    };
    queries::add_memory_with(store, input, &fields)
}

/// A decision with every key a numbered write needs.
fn decision(store: &Store<'_>, project: &str, reference: &str) -> Result<Memory, StoreError> {
    add(
        store,
        "decision",
        project,
        json!({ "rationale": "r", "tag": "stated", "source": "card #1", "decision_ref": reference }),
    )
}

fn reference(memory: &Memory) -> &str {
    memory.metadata["decision_ref"].as_str().unwrap()
}

fn refusal<T: std::fmt::Debug>(result: Result<T, StoreError>) -> String {
    match result {
        Err(StoreError::Invalid(message)) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn rows(store: &Store<'_>) -> usize {
    Memories::new(store)
        .ever_holding("decision_ref")
        .unwrap()
        .len()
}

/// An update of `id` changing only what is given.
fn edit(id: &str) -> MemoryUpdateInput {
    MemoryUpdateInput {
        memory_id: id.to_string(),
        content: None,
        category: None,
        tags: None,
        metadata: None,
        sensitive: None,
        clear_superseded: false,
        project: None,
        if_version: None,
    }
}

fn update(
    store: &Store<'_>,
    id: &str,
    metadata: Option<Value>,
    kind: Option<&str>,
) -> Result<UpdateOutcome, StoreError> {
    let input = MemoryUpdateInput {
        metadata,
        ..edit(id)
    };
    let fields = StructuredFields {
        memory_type: kind.map(str::to_string),
        ..Default::default()
    };
    queries::update_memory_with(store, &input, &fields)
}

fn stored(store: &Store<'_>, id: &str) -> Memory {
    queries::get_memory_by_id(store, id).unwrap().unwrap()
}

#[test]
fn next_numbers_one_sequence_across_projects() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    register(&store, "a");
    register(&store, "b");

    assert_eq!(reference(&decision(&store, "a", "D443").unwrap()), "D443");
    assert_eq!(reference(&decision(&store, "a", "next").unwrap()), "D1001");
    assert_eq!(reference(&decision(&store, "b", "next").unwrap()), "D1002");
    assert_eq!(reference(&decision(&store, "a", "next").unwrap()), "D1003");
    // A legacy number is still checked per project.
    assert_eq!(reference(&decision(&store, "b", "D443").unwrap()), "D443");
    assert!(refusal(decision(&store, "a", "D443")).contains("is taken in a"));
}

#[test]
fn legacy_d999_and_global_d1001_give_d1002() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    register(&store, "a");
    decision(&store, "a", "D999").unwrap();
    assert_eq!(reference(&decision(&store, "a", "next").unwrap()), "D1001");
    assert_eq!(reference(&decision(&store, "a", "next").unwrap()), "D1002");
}

#[test]
fn a_superseded_or_resolved_decision_keeps_its_number_taken() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    register(&store, "a");
    decision(&store, "a", "next").unwrap();
    let second = decision(&store, "a", "next").unwrap();
    let input = MemoryAddInput {
        content: "replaces D1002".into(),
        project: Some("a".into()),
        metadata: json!({ "rationale": "r", "tag": "stated", "source": "s", "decision_ref": "next" }),
        supersedes: vec![second.id.clone()],
        extract: false,
        ..Default::default()
    };
    let fields = StructuredFields {
        memory_type: Some("decision".into()),
        ..Default::default()
    };
    let third = queries::add_memory_with(&store, input, &fields).unwrap();
    assert_eq!(reference(&third), "D1003");
    // A store that doesn't sync removes a deleted row outright, so only a
    // tombstone (a syncing store) keeps its number (D196); the conformance
    // check `ever_holding_reads_every_type_and_tombstones` covers that.
    assert!(queries::delete_memory(&store, &third.id).unwrap());
    assert_eq!(reference(&decision(&store, "a", "next").unwrap()), "D1003");
}

#[test]
fn an_explicit_global_number_is_refused_on_add_with_nothing_written() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    register(&store, "a");
    for (kind, metadata) in [
        (
            "decision",
            json!({ "rationale": "r", "decision_ref": "D1001" }),
        ),
        (
            "decision",
            json!({ "rationale": "r", "decision_ref": "D1001b" }),
        ),
        ("fact", json!({ "decision_ref": "D5000" })),
        ("fact", json!({ "question_ref": "Q1001" })),
    ] {
        assert!(
            refusal(add(&store, kind, "a", metadata)).contains("is a global number"),
            "{kind}"
        );
    }
    assert_eq!(rows(&store), 0);
}

#[test]
fn next_is_refused_off_a_decision_and_writes_nothing() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    register(&store, "a");
    let fact = add(&store, "fact", "a", json!({ "decision_ref": "next" }));
    assert!(refusal(fact).contains("only for memory_type decision"));
    assert_eq!(reference(&decision(&store, "a", "next").unwrap()), "D1001");
}

#[test]
fn a_numbered_write_needs_a_registered_project_and_stores_its_canonical_name() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    assert_eq!(
        refusal(decision(&store, "nowhere", "next")),
        "register nowhere first: `remind_me_project` needs a claim with cited evidence, confirmed by a person"
    );
    assert_eq!(rows(&store), 0);

    register(&store, "Rusty-Remind-Me");
    let saved = decision(&store, "rusty-remind-me", "next").unwrap();
    assert_eq!(saved.project.as_deref(), Some("Rusty-Remind-Me"));
    // A legacy or ref-less decision is not checked and keeps its spelling.
    let legacy = decision(&store, "rusty-remind-me", "D7").unwrap();
    assert_eq!(legacy.project.as_deref(), Some("rusty-remind-me"));
    assert!(decision(&store, "nowhere", "D7").is_ok());
}

#[test]
fn a_numbered_decision_needs_a_known_tag_and_a_source() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    register(&store, "a");
    let numbered = |metadata: Value| add(&store, "decision", "a", metadata);
    assert!(refusal(numbered(
        json!({ "rationale": "r", "tag": "maybe", "source": "s", "decision_ref": "next" })
    ))
    .contains("tag must be stated, default or agreed"));
    assert!(refusal(numbered(
        json!({ "rationale": "r", "tag": "stated", "decision_ref": "next" })
    ))
    .contains("needs metadata.source"));
    assert_eq!(rows(&store), 0);
    // Normalised first: `[Agreed]` passes, and so does a folded source_message.
    let saved = numbered(json!({
        "rationale": "r", "tag": "[Agreed]", "source_message": "cmsg_1", "decision_ref": "next"
    }))
    .unwrap();
    assert_eq!(saved.metadata["tag"], "agreed");
    assert_eq!(saved.metadata["source"], "cmsg_1");
    // Unnumbered decisions keep today's behaviour: nothing refused.
    assert!(numbered(json!({ "rationale": "r", "tag": "maybe" })).is_ok());
}

#[test]
fn other_ref_forms_are_stored_as_written() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    register(&store, "millwright");
    for _ in 0..2 {
        assert_eq!(
            reference(&decision(&store, "millwright", "entry-rule").unwrap()),
            "entry-rule"
        );
    }
    assert_eq!(
        reference(&decision(&store, "millwright", "next").unwrap()),
        "D1001"
    );
}

#[test]
fn a_decision_tag_and_source_are_normalised_on_add() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let saved = add(
        &store,
        "decision",
        "a",
        json!({ "rationale": "r", "tag": "[stated]", "source_message": "cmsg_1" }),
    )
    .unwrap();
    assert_eq!(saved.metadata["tag"], "stated");
    assert_eq!(saved.metadata["source"], "cmsg_1");
    assert!(saved.metadata.get("source_message").is_none());
}

#[test]
fn a_padded_spelling_of_a_held_legacy_number_is_refused_with_nothing_written() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let legacy = decision(&store, "a", "D012").unwrap();

    assert!(refusal(decision(&store, "a", "D12")).contains(&legacy.id));
    assert_eq!(rows(&store), 1, "the refused add wrote a row");
    assert_eq!(reference(&decision(&store, "a", "D12b").unwrap()), "D12b");
}

#[test]
fn an_update_keeps_an_issued_number_and_its_kind() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    register(&store, "a");
    let numbered = decision(&store, "a", "next").unwrap();

    // Replacing metadata without the ref keeps the issued one.
    let replaced = json!({ "rationale": "new", "tag": "stated", "source": "s" });
    assert!(matches!(
        update(&store, &numbered.id, Some(replaced), None).unwrap(),
        UpdateOutcome::Updated(_)
    ));
    let after = stored(&store, &numbered.id);
    assert_eq!(reference(&after), "D1001");
    assert_eq!(after.metadata["rationale"], "new");

    for metadata in [
        json!({ "rationale": "r", "tag": "stated", "source": "s", "decision_ref": "" }),
        json!({ "rationale": "r", "tag": "stated", "source": "s", "decision_ref": "D1002" }),
    ] {
        assert!(refusal(update(&store, &numbered.id, Some(metadata), None))
            .contains("an update cannot change or clear it"));
    }
    assert!(refusal(update(&store, &numbered.id, None, Some("fact")))
        .contains("a row holding one stays a decision"));
    // Every refusal left the row as it was.
    assert_eq!(
        stored(&store, &numbered.id).memory_type.as_deref(),
        Some("decision")
    );
    assert_eq!(reference(&decision(&store, "a", "next").unwrap()), "D1002");
}

#[test]
fn an_update_of_a_numbered_row_is_rechecked() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    register(&store, "a");
    let numbered = decision(&store, "a", "next").unwrap();
    let change = |metadata: Value| update(&store, &numbered.id, Some(metadata), None);
    assert!(refusal(change(
        json!({ "rationale": "r", "tag": "maybe", "source": "s" })
    ))
    .contains("tag must be stated"));
    assert!(refusal(change(
        json!({ "rationale": "r", "tag": "stated", "source": " " })
    ))
    .contains("needs metadata.source"));
    let moved = MemoryUpdateInput {
        project: Some("unregistered".into()),
        ..edit(&numbered.id)
    };
    assert!(refusal(queries::update_memory(&store, &moved)).contains("register unregistered first"));
    assert_eq!(stored(&store, &numbered.id).project.as_deref(), Some("a"));
}

#[test]
fn an_update_never_gives_a_row_a_global_number() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let legacy = decision(&store, "a", "D7").unwrap();
    let fact = add(&store, "fact", "a", json!({})).unwrap();
    for id in [&legacy.id, &fact.id] {
        let metadata = json!({ "rationale": "r", "decision_ref": "D1001" });
        assert!(refusal(update(&store, id, Some(metadata), None)).contains("is a global number"));
    }
    // A legacy row keeps today's update behaviour: its ref may change.
    let respelled = json!({ "rationale": "r", "decision_ref": "D8" });
    update(&store, &legacy.id, Some(respelled), Some("fact")).unwrap();
    assert_eq!(reference(&stored(&store, &legacy.id)), "D8");
}

#[test]
fn reclassify_refuses_to_retype_a_numbered_row_only() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    register(&store, "a");
    let numbered = decision(&store, "a", "next").unwrap();
    let legacy = decision(&store, "a", "D7").unwrap();
    let input = ReclassifyInput {
        classifications: vec![
            MemoryClassification {
                memory_id: numbered.id.clone(),
                memory_type: "fact".into(),
            },
            MemoryClassification {
                memory_id: numbered.id.clone(),
                memory_type: "decision".into(),
            },
            MemoryClassification {
                memory_id: legacy.id.clone(),
                memory_type: "fact".into(),
            },
        ],
    };
    let result = queries::reclassify_memories(&store, &input).unwrap();
    assert_eq!(result.refused, vec![numbered.id.clone()]);
    assert_eq!(result.updated, 2);
    assert_eq!(
        stored(&store, &numbered.id).memory_type.as_deref(),
        Some("decision")
    );
    assert_eq!(
        stored(&store, &legacy.id).memory_type.as_deref(),
        Some("fact")
    );
}

#[test]
fn a_retyped_global_row_still_blocks_reuse() {
    // Written below the write paths, as a sync or an old build might have.
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    register(&store, "a");
    let mut row =
        remind_me_core::db::memories::NewMemory::new("mem_old", "x", "2026-12-01T00:00:00Z");
    row.memory_type = "fact".into();
    row.metadata = json!({ "decision_ref": "D1009" });
    Memories::new(&store).insert(&row).unwrap();
    assert_eq!(reference(&decision(&store, "a", "next").unwrap()), "D1010");
}

#[test]
fn becoming_a_decision_checks_the_stored_answers() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let fact = add(
        &store,
        "fact",
        "a",
        json!({ "rationale": "r", "answers": ["Q1002"] }),
    )
    .unwrap();
    assert_eq!(
        refusal(update(&store, &fact.id, None, Some("decision"))),
        "answers names Q1002, which no question holds"
    );
    let input = ReclassifyInput {
        classifications: vec![MemoryClassification {
            memory_id: fact.id.clone(),
            memory_type: "decision".into(),
        }],
    };
    let result = queries::reclassify_memories(&store, &input).unwrap();
    assert_eq!(result.refused, vec![fact.id.clone()]);
    assert_eq!(
        stored(&store, &fact.id).memory_type.as_deref(),
        Some("fact")
    );
    // A type-only edit that keeps the kind never revalidates (pack D86).
    update(&store, &fact.id, None, Some("fact")).unwrap();
}
