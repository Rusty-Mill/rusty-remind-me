//! Mill Board's project list decides which projects take global numbers
//! (card #1717, ADR-0043, D245 to D247).

use chrono::{Duration, Utc};
use remind_me_core::board_projects::{BoardList, BoardProject, BoardStatus, CACHE_FILE_NAME};
use remind_me_core::context::ScopeFilter;
use remind_me_core::db::queries;
use remind_me_core::db::{Store, StoreError};
use remind_me_core::entity::upsert_entity;
use remind_me_core::kinds::StructuredFields;
use remind_me_core::models::EntityInput;
use remind_me_core::project::{self, ClaimValue, SetInput, Stage, Status};
use remind_me_core::{Database, Memory, MemoryAddInput};
use serde_json::json;
use std::path::PathBuf;

/// A store on disk, in a folder of its own, removed on drop.
struct Scratch {
    dir: PathBuf,
    db: Database,
}

impl Scratch {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("rrm-board-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::open(dir.join("memory.db")).unwrap();
        Self { dir, db }
    }

    /// Put `projects` beside the store as the list fetched `age` ago.
    fn board(&self, projects: &[(&str, BoardStatus)], age: Duration) {
        let list = BoardList {
            fetched_at: Utc::now() - age,
            url: "http://board".into(),
            projects: projects
                .iter()
                .map(|(name, status)| BoardProject {
                    name: (*name).into(),
                    status: *status,
                    repos: vec![],
                })
                .collect(),
        };
        let path = self.dir.join(CACHE_FILE_NAME);
        std::fs::write(path, serde_json::to_vec(&list).unwrap()).unwrap();
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn decision(store: &Store<'_>, project: &str) -> Result<Memory, StoreError> {
    let input = MemoryAddInput {
        content: format!("decision in {project}"),
        project: Some(project.to_string()),
        metadata: json!({ "rationale": "r", "tag": "stated", "source": "card #1", "decision_ref": "next" }),
        extract: false,
        ..Default::default()
    };
    let fields = StructuredFields {
        memory_type: Some("decision".to_string()),
        ..Default::default()
    };
    queries::add_memory_with(store, input, &fields)
}

fn refusal<T: std::fmt::Debug>(result: Result<T, StoreError>) -> String {
    match result {
        Err(StoreError::Invalid(message)) => message,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn record(store: &Store<'_>, name: &str, claims: Vec<ClaimValue>) -> Result<(), StoreError> {
    project::set(
        store,
        &SetInput {
            project: name.into(),
            claims,
            evidence: Vec::new(),
            because: Some(format!("{name} is a project in this test")),
            confirmed_by: "human".into(),
            proposal: None,
        },
    )
    .map(|_| ())
}

fn stage_and_status() -> Vec<ClaimValue> {
    vec![
        ClaimValue::Stage(Stage::Built),
        ClaimValue::Status(Status::Active),
    ]
}

const LIVE: Duration = Duration::zero();

#[test]
fn a_board_project_takes_a_global_number_without_being_registered() {
    let s = Scratch::new();
    s.board(&[("rusty_mill", BoardStatus::Active)], LIVE);
    let store = s.db.store();
    let row = decision(&store, "Rusty_Mill").unwrap();
    assert_eq!(row.metadata["decision_ref"], "D1001");
    assert_eq!(row.project.as_deref(), Some("rusty_mill"));
}

#[test]
fn an_alias_on_the_entity_resolves_to_the_board_name() {
    let s = Scratch::new();
    s.board(&[("let_em_loose", BoardStatus::Active)], LIVE);
    let store = s.db.store();
    let input = EntityInput {
        name: "let_em_loose".into(),
        kind: Some("project".into()),
        aliases: vec!["let-em-loose".into()],
    };
    upsert_entity(&store, &input).unwrap();
    let row = decision(&store, "let-em-loose").unwrap();
    assert_eq!(row.project.as_deref(), Some("let_em_loose"));
}

#[test]
fn an_unknown_project_is_refused_and_a_spelling_is_suggested() {
    let s = Scratch::new();
    s.board(&[("let_em_loose", BoardStatus::Active)], LIVE);
    let store = s.db.store();
    let message = refusal(decision(&store, "memory"));
    assert!(
        message.contains("memory is not a Mill Board project"),
        "{message}"
    );
    let message = refusal(decision(&store, "let-em-loose"));
    assert!(message.contains("did you mean let_em_loose?"), "{message}");
}

#[test]
fn a_registered_project_off_the_board_is_refused_once_the_board_decides() {
    let s = Scratch::new();
    let store = s.db.store();
    record(&store, "old", stage_and_status()).unwrap();
    s.board(&[("new", BoardStatus::Active)], LIVE);
    assert!(refusal(decision(&store, "old")).contains("not a Mill Board project"));
}

#[test]
fn paused_and_archived_projects_still_take_numbers() {
    let s = Scratch::new();
    s.board(
        &[
            ("held", BoardStatus::Paused),
            ("gone", BoardStatus::Archived),
        ],
        LIVE,
    );
    let store = s.db.store();
    assert!(decision(&store, "held").is_ok());
    assert!(decision(&store, "gone").is_ok());
}

#[test]
fn a_stale_list_still_decides_and_says_it_is_stale() {
    let s = Scratch::new();
    s.board(&[("p", BoardStatus::Active)], Duration::days(2));
    let store = s.db.store();
    assert!(decision(&store, "p").is_ok());
    assert!(refusal(decision(&store, "q")).contains("stale"));
}

#[test]
fn with_no_list_the_adr_0027_registry_still_decides() {
    let s = Scratch::new();
    let store = s.db.store();
    assert!(refusal(decision(&store, "p")).contains("register p first"));
    record(&store, "p", stage_and_status()).unwrap();
    assert!(decision(&store, "p").is_ok());
}

#[test]
fn a_list_that_does_not_parse_leaves_the_registry_in_charge() {
    let s = Scratch::new();
    std::fs::write(s.dir.join(CACHE_FILE_NAME), "{not json").unwrap();
    let store = s.db.store();
    assert!(refusal(decision(&store, "p")).contains("register p first"));
}

#[test]
fn project_records_are_refused_for_names_off_the_board() {
    let s = Scratch::new();
    s.board(&[("on", BoardStatus::Active)], LIVE);
    let store = s.db.store();
    assert!(record(&store, "on", stage_and_status()).is_ok());
    assert!(refusal(record(&store, "off", stage_and_status())).contains("not a Mill Board project"));
}

#[test]
fn the_status_filter_follows_board_status() {
    let s = Scratch::new();
    s.board(
        &[("live", BoardStatus::Active), ("held", BoardStatus::Paused)],
        LIVE,
    );
    let store = s.db.store();
    let filter = |status: Status| {
        ScopeFilter {
            project_status: Some(status),
            ..Default::default()
        }
        .resolve(&store)
        .unwrap()
    };
    let dormant = filter(Status::Dormant);
    assert!(dormant.matches(Some("held"), None, None, "model"));
    assert!(!dormant.matches(Some("live"), None, None, "model"));
    assert!(filter(Status::Active).matches(Some("live"), None, None, "model"));
}

#[test]
fn the_reconcile_report_reads_a_passed_list_and_turns_nothing_on() {
    use remind_me_core::daemon::ops::{execute, Op, OpReply};
    let s = Scratch::new();
    let store = s.db.store();
    let input = MemoryAddInput {
        content: "a note".into(),
        project: Some("let-em-loose".into()),
        extract: false,
        ..Default::default()
    };
    queries::add_memory_with(&store, input, &StructuredFields::default()).unwrap();
    let board = BoardList {
        fetched_at: Utc::now(),
        url: "http://board".into(),
        projects: vec![BoardProject {
            name: "let_em_loose".into(),
            status: BoardStatus::Active,
            repos: vec![],
        }],
    };
    let reply = match execute(&store, &Op::ProjectsReconcile { board: Some(board) }) {
        OpReply::Ok(value) => value,
        OpReply::Err(e) => panic!("{e}"),
    };
    let markdown = reply["markdown"].as_str().unwrap();
    assert!(
        markdown.contains("| let-em-loose | 1 | UNKNOWN; spelling of let_em_loose?"),
        "{markdown}"
    );
    assert!(!s.dir.join(CACHE_FILE_NAME).exists());
    assert!(matches!(
        execute(&store, &Op::ProjectsReconcile { board: None }),
        OpReply::Err(_)
    ));
}
