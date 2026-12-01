//! Decision numbers assigned on `remind_me_add` (pack D192, D193).

use remind_me_core::db::memories::Memories;
use remind_me_core::db::queries;
use remind_me_core::db::{Store, StoreError};
use remind_me_core::kinds::StructuredFields;
use remind_me_core::{Database, Memory, MemoryAddInput};
use serde_json::{json, Value};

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

fn decision(store: &Store<'_>, project: &str, reference: &str) -> Result<Memory, StoreError> {
    add(
        store,
        "decision",
        project,
        json!({ "rationale": "r", "decision_ref": reference }),
    )
}

fn reference(memory: &Memory) -> &str {
    memory.metadata["decision_ref"].as_str().unwrap()
}

fn refusal(result: Result<Memory, StoreError>) -> String {
    match result {
        Err(StoreError::Invalid(message)) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn next_numbers_each_project_on_its_own() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();

    assert_eq!(reference(&decision(&store, "a", "next").unwrap()), "D1");
    assert_eq!(reference(&decision(&store, "a", "D7").unwrap()), "D7");
    assert_eq!(reference(&decision(&store, "a", "next").unwrap()), "D8");
    assert_eq!(reference(&decision(&store, "b", "next").unwrap()), "D1");
}

#[test]
fn a_superseded_decision_keeps_its_number_taken() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let first = decision(&store, "a", "next").unwrap();
    let second = decision(&store, "a", "next").unwrap();
    let input = MemoryAddInput {
        content: "replaces D2".into(),
        project: Some("a".into()),
        metadata: json!({ "rationale": "r", "decision_ref": "next" }),
        supersedes: vec![second.id.clone()],
        extract: false,
        ..Default::default()
    };
    let fields = StructuredFields {
        memory_type: Some("decision".into()),
        ..Default::default()
    };
    let third = queries::add_memory_with(&store, input, &fields).unwrap();
    assert_eq!(reference(&third), "D3");
    // A store that doesn't sync removes a deleted row outright, so only a
    // tombstone (a syncing store) keeps its number; the conformance check
    // `ever_of_type_keeps_tombstones_and_live_of_type_does_not` covers that.
    assert!(queries::delete_memory(&store, &third.id).unwrap());
    assert_eq!(reference(&decision(&store, "a", "next").unwrap()), "D3");
    let taken = refusal(decision(&store, "a", "D2"));
    assert_eq!(
        taken,
        format!("D2 is taken in a by {}; pass \"next\"", second.id)
    );
    assert!(refusal(decision(&store, "a", "D1")).contains(&first.id));
}

#[test]
fn next_is_refused_off_a_decision_and_writes_nothing() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let fact = add(&store, "fact", "a", json!({ "decision_ref": "next" }));
    assert!(refusal(fact).contains("only for memory_type decision"));
    assert_eq!(reference(&decision(&store, "a", "next").unwrap()), "D1");
}

#[test]
fn other_ref_forms_are_stored_as_written() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    assert_eq!(
        reference(&decision(&store, "millwright", "entry-rule").unwrap()),
        "entry-rule"
    );
    assert_eq!(
        reference(&decision(&store, "millwright", "entry-rule").unwrap()),
        "entry-rule"
    );
    assert_eq!(
        reference(&decision(&store, "millwright", "next").unwrap()),
        "D1"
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
fn next_after_the_last_number_is_refused_with_nothing_written() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let last = format!("D{}", u32::MAX);
    decision(&store, "a", &last).unwrap();

    assert!(refusal(decision(&store, "a", "next")).contains("no D-number is left"));
    let decisions = Memories::new(&store).ever_of_type("decision").unwrap();
    assert_eq!(decisions.len(), 1, "the refused add wrote a row");
}

#[test]
fn a_padded_spelling_of_a_held_number_is_refused_with_nothing_written() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let legacy = decision(&store, "a", "D012").unwrap();

    assert!(refusal(decision(&store, "a", "D12")).contains(&legacy.id));
    let decisions = Memories::new(&store).ever_of_type("decision").unwrap();
    assert_eq!(decisions.len(), 1, "the refused add wrote a row");
    assert_eq!(reference(&decision(&store, "a", "D12b").unwrap()), "D12b");
}
