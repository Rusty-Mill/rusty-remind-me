//! Decision and question candidates (card #1878, D1192): held back, never
//! numbered, attributed by the server, deduplicated across held and dropped
//! rows, and selected by their own predicate.

#[path = "../src/test_env.rs"]
mod test_env;

use chrono::{Duration, Utc};
use remind_me_core::candidates::{
    add, add_since, drop_candidate, due, keep, key, list_held, mark_scanned, Added, Basis,
    CandidateInput, Kind, Skip, KEY, SCAN_CATEGORY,
};
use remind_me_core::context::WRITTEN_BY_ENV;
use remind_me_core::project::{self, ClaimValue, SetInput, Stage, Status};
use std::sync::Mutex;

static ENV: Mutex<()> = Mutex::new(());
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
        dialog_id: None,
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
        dialog_id: None,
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
    mark_scanned(&store, &listed[0].id, &listed[0].revision, None).unwrap();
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

fn capture_in(store: &Store<'_>, project: &str) -> String {
    auto_capture(
        store,
        &AutoCaptureInput {
            conversation: DIALOG.into(),
            summary: "a session".into(),
            title: String::new(),
            tags: vec![],
            category: "conversation".into(),
            metadata: json!({}),
            project: Some(project.into()),
        },
    )
    .unwrap()
    .capture_id
}

#[test]
fn only_a_person_keeps_and_keeping_numbers_the_candidate() {
    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    register(&store, "cand-proj");
    let cap = capture_in(&store, "cand-proj");
    let id = written(
        add(
            &store,
            &decision(
                &cap,
                "Keep SQLite as remind-me's store",
                "keep SQLite as the store",
            ),
        )
        .unwrap(),
    );
    assert_eq!(list_held(&store).unwrap().len(), 1);

    test_env::set_var(WRITTEN_BY_ENV, "model");
    let err = keep(&store, &id, "Nano, CLI").unwrap_err();
    assert!(err.to_string().contains("only a human"), "{err}");
    assert_eq!(
        list_held(&store).unwrap().len(),
        1,
        "a refused keep changes nothing"
    );

    test_env::set_var(WRITTEN_BY_ENV, "human");
    assert!(keep(&store, &id, "  ").is_err(), "a keep needs its source");
    let kept = keep(&store, &id, "Nano kept it on the CLI").unwrap();
    test_env::remove_var(WRITTEN_BY_ENV);

    let n = kept.metadata["decision_ref"].as_str().unwrap();
    assert!(
        n.starts_with('D') && n[1..].parse::<u32>().unwrap() >= 1001,
        "{n}"
    );
    assert_eq!(kept.metadata["tag"], "stated");
    assert_eq!(kept.metadata["source"], "Nano kept it on the CLI");
    assert_eq!(kept.metadata["quarantined"], false);
    assert_eq!(kept.metadata[KEY]["state"], "kept");
    assert!(
        kept.metadata.get("review").is_some(),
        "keep schedules the review"
    );
    assert_eq!(kept.project.as_deref(), Some("cand-proj"));
    assert!(list_held(&store).unwrap().is_empty());
    // Kept once: a second keep is refused.
    test_env::set_var(WRITTEN_BY_ENV, "human");
    assert!(keep(&store, &id, "again").is_err());
    test_env::remove_var(WRITTEN_BY_ENV);
}

#[test]
fn keeping_an_inference_tags_it_agreed_and_a_question_gets_a_q_number() {
    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    register(&store, "cand-proj");
    let cap = capture_in(&store, "cand-proj");
    let q = CandidateInput {
        capture_id: cap,
        dialog_id: None,
        kind: Kind::Question,
        content: "Should the dashboard show a candidates list?".into(),
        quote: "Should the dashboard show a candidates list?".into(),
        rationale: None,
        blocking: Some(true),
    };
    let id = written(add(&store, &q).unwrap());

    test_env::set_var(WRITTEN_BY_ENV, "human");
    let kept = keep(&store, &id, "Nano kept it").unwrap();
    test_env::remove_var(WRITTEN_BY_ENV);

    assert_eq!(kept.metadata["tag"], "agreed");
    let n = kept.metadata["question_ref"].as_str().unwrap();
    assert!(n.starts_with('Q'), "{n}");
    assert!(kept.metadata.get("decision_ref").is_none());
}

#[test]
fn keeping_in_an_unregistered_project_is_refused_and_leaves_the_candidate_held() {
    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let cap = capture_in(&store, "never-registered");
    let id = written(add(&store, &decision(&cap, "Keep SQLite", "keep SQLite")).unwrap());

    test_env::set_var(WRITTEN_BY_ENV, "human");
    let err = keep(&store, &id, "Nano").unwrap_err();
    test_env::remove_var(WRITTEN_BY_ENV);

    assert!(err.to_string().contains("register"), "{err}");
    assert_eq!(list_held(&store).unwrap().len(), 1);
}

#[test]
fn dropping_keeps_the_row_held_and_blocks_a_reproposal() {
    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let cap = capture(&store, DIALOG);
    let id = written(
        add(
            &store,
            &decision(&cap, "Keep SQLite as the store", "keep SQLite"),
        )
        .unwrap(),
    );

    test_env::set_var(WRITTEN_BY_ENV, "model");
    assert!(
        drop_candidate(&store, &id, None).is_err(),
        "a model cannot drop"
    );
    test_env::set_var(WRITTEN_BY_ENV, "human");
    drop_candidate(&store, &id, Some("not a decision")).unwrap();
    test_env::remove_var(WRITTEN_BY_ENV);

    let row = queries::get_memory_by_id(&store, &id).unwrap().unwrap();
    assert_eq!(row.metadata[KEY]["state"], "dropped");
    assert_eq!(row.metadata[KEY]["drop_reason"], "not a decision");
    assert_eq!(row.metadata["quarantined"], true);
    assert!(list_held(&store).unwrap().is_empty());
    let again = add(
        &store,
        &decision(&cap, "Keep SQLite as the store", "the store"),
    )
    .unwrap();
    assert_eq!(again, Added::Skipped(Skip::Dropped(id)));
}

#[test]
fn the_list_puts_stated_first() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let cap = capture(&store, DIALOG);
    let inferred = CandidateInput {
        kind: Kind::Question,
        content: "Should the dashboard show a candidates list?".into(),
        quote: "Should the dashboard show a candidates list?".into(),
        rationale: None,
        blocking: Some(false),
        ..decision(&cap, "", "")
    };
    written(add(&store, &inferred).unwrap());
    let stated = written(
        add(
            &store,
            &decision(&cap, "Keep SQLite as the store", "keep SQLite"),
        )
        .unwrap(),
    );

    let listed = list_held(&store).unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].id, stated);
    assert_eq!(listed[0].basis.as_deref(), Some("stated"));
}

#[test]
fn the_cutoff_comes_from_the_environment_and_a_typo_is_reported() {
    use remind_me_core::candidates::{since_from_env, SINCE_ENV};
    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    test_env::remove_var(SINCE_ENV);
    assert_eq!(since_from_env().unwrap(), None);
    test_env::set_var(SINCE_ENV, "  ");
    assert_eq!(since_from_env().unwrap(), None);
    test_env::set_var(SINCE_ENV, "2026-12-19T17:04:53Z");
    assert_eq!(
        since_from_env().unwrap().unwrap().to_rfc3339(),
        "2026-12-19T17:04:53+00:00"
    );
    test_env::set_var(SINCE_ENV, "yesterday");
    assert!(since_from_env()
        .unwrap_err()
        .to_string()
        .contains(SINCE_ENV));
    test_env::remove_var(SINCE_ENV);
}

const TWO_DECISIONS: &str = "**user:** We will keep SQLite as the store for remind-me, and \
    we will route every merge through the Dottius queue instead of merging by hand.";

#[test]
fn two_claims_from_one_turn_both_survive_and_each_is_judged_alone() {
    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let cap = capture(&store, TWO_DECISIONS);
    let store_claim = |quote: &str| decision(&cap, "Keep SQLite as the store for remind-me", quote);
    let queue_claim = |quote: &str| {
        decision(
            &cap,
            "Route every merge through the Dottius queue instead of merging by hand",
            quote,
        )
    };

    // Both come from the same turn of the same dialog: both are written.
    let first = written(add(&store, &store_claim("keep SQLite as the store")).unwrap());
    let second = written(
        add(
            &store,
            &queue_claim("route every merge through the Dottius queue"),
        )
        .unwrap(),
    );
    assert_ne!(first, second);
    assert_eq!(list_held(&store).unwrap().len(), 2);

    // Dropping the first changes nothing about the second.
    test_env::set_var(WRITTEN_BY_ENV, "human");
    drop_candidate(&store, &first, Some("not a decision")).unwrap();
    test_env::remove_var(WRITTEN_BY_ENV);
    let held: Vec<String> = list_held(&store)
        .unwrap()
        .into_iter()
        .map(|l| l.id)
        .collect();
    assert_eq!(held, vec![second.clone()]);

    // Re-quoting the dropped claim does not revive it, however the quote is cut.
    for quote in [
        "keep SQLite as the store",
        "SQLite as the store for remind-me",
    ] {
        assert_eq!(
            add(&store, &store_claim(quote)).unwrap(),
            Added::Skipped(Skip::Dropped(first.clone())),
            "{quote}"
        );
    }
    // The other claim is still a held repeat, not a suppressed or revived one.
    assert_eq!(
        add(
            &store,
            &queue_claim("the Dottius queue instead of merging by hand")
        )
        .unwrap(),
        Added::Skipped(Skip::AlreadyCandidate(second))
    );
}

#[test]
fn dropping_12_strips_leaves_64_held_and_listed_with_a_similar_hint() {
    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let cap = capture(&store, DIALOG);
    let strips = |n: u32, quote: &str| {
        decision(&cap, &format!("Draw the glass wash with {n} strips"), quote)
    };
    let twelve = written(add(&store, &strips(12, "keep SQLite")).unwrap());
    let sixty_four = written(add(&store, &strips(64, "keep SQLite")).unwrap());

    test_env::set_var(WRITTEN_BY_ENV, "human");
    drop_candidate(&store, &twelve, Some("wrong number")).unwrap();
    test_env::remove_var(WRITTEN_BY_ENV);

    let listed = list_held(&store).unwrap();
    assert_eq!(listed.len(), 1, "only 64 is still held");
    assert_eq!(listed[0].id, sixty_four);
    assert_eq!(listed[0].similar, vec![twelve.clone()]);
    assert_eq!(
        add(&store, &strips(12, "the store for remind-me")).unwrap(),
        Added::Skipped(Skip::Dropped(twelve)),
        "a re-quote of 12 stays dropped"
    );
}

#[test]
fn a_submission_older_than_the_cutoff_or_from_the_wrong_row_is_refused() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let cap = capture(&store, DIALOG);
    let input = decision(&cap, "Keep SQLite as the store", "keep SQLite");

    let after = Utc::now() + Duration::hours(1);
    let err = add_since(&store, &input, Some(after)).unwrap_err();
    assert!(err.to_string().contains("older than"), "{err}");

    let before = Utc::now() - Duration::hours(1);
    assert!(matches!(
        add_since(&store, &input, Some(before)).unwrap(),
        Added::Written { .. }
    ));

    let mut wrong = decision(&cap, "Keep the engine retired", "keep SQLite");
    wrong.dialog_id = Some("mem_not_a_row_of_this_capture".into());
    let err = add_since(&store, &wrong, Some(before)).unwrap_err();
    assert!(err.to_string().contains("not a dialog row"), "{err}");
}

#[test]
fn keeping_honours_the_numbering_pause() {
    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    register(&store, "cand-proj");
    let cap = capture_in(&store, "cand-proj");
    let id = written(
        add(
            &store,
            &decision(&cap, "Keep SQLite as remind-me's store", "keep SQLite"),
        )
        .unwrap(),
    );
    test_env::set_var(WRITTEN_BY_ENV, "human");
    test_env::set_var("REMIND_ME_GLOBAL_REFS", "paused");
    let err = keep(&store, &id, "Nano on the CLI").unwrap_err();
    test_env::remove_var("REMIND_ME_GLOBAL_REFS");
    assert!(err.to_string().contains("paused"), "{err}");
    assert_eq!(list_held(&store).unwrap().len(), 1, "still held, no number");
    keep(&store, &id, "Nano on the CLI").unwrap();
    test_env::remove_var(WRITTEN_BY_ENV);
}

#[test]
fn a_drop_after_a_keep_changes_nothing() {
    let _guard = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    register(&store, "cand-proj");
    let cap = capture_in(&store, "cand-proj");
    let id = written(
        add(
            &store,
            &decision(&cap, "Keep SQLite as remind-me's store", "keep SQLite"),
        )
        .unwrap(),
    );
    test_env::set_var(WRITTEN_BY_ENV, "human");
    let kept = keep(&store, &id, "Nano on the CLI").unwrap();
    assert!(drop_candidate(&store, &id, None).is_err());
    test_env::remove_var(WRITTEN_BY_ENV);
    let row = queries::get_memory_by_id(&store, &id).unwrap().unwrap();
    assert_eq!(row.metadata["decision_ref"], kept.metadata["decision_ref"]);
    assert_eq!(row.metadata[KEY]["state"], "kept");
    assert_eq!(row.metadata["quarantined"], false);
}

#[test]
fn completing_one_row_leaves_its_same_timestamp_sibling_due() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let cap = capture(&store, DIALOG);
    let other = capture(
        &store,
        "**user:** Another settled session.\n\n**assistant:** Noted.",
    );
    let now = Utc::now() + Duration::minutes(5);
    let first = due(&store, now - Duration::hours(1), 0, 10, now).unwrap();
    assert_eq!(first.len(), 2);
    // Make the second row a continuation of the first capture with the very
    // same stored timestamps.
    let (a, b) = (&first[0], &first[1]);
    let at = a.revision.clone();
    for id in [&a.id, &b.id] {
        testing::set_memory_column(&store, id, "updated_at", at.clone()).unwrap();
        testing::set_memory_column(&store, id, "created_at", at.clone()).unwrap();
    }
    let shared = if a.capture_id == cap { cap } else { other };
    testing::set_memory_column(&store, &b.id, "capture_id", shared).unwrap();

    mark_scanned(&store, &a.id, &at, None).unwrap();
    let left = due(&store, now - Duration::hours(1), 0, 10, now).unwrap();
    assert_eq!(left.len(), 1, "only the completed row is hidden");
    assert_eq!(left[0].id, b.id);
}

#[test]
fn completion_needs_live_eligible_evidence_at_the_revision() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let cap = capture(&store, DIALOG);
    let now = Utc::now() + Duration::minutes(5);
    let row = due(&store, now - Duration::hours(1), 0, 10, now)
        .unwrap()
        .remove(0);
    let scans = |store: &Store<'_>| {
        testing::memory_ids(store)
            .unwrap()
            .iter()
            .filter(|id| text(store, id, "category").as_deref() == Some(SCAN_CATEGORY))
            .count()
    };

    // Stale revision, unknown row, a row that is not a dialog, older than the cutoff.
    assert!(mark_scanned(&store, &row.id, "1999-01-01T00:00:00+00:00", None).is_err());
    assert!(mark_scanned(&store, "mem_missing", &row.revision, None).is_err());
    let future = Utc::now() + Duration::hours(2);
    let err = mark_scanned(&store, &row.id, &row.revision, Some(future)).unwrap_err();
    assert!(err.to_string().contains("older than"), "{err}");
    let summary = testing::memory_ids(&store)
        .unwrap()
        .into_iter()
        .find(|id| text(&store, id, "category").as_deref() != Some("dialog"))
        .expect("a summary row exists");
    assert!(mark_scanned(&store, &summary, &row.revision, None).is_err());
    // Sensitive rows are never recorded.
    testing::set_memory_column(&store, &row.id, "sensitive", 1_i64).unwrap();
    assert!(mark_scanned(&store, &row.id, &row.revision, None).is_err());
    assert_eq!(scans(&store), 0, "no refused completion left a scan row");
    let _ = cap;
}
