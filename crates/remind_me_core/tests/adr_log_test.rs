//! The `adr` template (card #1880) and the import's dry run (card #1881).
use remind_me_core::adr_log::{dry_run, parse, valid_name, AdrFile};
use remind_me_core::daemon::ops::{execute, Op};
use remind_me_core::db::memories::{Memories, NewMemory};
use remind_me_core::export_seal::verify;
use remind_me_core::Database;
use serde_json::{json, Value};

const SAMPLE: &str = "# ADR-0007: Keep it small\n\nStatus: Accepted (2026-12-01),\nand reviewed.\nDate: 2026-12-01\nDesign: [note](x.md)\n\n## Context\n\nWhy.\n\n## Alternatives considered\n\nNone.\n\n## Decision\n\n```\n## not a heading\n```\n\nDo it.\n";

fn adr_row(db: &Database, id: &str, number: u32, name: &str, extra: Value) {
    let store = db.store();
    let mut row = NewMemory::new(id, "Decision text", "2026-12-01T10:00:00Z");
    row.memory_type = "decision".into();
    row.project = Some("remind".into());
    let adr = parse(SAMPLE).expect("sample");
    let mut meta = json!({
        "adr": true,
        "adr_ref": format!("ADR-{number:04}"),
        "adr_path": format!("docs/adr/{name}"),
        "title": adr.title,
        "adr_header": adr.header,
        "adr_sections": adr.sections,
    });
    meta.as_object_mut()
        .expect("object")
        .extend(extra.as_object().cloned().unwrap_or_default());
    row.metadata = meta;
    Memories::new(&store).insert(&row).expect("insert");
}

fn bundle(db: &Database) -> Result<Vec<AdrFile>, String> {
    let out = execute(
        &db.store(),
        &Op::DecisionsLog {
            project: "Remind".into(),
            include_superseded: false,
            template: remind_me_core::decisions_log::Template::Adr,
            filter: None,
        },
    )
    .into_result()
    .map_err(|e| e.to_string())?;
    let text: String = serde_json::from_value(out).map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|e| e.to_string())
}

#[test]
fn render_gives_back_the_file_and_is_byte_stable() {
    let adr = parse(SAMPLE).expect("parse");
    assert_eq!(adr.render(), SAMPLE);
    assert_eq!(adr.status(), Some("Accepted (2026-12-01),"));
    assert_eq!(adr.sections.len(), 3, "a fenced `## ` is not a section");
    assert_eq!(adr.sections[1].heading, "Alternatives considered");
}

#[test]
fn export_seals_each_file_and_lists_successors_in_the_index() {
    let db = Database::open_in_memory().expect("db");
    adr_row(
        &db,
        "m1",
        1,
        "0001-first.md",
        json!({"superseded_by": null}),
    );
    adr_row(&db, "m2", 2, "0002-second.md", json!({}));
    {
        let store = db.store();
        Memories::new(&store)
            .set_superseded_by("m1", "m2", None)
            .expect("supersede");
    }
    let first = bundle(&db).expect("bundle");
    assert_eq!(first, bundle(&db).expect("again"), "byte-stable");
    let names: Vec<&str> = first.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["0001-first.md", "0002-second.md", "README.md"]);
    for file in &first {
        verify(&file.text).expect("sealed");
    }
    let index = &first[2].text;
    assert!(index.contains(
        "| [ADR-0001](0001-first.md) | Keep it small | Accepted (2026-12-01), | ADR-0002 |"
    ));
    assert!(index
        .contains("| [ADR-0002](0002-second.md) | Keep it small | Accepted (2026-12-01), |  |"));
}

#[test]
fn a_malformed_or_duplicate_row_refuses_the_export() {
    let refused = |rows: &[(u32, &str, Value)]| {
        let db = Database::open_in_memory().expect("db");
        for (i, (number, name, extra)) in rows.iter().enumerate() {
            adr_row(&db, &format!("m{i}"), *number, name, extra.clone());
        }
        bundle(&db).expect_err("refused")
    };
    // Two rows with one number, and so (names carry the number) a clash.
    let two = [
        (1, "0001-first.md", json!({})),
        (1, "0001-second.md", json!({})),
    ];
    assert!(refused(&two).contains("ADR-0001"));
    // The file's number must be the reference's number.
    assert!(refused(&[(2, "0001-first.md", json!({}))]).contains("must match"));
    // A path that leaves the directory.
    let escape = json!({"adr_path": "docs/adr/../../x.md"});
    assert!(refused(&[(1, "0001-first.md", escape)]).contains("adr_path"));
}

#[test]
fn file_names_cannot_escape_the_output_directory() {
    assert!(valid_name("0041-global-numbers.md"));
    for bad in [
        "README.md",
        "41-x.md",
        "0041-X.md",
        "0041-.md",
        "0041-a/b.md",
        "..md",
        "0041-a.md.sh",
    ] {
        assert!(!valid_name(bad), "{bad}");
    }
}

#[test]
fn dry_run_reports_only_the_seal_for_a_clean_file_and_a_line_for_a_drifted_one() {
    let sealed = remind_me_core::export_seal::seal(SAMPLE);
    assert!(dry_run(&sealed).expect("dry").diff.is_empty());
    let drifted = SAMPLE.replace("Why.\n\n", "Why.\n\n\n");
    let diff = dry_run(&drifted).expect("dry").diff;
    assert!(diff[0].starts_with("first difference at line"), "{diff:?}");
    assert!(parse("no heading").is_err());
}

// ---- import (card #1881) ----

use remind_me_core::adr_log::{import, ImportReport};

fn file(number: u32, status: &str) -> AdrFile {
    AdrFile {
        name: format!("{number:04}-t.md"),
        text: format!(
            "# ADR-{number:04}: T{number}\n\nStatus: {status}\nDate: 2026-12-01\n\n## Context\n\nWhy.\n\n## Decision\n\nDo {number}.\n\n## Consequences\n\nOk.\n"
        ),
    }
}

fn run(db: &Database, files: &[AdrFile], apply: bool) -> ImportReport {
    import(
        &db.store(),
        "Remind",
        "rusty-remind-me",
        "docs/adr",
        files,
        apply,
    )
    .expect("import")
}

#[test]
fn a_dry_run_writes_nothing_and_apply_writes_once() {
    let db = Database::open_in_memory().expect("db");
    let files = [file(1, "Accepted"), file(2, "Accepted")];
    let plan = run(&db, &files, false);
    assert_eq!((plan.new.len(), plan.applied), (2, false));
    assert!(
        bundle(&db).expect("bundle").len() == 1,
        "only the empty index"
    );

    let done = run(&db, &files, true);
    assert!(done.applied && done.problems.is_empty(), "{done:?}");
    let again = run(&db, &files, true);
    assert_eq!(
        (again.new.len(), again.unchanged.len(), again.applied),
        (0, 2, false)
    );

    // The database now renders the files back, sealed.
    let out = bundle(&db).expect("bundle");
    assert_eq!(
        out[0].text,
        remind_me_core::export_seal::seal(&files[0].text)
    );
    assert_eq!(
        out[1].text,
        remind_me_core::export_seal::seal(&files[1].text)
    );
}

#[test]
fn any_problem_writes_nothing() {
    let db = Database::open_in_memory().expect("db");
    let mut bad = file(2, "Accepted");
    bad.text = bad.text.replace("# ADR-0002", "# ADR-0009");
    let report = run(&db, &[file(1, "Accepted"), bad], true);
    assert!(!report.applied && report.problems.len() == 1, "{report:?}");
    assert_eq!(bundle(&db).expect("bundle").len(), 1);
    let twice = run(&db, &[file(1, "Accepted"), file(1, "Accepted")], true);
    assert!(twice.problems[0].contains("appears twice") && !twice.applied);
}

#[test]
fn a_stored_adr_that_differs_is_never_overwritten() {
    let db = Database::open_in_memory().expect("db");
    run(&db, &[file(1, "Accepted")], true);
    let report = run(&db, &[file(1, "Rejected")], true);
    assert!(
        report.problems[0].contains("never overwritten"),
        "{report:?}"
    );
    let out = bundle(&db).expect("bundle");
    assert!(out[0].text.contains("Status: Accepted"));
}

#[test]
fn a_superseded_status_links_the_successor_and_shows_in_the_index() {
    let db = Database::open_in_memory().expect("db");
    let files = [
        file(1, "Superseded by ADR-0002 (replaced)"),
        file(2, "Accepted"),
    ];
    assert!(run(&db, &files, true).applied);
    let out = bundle(&db).expect("bundle");
    assert!(out[2].text.contains("| ADR-0002 |"), "{}", out[2].text);
    let db = Database::open_in_memory().expect("db");
    let lone = run(&db, &[file(1, "Superseded by ADR-0002")], true);
    assert!(
        !lone.applied && lone.problems[0].contains("successor ADR-0002"),
        "{lone:?}"
    );
}

/// The repo's own ADRs go in and come back out: every file renders as it
/// was written (a file that ends in extra blank lines loses them), and a
/// second import finds nothing new. Guards the real rollout.
#[test]
fn this_repos_adrs_import_and_export_back_to_the_files() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/adr");
    let mut files: Vec<AdrFile> = std::fs::read_dir(&dir)
        .expect("docs/adr")
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| valid_name(n))
        .map(|name| AdrFile {
            text: std::fs::read_to_string(dir.join(&name)).expect("read"),
            name,
        })
        .collect();
    files.sort_by(|a, b| a.name.cmp(&b.name));
    assert!(files.len() >= 43, "{}", files.len());

    let db = Database::open_in_memory().expect("db");
    let done = run(&db, &files, true);
    assert!(
        done.applied && done.problems.is_empty(),
        "{:?}",
        done.problems
    );
    assert_eq!(run(&db, &files, true).new.len(), 0, "second run is a no-op");

    let out = bundle(&db).expect("bundle");
    assert_eq!(out.len(), files.len() + 1);
    for (original, exported) in files.iter().zip(&out) {
        assert_eq!(exported.name, original.name);
        let want = format!("{}\n", original.text.trim_end());
        assert_eq!(
            exported.text,
            remind_me_core::export_seal::seal(&want),
            "{}",
            original.name
        );
    }
    let index = &out.last().expect("index").text;
    assert!(
        index.contains("| ADR-0021 |"),
        "ADR-0015 shows its successor"
    );
}

#[test]
fn a_stored_adr_is_unchanged_only_under_the_same_file_repo_and_path() {
    let db = Database::open_in_memory().expect("db");
    run(&db, &[file(1, "Accepted")], true);
    let same = [file(1, "Accepted")];
    let again = import(
        &db.store(),
        "Remind",
        "rusty-remind-me",
        "docs/adr",
        &same,
        false,
    )
    .expect("same");
    assert_eq!(again.unchanged, ["ADR-0001"]);
    // The same text under another file name, repo or directory is refused, and a
    // new ADR in the same batch is not written.
    let mut renamed = file(1, "Accepted");
    renamed.name = "0001-renamed.md".into();
    for (repo, dir, files) in [
        (
            "rusty-remind-me",
            "docs/adr",
            vec![renamed, file(2, "Accepted")],
        ),
        (
            "other-repo",
            "docs/adr",
            vec![file(1, "Accepted"), file(2, "Accepted")],
        ),
        (
            "rusty-remind-me",
            "docs/decisions",
            vec![file(1, "Accepted"), file(2, "Accepted")],
        ),
    ] {
        let r = import(&db.store(), "Remind", repo, dir, &files, true).expect("import");
        assert!(
            !r.applied && r.problems.len() == 1 && r.problems[0].contains("never overwritten"),
            "{r:?}"
        );
    }
    assert_eq!(
        bundle(&db).expect("bundle").len(),
        2,
        "still one ADR and the index"
    );
}

#[test]
fn a_malformed_stored_adr_refuses_the_import() {
    let db = Database::open_in_memory().expect("db");
    adr_row(
        &db,
        "m1",
        1,
        "0001-first.md",
        json!({"adr_sections": "not a list"}),
    );
    let r = run(&db, &[file(1, "Accepted")], true);
    assert!(!r.applied && r.problems[0].contains("malformed"), "{r:?}");
}

#[test]
fn two_stored_rows_with_one_number_refuse_an_unrelated_import() {
    let db = Database::open_in_memory().expect("db");
    adr_row(&db, "d1", 1, "0001-first.md", json!({}));
    adr_row(&db, "d2", 1, "0001-other.md", json!({}));
    let dry = run(&db, &[file(2, "Accepted")], false);
    assert!(
        dry.problems.iter().any(|p| p.contains("ADR-0001")),
        "{dry:?}"
    );
    let r = run(&db, &[file(2, "Accepted")], true);
    assert!(!r.applied);
    let live = Memories::new(&db.store())
        .live_of_type("decision")
        .expect("rows");
    assert_eq!(live.len(), 2, "nothing was written");
}
