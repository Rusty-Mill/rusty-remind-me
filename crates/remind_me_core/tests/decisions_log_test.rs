//! The decisions-log export (card #1565): which decisions it takes, in what
//! order, and that re-running it gives the same bytes.
use remind_me_core::daemon::ops::{execute, Op};
use remind_me_core::db::memories::{Memories, NewMemory};
use remind_me_core::export_seal::{seal, verify};
use remind_me_core::Database;
use serde_json::json;

fn decision(id: &str, content: &str, created: &str) -> NewMemory {
    let mut row = NewMemory::new(id, content, created);
    row.memory_type = "decision".into();
    row.project = Some("mill".into());
    row
}

fn export(db: &Database, include_superseded: bool) -> String {
    let value = execute(
        &db.store(),
        &Op::DecisionsLog {
            project: "Mill".into(),
            include_superseded,
            template: Default::default(),
            filter: None,
        },
    )
    .into_result()
    .expect("export");
    serde_json::from_value(value).expect("a string")
}

fn seed(db: &Database) {
    let store = db.store();
    let memories = Memories::new(&store);
    let mut old = decision("m-old", "Use SQLite", "2026-11-01T10:00:00Z");
    old.metadata = json!({"decision_ref": "D1", "rationale": "small | local"});
    old.superseded_by = Some("m-new".into());
    let mut new = decision(
        "m-new",
        "Use the engine store\nand keep every line",
        "2026-11-03T10:00:00Z",
    );
    new.metadata = json!({"decision_ref": "D2", "rationale": "one writer"});
    new.capture_id = Some("cap-1".into());
    new.updated_at = "2026-11-05T09:00:00Z".into();
    // Captured later, but took effect first: event time orders the log.
    let mut early = decision("m-early", "Keep one binary", "2026-11-04T10:00:00Z");
    early.valid_from = Some("2026-10-30T00:00:00Z".into());
    early.outcome = Some("done".into());
    let mut secret = decision("m-secret", "secret", "2026-11-02T10:00:00Z");
    secret.sensitive = true;
    let other = {
        let mut row = decision("m-other", "elsewhere", "2026-11-02T10:00:00Z");
        row.project = Some("tick".into());
        row
    };
    let mut fact = NewMemory::new("m-fact", "a fact", "2026-11-02T10:00:00Z");
    fact.project = Some("mill".into());
    for row in [old, new, early, secret, other, fact] {
        memories.insert(&row).expect("insert");
    }
}

#[test]
fn live_log_lists_numbered_decisions_first_then_the_rest_by_event_date() {
    let db = Database::open_in_memory().expect("database");
    seed(&db);
    assert_eq!(
        export(&db, false),
        seal(
            "# Decisions: Mill\n\n\
         Generated from remind-me on 2026-11-05 by \
         `rusty-remind-me export --template decisions --project Mill`; do not hand-edit.\n\
         D1001 and up are global; lower numbers are this project's legacy numbers.\n\n\
         | D | Date | Decision | Why |\n\
         |---|---|---|---|\n\
         | D2 | 2026-11-03 | Use the engine store and keep every line | one writer |\n\
         | — | 2026-10-30 | Keep one binary | — |\n"
        )
    );
}

#[test]
fn superseded_decisions_are_kept_on_request_and_point_at_their_successor() {
    let db = Database::open_in_memory().expect("database");
    seed(&db);
    let log = export(&db, true);
    assert!(log.contains("| D | Date | Decision | Why | Status |\n|---|---|---|---|---|\n"));
    assert!(log.contains("| D1 | 2026-11-01 | Use SQLite | small \\| local | superseded by D2 |\n"));
    assert!(log.contains(
        "| D2 | 2026-11-03 | Use the engine store and keep every line | one writer | open |\n"
    ));
    assert!(log.contains("| — | 2026-10-30 | Keep one binary | — | done |\n"));
    assert!(
        !log.contains("m-new") && !log.contains("m-old"),
        "no memory ids: {log}"
    );
    assert!(log.contains("--project Mill --include-superseded`; do not hand-edit."));
    assert_eq!(log, export(&db, true), "re-runs are byte-identical");
}

#[test]
fn rows_sort_by_number_and_an_undated_import_has_no_day() {
    let db = Database::open_in_memory().expect("database");
    {
        let store = db.store();
        let memories = Memories::new(&store);
        let mut d10 = decision("m-10", "Tenth", "2026-11-01T10:00:00Z");
        d10.metadata = json!({
            "decision_ref": "D10", "rationale": "why", "rejected": "Other | way",
            "tag": "stated", "source": "Nano, thread: \"yes\"",
        });
        let mut d9 = decision("m-9", "Ninth", "2026-11-02T10:00:00Z");
        d9.metadata = json!({
            "decision_ref": "D9", "rationale": "why", "tag": "[default]",
            "imported": {"source": "DECISIONS.md", "line": 3},
        });
        for row in [d10, d9] {
            memories.insert(&row).expect("insert");
        }
    }
    let log = export(&db, false);
    let rows: Vec<&str> = log
        .lines()
        .filter(|l| l.starts_with("| D"))
        .skip(1)
        .collect();
    assert_eq!(
        rows,
        [
            "| D9 | — | Ninth | why |",
            "| D10 | 2026-11-01 | Tenth | why |",
        ],
        "by number, not text: D9 before D10"
    );
}

#[test]
fn a_project_without_decisions_renders_an_empty_log() {
    let db = Database::open_in_memory().expect("database");
    assert_eq!(
        export(&db, false),
        seal(
            "# Decisions: Mill\n\nGenerated from remind-me by \
         `rusty-remind-me export --template decisions --project Mill`; do not hand-edit.\n\
         D1001 and up are global; lower numbers are this project's legacy numbers.\n\n\
         _No decisions recorded._\n"
        )
    );
}

fn template_input(template: &str, project: Option<&str>) -> remind_me_core::models::ExportInput {
    remind_me_core::models::ExportInput {
        template: Some(template.into()),
        project: project.map(Into::into),
        ..Default::default()
    }
}

#[test]
fn export_memories_renders_the_decisions_template_inline() {
    let db = Database::open_in_memory().expect("database");
    seed(&db);
    let result = remind_me_core::export::export_memories(
        &db.store(),
        &template_input("decisions", Some("mill")),
    )
    .expect("export");
    assert_eq!(result.exported, 2);
    assert_eq!(result.template.as_deref(), Some("decisions"));
    assert!(result.entities.is_none());
    let content = result.content.expect("inline");
    assert!(content.starts_with("# Decisions: mill\n"));
    assert!(
        !content.contains("m-old"),
        "superseded only with include_deleted"
    );
}

#[test]
fn export_memories_refuses_an_unknown_template_or_a_missing_project() {
    let db = Database::open_in_memory().expect("database");
    let store = db.store();
    for input in [
        template_input("decision", Some("mill")),
        template_input("decisions", None),
        template_input("decisions", Some("  ")),
        template_input("questions", None),
        remind_me_core::models::ExportInput {
            include_deleted: true,
            ..template_input("decisions_jsonl", Some("mill"))
        },
    ] {
        assert!(
            remind_me_core::export::export_memories(&store, &input).is_err(),
            "{input:?}"
        );
    }
}

#[test]
fn event_time_dates_a_decision_ahead_of_valid_from_and_the_logged_day() {
    let db = Database::open_in_memory().expect("database");
    {
        let store = db.store();
        let memories = Memories::new(&store);
        let mut span = decision("m-span", "Span", "2026-11-20T10:00:00Z");
        span.valid_from = Some("2026-11-10T00:00:00Z".into());
        span.metadata = json!({
            "date": "2026-11-12",
            "occurred_at": {"from": "2026-11-02T00:00:00Z", "to": "2026-11-03T00:00:00Z"}
        });
        let mut point = decision("m-point", "Point", "2026-11-20T10:00:00Z");
        point.metadata = json!({"occurred_at": "2026-11-05T23:30:00-02:00"});
        let mut bad = decision("m-bad", "Bad", "2026-11-20T10:00:00Z");
        bad.metadata = json!({"occurred_at": "not a time", "date": "2026-11-07"});
        for row in [span, point, bad] {
            memories.insert(&row).expect("insert");
        }
    } // release the store before `export` takes it again
    let log = export(&db, false);
    assert!(log.contains("| — | 2026-11-02 | Span |"), "{log}");
    assert!(log.contains("| — | 2026-11-06 | Point |"), "UTC day: {log}");
    assert!(
        log.contains("| — | 2026-11-07 | Bad |"),
        "malformed reads as absent: {log}"
    );
    let order: Vec<usize> = ["Span", "Point", "Bad"]
        .iter()
        .map(|t| log.find(&format!("| {t} |")).expect("row"))
        .collect();
    assert!(
        order.windows(2).all(|w| w[0] < w[1]),
        "ordered by event day"
    );
}

// -- questions and decisions_jsonl (D205 (4), D208 (4), (5)) -----------------

fn question(id: &str, project: &str, reference: &str, created: &str) -> NewMemory {
    let mut row = NewMemory::new(id, format!("Is {reference} settled?"), created);
    row.memory_type = "question".into();
    row.project = Some(project.into());
    row.metadata = json!({ "question_ref": reference, "blocking": "y" });
    row
}

fn render(db: &Database, template: &str, project: &str) -> String {
    let result = remind_me_core::export::export_memories(
        &db.store(),
        &template_input(template, Some(project)),
    )
    .expect("export");
    result.content.expect("inline")
}

#[test]
fn the_questions_list_derives_each_state_from_live_decisions() {
    let db = Database::open_in_memory().expect("database");
    let store = db.store();
    let memories = Memories::new(&store);
    let mut open = question("q-open", "mill", "Q1003", "2026-12-03T10:00:00Z");
    open.metadata = json!({
        "question_ref": "Q1003", "blocking": "n", "options": "a | b", "recommend": "a"
    });
    let answered = question("q-answered", "mill", "Q1001", "2026-12-01T10:00:00Z");
    let legacy = question("q-legacy", "mill", "Q49", "2026-11-01T10:00:00Z");
    let mut abandoned = question("q-gone", "mill", "Q1002", "2026-12-02T10:00:00Z");
    abandoned.outcome = Some("abandoned".into());
    // Answered only by a superseded decision: open again, nothing written.
    let reopened = question("q-reopened", "mill", "Q1004", "2026-12-02T11:00:00Z");
    let elsewhere = question("q-tick", "tick", "Q1005", "2026-12-02T12:00:00Z");
    let mut answer = decision("d-1010", "Global refs", "2026-12-03T12:00:00Z");
    answer.project = Some("tick".into());
    answer.metadata = json!({ "decision_ref": "D1010", "rationale": "r", "answers": ["Q1001"] });
    let mut legacy_answer = decision("d-7", "Legacy", "2026-11-02T10:00:00Z");
    legacy_answer.metadata = json!({ "decision_ref": "D7", "rationale": "r", "answers": ["Q49"] });
    let mut retired = decision("d-1011", "Retired", "2026-12-03T13:00:00Z");
    retired.metadata = json!({ "decision_ref": "D1011", "rationale": "r", "answers": ["Q1004"] });
    retired.outcome = Some("reverted".into());
    for row in [
        open,
        answered,
        legacy,
        abandoned,
        reopened,
        elsewhere,
        answer,
        legacy_answer,
        retired,
    ] {
        memories.insert(&row).expect("insert");
    }
    // `render` takes its own store handle; this one holds the lock.
    drop(store);

    assert_eq!(
        render(&db, "questions", "Mill"),
        seal(
            "# Open questions: Mill\n\n\
         Generated from remind-me on 2026-12-03 by \
         `rusty-remind-me export --template questions --project Mill`; do not hand-edit.\n\
         Q1001 and up are global; lower numbers are this project's legacy numbers.\n\n\
         - [ ] Q1003 (2026-12-03, n): Is Q1003 settled? — options: a \\| b recommend: a\n\
         - [ ] Q1004 (2026-12-02, y): Is Q1004 settled?\n\
         - [x] Q49 → D7\n\
         - [x] Q1001 → D1010\n\
         - [x] Q1002 → abandoned\n"
        )
    );
    assert_eq!(
        verify(&render(&db, "questions", "nowhere")),
        Ok(()),
        "an empty list is sealed too"
    );
    assert!(render(&db, "questions", "nowhere").contains("_No questions recorded._\n<!--"));
}

#[test]
fn decisions_jsonl_has_one_object_per_row_with_its_live_flag() {
    let db = Database::open_in_memory().expect("database");
    seed(&db);
    let lines: Vec<serde_json::Value> = render(&db, "decisions_jsonl", "mill")
        .lines()
        .map(|l| serde_json::from_str(l).expect("a JSON line"))
        .collect();
    assert_eq!(lines.len(), 3, "secret and other projects stay out");
    assert_eq!(
        lines[0],
        json!({
            "number": "D1", "project": "mill", "date": "2026-11-01", "title": null,
            "content": "Use SQLite", "rationale": "small | local", "tag": null,
            "live": false, "outcome": null, "superseded_by": "D2", "answers": []
        })
    );
    assert_eq!(lines[1]["number"], "D2");
    assert_eq!(lines[1]["live"], true);
    assert_eq!(lines[2]["outcome"], "done");
    assert_eq!(lines[2]["live"], true, "done stays live");
    assert_eq!(
        render(&db, "decisions_jsonl", "mill"),
        render(&db, "decisions_jsonl", "mill")
    );
}

#[test]
fn decisions_jsonl_never_names_a_hidden_successor_by_its_ref() {
    let db = Database::open_in_memory().expect("database");
    {
        let store = db.store();
        let memories = Memories::new(&store);
        let mut old = decision("m-old", "Use SQLite", "2026-11-01T10:00:00Z");
        old.metadata = json!({"decision_ref": "D1", "rationale": "r"});
        old.superseded_by = Some("m-hidden".into());
        let mut hidden = decision("m-hidden", "secret", "2026-11-02T10:00:00Z");
        hidden.metadata = json!({"decision_ref": "D2", "rationale": "r"});
        hidden.sensitive = true;
        for row in [old, hidden] {
            memories.insert(&row).expect("insert");
        }
    }
    let out = render(&db, "decisions_jsonl", "mill");
    let lines: Vec<serde_json::Value> = out
        .lines()
        .map(|l| serde_json::from_str(l).expect("a JSON line"))
        .collect();
    assert_eq!(lines.len(), 1, "the sensitive row stays out");
    assert_eq!(lines[0]["superseded_by"], "m-hidden", "id, not its ref");
    assert!(!out.contains("D2"));
}

/// One export of the `mill` decisions with `filter` (D1155).
fn export_filtered(db: &Database, filter: &str) -> String {
    let (flag, value) = filter.split_once(' ').expect("flag and value");
    let value = execute(
        &db.store(),
        &Op::DecisionsLog {
            project: "mill".into(),
            include_superseded: false,
            template: Default::default(),
            filter: Some(
                remind_me_core::export_filter::ExportFilter::parse(flag, value).expect("filter"),
            ),
        },
    )
    .into_result()
    .expect("export");
    serde_json::from_value(value).expect("a string")
}

#[test]
fn only_and_except_split_one_project_into_two_logs() {
    let db = Database::open_in_memory().expect("database");
    {
        let store = db.store();
        let memories = Memories::new(&store);
        let mut stated = decision("m-stated", "Nano picked SQLite", "2026-12-01T10:00:00Z");
        stated.metadata = json!({"decision_ref": "store-backend"});
        let mut default = decision(
            "m-default",
            "Defaults live in handoff",
            "2026-12-02T10:00:00Z",
        );
        default.metadata = json!({"decision_ref": "D1", "tag": "[default]"});
        let mut gui = decision("m-gui", "Dark theme first", "2026-12-03T10:00:00Z");
        gui.metadata = json!({"decision_ref": "gui-design D7", "tag": "stated"});
        for row in [stated, default, gui] {
            memories.insert(&row).expect("insert");
        }
    }

    let only = export_filtered(&db, "--only tag:default");
    assert!(only.contains(
        "`rusty-remind-me export --template decisions --project mill --only tag:default`"
    ));
    let (stated, default, gui) = (
        "Nano picked SQLite",
        "Defaults live in handoff",
        "Dark theme",
    );
    assert!(only.contains(default) && !only.contains(stated) && !only.contains(gui));
    verify(&only).expect("sealed");

    let except = export_filtered(&db, "--except tag:default");
    assert!(except.contains("--project mill --except tag:default`"));
    assert!(!except.contains(default) && except.contains(stated) && except.contains(gui));

    let gui_only = export_filtered(&db, "--only ref:gui-design");
    assert!(gui_only.contains(gui) && !gui_only.contains(stated));
    let rest = export_filtered(&db, "--except ref:gui-design");
    assert!(!rest.contains(gui) && rest.contains(stated) && rest.contains(default));
}

// -- public rows (D1201) -----------------------------------------------------

#[test]
fn public_rows_carry_no_source_pointer_tag_or_rejected_cell() {
    let db = Database::open_in_memory().expect("database");
    {
        let store = db.store();
        let memories = Memories::new(&store);
        let mut d1 = decision("mem_aaa111", "Keep one log", "2026-11-01T10:00:00Z");
        d1.metadata = json!({
            "decision_ref": "D1", "rationale": "one home", "rejected": "two logs",
            "tag": "stated",
            "source": "card cmsg_0123 tapped by user_0456; backup remind-me-2026-11-01.tar",
        });
        d1.capture_id = Some("cap_789".into());
        d1.source_capture_id = Some("cap_790".into());
        memories.insert(&d1).expect("insert");
    }
    let log = export(&db, false);
    let rows: Vec<&str> = log.lines().filter(|l| l.starts_with("| D1 ")).collect();
    assert_eq!(rows, ["| D1 | 2026-11-01 | Keep one log | one home |"]);
    for pointer in [
        "mem_aaa111",
        "cap_789",
        "cap_790",
        "cmsg_0123",
        "user_0456",
        ".tar",
        "two logs",
        "[stated]",
    ] {
        assert!(!log.contains(pointer), "{pointer} leaked: {log}");
    }
    verify(&log).expect("still sealed");
}

#[test]
fn a_from_dialog_link_never_reaches_a_generated_file() {
    use remind_me_core::db::links::{Links, NewLink};
    let db = Database::open_in_memory().expect("database");
    {
        let store = db.store();
        let memories = Memories::new(&store);
        let mut d1 = decision("mem_aaa111", "Keep one log", "2026-11-01T10:00:00Z");
        d1.metadata = json!({ "decision_ref": "D1", "rationale": "one home" });
        memories.insert(&d1).expect("insert");
        memories
            .insert(&decision(
                "mem_dialog9",
                "the dialog",
                "2026-11-01T09:00:00Z",
            ))
            .expect("insert");
        let link = NewLink {
            from_id: "mem_aaa111",
            rel: "from_dialog",
            to_id: "mem_dialog9",
            created_at: "2026-11-01T10:00:00Z",
            written_by: "test",
            note: Some("secret-note-xyz"),
        };
        Links::new(&store).insert(&link).expect("link");
        memories
            .insert(&question(
                "mem_qqq1",
                "mill",
                "Q1048",
                "2026-11-01T09:30:00Z",
            ))
            .expect("insert");
        let from_question = NewLink {
            from_id: "mem_qqq1",
            ..link
        };
        Links::new(&store).insert(&from_question).expect("link");
    }
    for (template, shown) in [
        ("decisions", "Keep one log"),
        ("questions", "Is Q1048 settled?"),
    ] {
        let out = render(&db, template, "mill");
        assert!(out.contains(shown), "{template} shows its record: {out}");
        for leaked in [
            "mem_dialog9",
            "mem_aaa111",
            "mem_qqq1",
            "from_dialog",
            "secret-note-xyz",
        ] {
            assert!(!out.contains(leaked), "{template} leaked {leaked}: {out}");
        }
    }
    let log = export(&db, true);
    assert!(
        log.contains("Keep one log"),
        "the export is not empty: {log}"
    );
    for leaked in ["mem_dialog9", "from_dialog", "secret-note-xyz"] {
        assert!(!log.contains(leaked), "leaked {leaked}: {log}");
    }
}

#[test]
fn a_superseded_row_names_its_replacement_by_number_only() {
    let db = Database::open_in_memory().expect("database");
    {
        let store = db.store();
        let memories = Memories::new(&store);
        // Replaced by an unnumbered memory: the status alone, no id.
        let mut a = decision("m-a", "Alpha", "2026-11-01T10:00:00Z");
        a.metadata = json!({"decision_ref": "D1", "rationale": "r"});
        a.superseded_by = Some("m-b".into());
        let mut b = decision("m-b", "Beta", "2026-11-02T10:00:00Z");
        b.metadata = json!({"rationale": "r"});
        // Reverted, and also pointing at a numbered replacement.
        let mut c = decision("m-c", "Gamma", "2026-11-03T10:00:00Z");
        c.metadata = json!({"decision_ref": "D3", "rationale": "r"});
        c.outcome = Some("reverted".into());
        c.superseded_by = Some("m-d".into());
        let mut d = decision("m-d", "Delta", "2026-11-04T10:00:00Z");
        d.metadata = json!({"decision_ref": "D4", "rationale": "r"});
        for row in [a, b, c, d] {
            memories.insert(&row).expect("insert");
        }
    }
    let log = export(&db, true);
    let rows: Vec<&str> = log
        .lines()
        .filter(|l| l.starts_with("| D") || l.starts_with("| —"))
        .skip(1)
        .collect();
    assert_eq!(
        rows,
        [
            "| D1 | 2026-11-01 | Alpha | r | superseded |",
            "| D3 | 2026-11-03 | Gamma | r | reverted, replaced by D4 |",
            "| D4 | 2026-11-04 | Delta | r | open |",
            "| — | 2026-11-02 | Beta | r | open |",
        ]
    );
    assert!(!log.contains("m-b") && !log.contains("m-d"), "{log}");
}

#[test]
fn an_unnumbered_question_or_answer_shows_a_dash_not_its_id() {
    let db = Database::open_in_memory().expect("database");
    let store = db.store();
    let memories = Memories::new(&store);
    let mut bare = question("mem_q_bare", "mill", "Q-none", "2026-12-01T10:00:00Z");
    bare.content = "Who owns the bare one?".into();
    bare.metadata = json!({"blocking": "n", "source": "cmsg_0999"});
    let numbered = question("mem_q_num", "mill", "Q1001", "2026-12-02T10:00:00Z");
    let mut answer = decision("mem_d_bare", "Answer", "2026-12-03T10:00:00Z");
    answer.metadata = json!({"rationale": "r", "answers": ["Q1001"]});
    for row in [bare, numbered, answer] {
        memories.insert(&row).expect("insert");
    }
    drop(store);
    let list = render(&db, "questions", "mill");
    assert!(
        list.contains("- [ ] — (2026-12-01, n): Who owns the bare one?\n"),
        "{list}"
    );
    assert!(list.contains("- [x] Q1001 → —\n"), "{list}");
    for id in ["mem_q_bare", "mem_q_num", "mem_d_bare", "cmsg_0999"] {
        assert!(!list.contains(id), "{id} leaked: {list}");
    }
}

#[test]
fn ids_inside_decision_why_and_question_text_are_masked_and_the_seal_holds() {
    let db = Database::open_in_memory().expect("database");
    let store = db.store();
    let memories = Memories::new(&store);
    let mut d = decision(
        "m-d",
        "Nano: \"yes\" (thread message cmsg_012spbR8vYb6jWVUuV6ALzxuFKrgpWmztBvZxxLurqZu24)",
        "2026-11-16T10:00:00Z",
    );
    d.metadata = json!({"decision_ref": "D11",
        "rationale": "`mem_6af73a8e794c43edb2f893d46ae09166` says why; `capture_id` is a field"});
    let mut q = question("q-1", "mill", "Q1027", "2026-12-16T10:00:00Z");
    q.content = "Tags differ (mem_da69ee728b3b40daa248939cfcbf558e vs mem_lone)".into();
    q.metadata = json!({"question_ref": "Q1027", "blocking": "n",
        "recommend": "ask user_017VLiNhKozoDrKfnzzxWqhg"});
    for row in [d, q] {
        memories.insert(&row).expect("insert");
    }
    drop(store);
    let log = export(&db, false);
    assert!(
        log.contains(
            "| D11 | 2026-11-16 | Nano: \"yes\" (thread message [message id]) | \
             [memory id] says why; `capture_id` is a field |"
        ),
        "{log}"
    );
    verify(&log).expect("sealed");
    let list = render(&db, "questions", "mill");
    assert!(
        list.contains(
            "- [ ] Q1027 (2026-12-16, n): Tags differ ([memory id] vs mem_lone) — recommend: ask [user id]\n"
        ),
        "{list}"
    );
    verify(&list).expect("sealed");
    for id in ["cmsg_012", "mem_6af", "mem_da6", "user_017"] {
        assert!(!log.contains(id) && !list.contains(id), "{id} leaked");
    }
}

#[test]
fn backup_labels_in_decision_and_why_cells_are_masked_and_prose_stays() {
    let db = Database::open_in_memory().expect("database");
    {
        let store = db.store();
        let memories = Memories::new(&store);
        // Synthetic labels only.
        let mut d = decision(
            "m-d",
            "Restore from manual-20990101T000000123456Z on 2026-12-19",
            "2026-12-19T10:00:00Z",
        );
        d.metadata = json!({"decision_ref": "D5",
            "rationale": "`pre-backfill-20990101T000000Z.dialogs` keeps a well-known copy"});
        memories.insert(&d).expect("insert");
    }
    let log = export(&db, false);
    assert!(
        log.contains(
            "| D5 | 2026-12-19 | Restore from [backup] on 2026-12-19 | \
             [backup] keeps a well-known copy |"
        ),
        "{log}"
    );
    assert!(!log.contains("20990101T"), "{log}");
    verify(&log).expect("sealed");
}
