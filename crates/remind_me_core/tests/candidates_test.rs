//! Decision and question candidates (card #1878, D1192): held back, never
//! numbered, attributed by the server, deduplicated across held and dropped
//! rows, and selected by their own predicate.

use chrono::{Duration, Utc};
use remind_me_core::candidates::{
    add, due, key, mark_scanned, Added, Basis, CandidateInput, Kind, Skip, KEY, SCAN_CATEGORY,
};
use remind_me_core::capture::auto_capture;
use remind_me_core::db::queries;
use remind_me_core::db::Store;
use remind_me_core::testing;
use remind_me_core::{AutoCaptureInput, Database};
use serde_json::json;

const DIALOG: &str = "**user:** We will keep SQLite as the store for remind-me.\n\n\
    **assistant:** Recorded. Should the dashboard show a candidates list?";

fn capture(store: &Store<'_>, conversation: &str) -> String {
    auto_capture(
        store,
        &AutoCaptureInput {
            conversation: conversation.into(),
            summary: "a session".into(),
            title: String::new(),
            tags: vec![],
            category: "conversation".into(),
            metadata: json!({}),
            project: None,
        },
    )
    .unwrap()
    .capture_id
}

fn decision(capture_id: &str, content: &str, quote: &str) -> CandidateInput {
    CandidateInput {
        capture_id: capture_id.into(),
        kind: Kind::Decision,
        content: content.into(),
        quote: quote.into(),
        rationale: Some("one store is simpler".into()),
        blocking: None,
    }
}

fn written(added: Added) -> String {
    match added {
        Added::Written { id, .. } => id,
        other => panic!("expected a write, got {other:?}"),
    }
}

fn text(store: &Store<'_>, id: &str, column: &str) -> Option<String> {
    testing::memory_text(store, id, column).unwrap()
}

#[test]
fn a_candidate_is_held_unnumbered_and_points_at_its_dialog() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let cap = capture(&store, DIALOG);

    let added = add(
        &store,
        &decision(
            &cap,
            "Keep SQLite as remind-me's store",
            "keep SQLite as the store",
        ),
    )
    .unwrap();

    let Added::Written { id, basis } = added else {
        panic!("not written")
    };
    assert_eq!(
        basis,
        Basis::Stated,
        "a plain user turn of a trusted dialog"
    );
    let memory = queries::get_memory_by_id(&store, &id).unwrap().unwrap();
    assert_eq!(memory.memory_type.as_deref(), Some("decision"));
    assert_eq!(memory.metadata["quarantined"], true);
    assert_eq!(memory.metadata["basis"], "stated");
    assert_eq!(memory.metadata[KEY]["state"], "held");
    assert_eq!(memory.metadata[KEY]["capture_id"], cap);
    assert_eq!(memory.metadata[KEY]["turn"], 0);
    assert!(
        memory.metadata.get("decision_ref").is_none(),
        "only a person's keep numbers it"
    );
    assert!(
        memory.metadata.get("review").is_none(),
        "no review date while held"
    );
}

#[test]
fn an_assistant_span_or_a_missing_span_is_inferred() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let cap = capture(&store, DIALOG);

    let q = CandidateInput {
        capture_id: cap.clone(),
        kind: Kind::Question,
        content: "Should the dashboard show a candidates list?".into(),
        quote: "Should the dashboard show a candidates list?".into(),
        rationale: None,
        blocking: Some(false),
    };
    let Added::Written { id, basis } = add(&store, &q).unwrap() else {
        panic!("not written")
    };
    assert_eq!(basis, Basis::Inferred);
    let memory = queries::get_memory_by_id(&store, &id).unwrap().unwrap();
    assert_eq!(memory.memory_type.as_deref(), Some("question"));
    assert_eq!(memory.metadata["blocking"], "n");
    assert!(memory.metadata.get("question_ref").is_none());
}

#[test]
fn the_same_claim_is_not_written_twice_and_a_dropped_one_stays_dropped() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let cap = capture(&store, DIALOG);
    let first = written(
        add(
            &store,
            &decision(&cap, "Keep SQLite as remind-me's store", "keep SQLite"),
        )
        .unwrap(),
    );

    // A rescan that cuts its quote differently still repeats the claim.
    let again = add(
        &store,
        &decision(
            &cap,
            "Keep SQLite as remind-me's store",
            "SQLite as the store for remind-me",
        ),
    )
    .unwrap();
    assert_eq!(again, Added::Skipped(Skip::AlreadyCandidate(first.clone())));

    // A person drops it: the row stays, marked, and is never proposed again.
    let mut metadata = queries::get_memory_by_id(&store, &first)
        .unwrap()
        .unwrap()
        .metadata;
    metadata[KEY]["state"] = json!("dropped");
    testing::set_memory_column(&store, &first, "metadata", metadata.to_string()).unwrap();
    let after_drop = add(
        &store,
        &decision(
            &cap,
            "Keep SQLite as remind-me's store",
            "the store for remind-me",
        ),
    )
    .unwrap();
    assert_eq!(after_drop, Added::Skipped(Skip::Dropped(first)));
}

#[test]
fn a_claim_already_live_in_the_log_is_not_written() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let cap = capture(&store, DIALOG);
    let live = queries::add_memory_with(
        &store,
        remind_me_core::MemoryAddInput {
            content: "Keep SQLite as remind-me's store".into(),
            category: "decision".into(),
            metadata: json!({"rationale": "already decided"}),
            ..Default::default()
        },
        &remind_me_core::kinds::StructuredFields {
            memory_type: Some("decision".into()),
            ..Default::default()
        },
    )
    .unwrap();

    let added = add(
        &store,
        &decision(
            &cap,
            "Keep SQLite as remind-me's store",
            "keep SQLite as the store",
        ),
    )
    .unwrap();

    assert_eq!(added, Added::Skipped(Skip::DuplicateOfLive(live.id)));
}

#[test]
fn claims_that_differ_by_a_number_are_two_candidates_and_drop_one_alone() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let cap = capture(&store, DIALOG);
    let strips = |n: u32, quote: &str| {
        decision(&cap, &format!("Draw the glass wash with {n} strips"), quote)
    };
    let twelve = written(add(&store, &strips(12, "keep SQLite")).unwrap());
    let sixty_four = written(add(&store, &strips(64, "keep SQLite")).unwrap());
    assert_ne!(twelve, sixty_four);
    // The near claim is a hint on the new candidate, not a reason to skip it.
    let hint = queries::get_memory_by_id(&store, &sixty_four)
        .unwrap()
        .unwrap();
    assert_eq!(hint.metadata[KEY]["similar"], json!([twelve]));

    // Dropping 12 leaves 64 held; a re-quote of 12 stays dropped.
    let mut metadata = queries::get_memory_by_id(&store, &twelve)
        .unwrap()
        .unwrap()
        .metadata;
    metadata[KEY]["state"] = json!("dropped");
    testing::set_memory_column(&store, &twelve, "metadata", metadata.to_string()).unwrap();
    assert_eq!(
        add(&store, &strips(12, "the store for remind-me")).unwrap(),
        Added::Skipped(Skip::Dropped(twelve))
    );
    assert_eq!(
        add(&store, &strips(64, "the store for remind-me")).unwrap(),
        Added::Skipped(Skip::AlreadyCandidate(sixty_four))
    );
}

#[test]
fn separators_and_signs_make_distinct_claims() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let cap = capture(&store, DIALOG);
    let held = written(add(&store, &decision(&cap, "Use foo-bar", "keep SQLite")).unwrap());
    assert!(matches!(
        add(&store, &decision(&cap, "Use foo_bar", "keep SQLite")).unwrap(),
        Added::Written { .. }
    ));
    assert!(matches!(
        add(&store, &decision(&cap, "Set offset to -12", "keep SQLite")).unwrap(),
        Added::Written { .. }
    ));
    assert!(matches!(
        add(&store, &decision(&cap, "Set offset to +12", "keep SQLite")).unwrap(),
        Added::Written { .. }
    ));
    // Case, spacing and a closing full stop still repeat the same claim.
    assert_eq!(
        add(&store, &decision(&cap, "use  FOO-bar.", "keep SQLite")).unwrap(),
        Added::Skipped(Skip::AlreadyCandidate(held))
    );
}

#[test]
fn a_legacy_key_collision_does_not_suppress_a_different_claim() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let cap = capture(&store, DIALOG);
    let old = written(add(&store, &decision(&cap, "Use foo-bar", "keep SQLite")).unwrap());
    // Simulate a dropped row from before the identity change: it carries the
    // key that "Use foo bar" produces now, though its text differs.
    let mut metadata = queries::get_memory_by_id(&store, &old)
        .unwrap()
        .unwrap()
        .metadata;
    let turn = metadata[KEY]["turn"].as_u64().map(|t| t as usize);
    metadata[KEY]["key"] = json!(key(&cap, turn, "Use foo bar"));
    metadata[KEY]["state"] = json!("dropped");
    testing::set_memory_column(&store, &old, "metadata", metadata.to_string()).unwrap();
    assert!(matches!(
        add(&store, &decision(&cap, "Use foo bar", "keep SQLite")).unwrap(),
        Added::Written { .. }
    ));
}

#[test]
fn a_live_record_suppresses_only_the_identical_claim() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let cap = capture(&store, DIALOG);
    queries::add_memory_with(
        &store,
        remind_me_core::MemoryAddInput {
            content: "Draw the glass wash with 12 strips".into(),
            category: "decision".into(),
            metadata: json!({"rationale": "already decided"}),
            ..Default::default()
        },
        &remind_me_core::kinds::StructuredFields {
            memory_type: Some("decision".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let near = decision(&cap, "Draw the glass wash with 64 strips", "keep SQLite");
    assert!(matches!(add(&store, &near).unwrap(), Added::Written { .. }));
}

#[test]
fn a_sensitive_dialog_is_refused_and_never_selected() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let cap = capture(&store, DIALOG);
    let dialog_id = testing::memory_ids(&store)
        .unwrap()
        .into_iter()
        .find(|id| {
            text(&store, id, "capture_id").as_deref() == Some(&cap)
                && text(&store, id, "category").as_deref() == Some("dialog")
        })
        .unwrap();
    testing::set_memory_column(&store, &dialog_id, "sensitive", 1_i64).unwrap();

    let err = add(&store, &decision(&cap, "Keep SQLite", "keep SQLite")).unwrap_err();
    assert!(err.to_string().contains("sensitive"), "{err}");

    let now = Utc::now() + Duration::minutes(5);
    assert!(due(&store, now - Duration::hours(1), 0, 10, now)
        .unwrap()
        .is_empty());
}

#[test]
fn an_incomplete_proposal_is_refused() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let cap = capture(&store, DIALOG);
    let mut no_why = decision(&cap, "Keep SQLite", "keep SQLite");
    no_why.rationale = None;
    assert!(add(&store, &no_why)
        .unwrap_err()
        .to_string()
        .contains("rationale"));
    let q = CandidateInput {
        kind: Kind::Question,
        rationale: None,
        blocking: None,
        ..decision(&cap, "Open?", "x")
    };
    assert!(add(&store, &q)
        .unwrap_err()
        .to_string()
        .contains("blocking"));
    assert!(add(&store, &decision("cap_missing", "x", "x")).is_err());
}

#[test]
fn due_has_its_own_cutoff_idle_and_scanned_predicate() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let cap = capture(&store, DIALOG);
    let now = Utc::now() + Duration::minutes(5);

    // Before the approval cutoff: not selected.
    assert!(due(&store, now + Duration::hours(1), 0, 10, now)
        .unwrap()
        .is_empty());
    // Not settled yet: not selected.
    assert!(due(&store, now - Duration::hours(1), 60, 10, now)
        .unwrap()
        .is_empty());

    let listed = due(&store, now - Duration::hours(1), 0, 10, now).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].capture_id, cap);
    assert!(listed[0].chars > 0);

    // Scanned at this revision: gone, whatever refinement does.
    mark_scanned(&store, &cap, &listed[0].revision).unwrap();
    assert!(due(&store, now - Duration::hours(1), 0, 10, now)
        .unwrap()
        .is_empty());
    assert_eq!(
        testing::memory_ids(&store)
            .unwrap()
            .iter()
            .filter(|id| text(&store, id, "category").as_deref() == Some(SCAN_CATEGORY))
            .count(),
        1
    );
}

#[test]
fn due_honours_its_limit_before_anything_else() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    for i in 0..3 {
        capture(&store, &format!("**user:** session {i}"));
    }
    let now = Utc::now() + Duration::minutes(5);
    assert_eq!(
        due(&store, now - Duration::hours(1), 0, 2, now)
            .unwrap()
            .len(),
        2
    );
}
