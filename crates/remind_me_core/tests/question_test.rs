//! The question kind and a decision's `answers` (D205 (2), D208 (4)).

use remind_me_core::db::queries;
use remind_me_core::db::{Store, StoreError};
use remind_me_core::kinds::StructuredFields;
use remind_me_core::project::{self, ClaimValue, SetInput, Stage, Status};
use remind_me_core::{Database, Memory, MemoryAddInput};
use serde_json::{json, Value};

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
    project: Option<&str>,
    metadata: Value,
    outcome: Option<&str>,
) -> Result<Memory, StoreError> {
    let input = MemoryAddInput {
        content: "Should numbers be global?".into(),
        project: project.map(str::to_string),
        metadata,
        extract: false,
        ..Default::default()
    };
    let fields = StructuredFields {
        memory_type: Some(memory_type.to_string()),
        outcome: outcome.map(str::to_string),
        ..Default::default()
    };
    queries::add_memory_with(store, input, &fields)
}

fn question(store: &Store<'_>, metadata: Value) -> Result<Memory, StoreError> {
    add(store, "question", Some("a"), metadata, None)
}

fn refusal(result: Result<Memory, StoreError>) -> String {
    match result {
        Err(StoreError::Invalid(message)) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn next_numbers_questions_from_q1001_on_their_own_sequence() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    register(&store, "a");
    let first = question(&store, json!({ "blocking": "y", "question_ref": "next" })).unwrap();
    assert_eq!(first.metadata["question_ref"], "Q1001");
    let decision = add(
        &store,
        "decision",
        Some("a"),
        json!({ "rationale": "r", "tag": "stated", "source": "s", "decision_ref": "next" }),
        None,
    )
    .unwrap();
    assert_eq!(decision.metadata["decision_ref"], "D1001");
    let second = question(&store, json!({ "blocking": false, "question_ref": "next" })).unwrap();
    assert_eq!(second.metadata["question_ref"], "Q1002");
    assert_eq!(second.metadata["blocking"], "n", "a bool is normalised");
}

#[test]
fn a_question_needs_blocking_and_a_project() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    assert!(refusal(question(&store, json!({}))).contains("`blocking` is required"));
    assert!(refusal(question(&store, json!({ "blocking": "maybe" }))).contains("`blocking`"));
    assert!(
        refusal(question(&store, json!({ "blocking": "y", "options": 3 })))
            .contains("`options` must be a string")
    );
    // A local add takes its project from the directory, so the missing-
    // project refusal is covered by the forwarded-call test in remind_me_mcp.
    // Tag and source are decision checks: an unregistered project is
    // refused only once the question asks for a number.
    question(&store, json!({ "blocking": "n", "recommend": "yes" })).unwrap();
    assert!(refusal(question(
        &store,
        json!({ "blocking": "n", "question_ref": "next" })
    ))
    .contains("register a first"));
}

#[test]
fn question_ref_next_is_refused_off_a_question() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    register(&store, "a");
    assert_eq!(
        refusal(add(
            &store,
            "fact",
            Some("a"),
            json!({ "question_ref": "next" }),
            None
        )),
        "question_ref \"next\" is only for memory_type question"
    );
}

#[test]
fn a_question_takes_only_outcome_abandoned() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let done = add(
        &store,
        "question",
        Some("a"),
        json!({ "blocking": "y" }),
        Some("done"),
    );
    assert!(refusal(done).contains("a question takes only outcome `abandoned`"));
    add(
        &store,
        "question",
        Some("a"),
        json!({ "blocking": "y" }),
        Some("abandoned"),
    )
    .unwrap();

    let open = question(&store, json!({ "blocking": "y" })).unwrap();
    assert!(remind_me_core::resolve::resolve_memory(&store, &open.id, "done", None).is_err());
    assert!(
        remind_me_core::resolve::resolve_memory(&store, &open.id, "abandoned", None)
            .unwrap()
            .is_some()
    );
}

#[test]
fn answers_must_name_an_existing_global_question() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    register(&store, "a");
    let asked = question(&store, json!({ "blocking": "y", "question_ref": "next" })).unwrap();
    let decide = |answers: Value| {
        add(
            &store,
            "decision",
            Some("a"),
            json!({ "rationale": "r", "answers": answers }),
            None,
        )
    };
    assert_eq!(
        refusal(decide(json!(["Q1001", "Q1002"]))),
        "answers names Q1002, which no question holds"
    );
    assert!(refusal(decide(json!("Q1001"))).contains("must be an array of question refs"));
    assert_eq!(
        refusal(decide(json!(["a Q1002"]))),
        "answers names Q1002, which no question holds",
        "a project qualifier does not skip the check"
    );
    // Legacy entries are stored as written.
    let answered = decide(json!(["Q1001", "Q49", "rusty_term Q113"])).unwrap();
    assert_eq!(
        answered.metadata["answers"],
        json!(["Q1001", "Q49", "rusty_term Q113"])
    );
    assert!(queries::delete_memory(&store, &asked.id).unwrap());
    assert!(refusal(decide(json!(["Q1001"]))).contains("no question holds"));
}
