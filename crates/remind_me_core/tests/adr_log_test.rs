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
