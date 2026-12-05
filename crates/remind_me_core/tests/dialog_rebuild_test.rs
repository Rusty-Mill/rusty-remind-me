//! The dialog rebuild check (#528, D133): replays dialogs from their
//! archived sources into a scratch store and compares, read only.
//!
//! Unix only: elsewhere the owner-only scratch is refused (a unit test in
//! `dialog_rebuild` covers that).
#![cfg(unix)]

#[path = "../src/test_env.rs"]
mod test_env;

use remind_me_core::archive::ARCHIVE_DIR_ENV;
use remind_me_core::blobs::BlobStore;
use remind_me_core::capture::auto_capture;
use remind_me_core::db::dialogs::{DialogLog, NewDialog};
use remind_me_core::db::memories::{Memories, NewMemory};
use remind_me_core::db::sqlite::SqliteDialogs;
use remind_me_core::dialog_rebuild::{check, Report, Source};
use remind_me_core::dialog_shadow::{ENV as SHADOW_ENV, MODE_ENV};
use remind_me_core::importer::TOOL_INPUT_CHARS;
use remind_me_core::skeleton::write_skeleton;
use remind_me_core::transcript::{
    capture_transcript, TranscriptRequest, MAX_DIALOG_CHARS, MESSAGE_TOOLS_ENV,
};
use remind_me_core::DIALOG_CATEGORY;
use remind_me_core::{AutoCaptureInput, Database, SkeletonWriteInput};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The archive, shadow and message-tools settings are process-global.
static LOCK: Mutex<()> = Mutex::new(());

/// A Luhn-valid card number: redaction replaces it.
const CARD: &str = "4111 1111 1111 1111";

fn fresh(name: &str) -> (PathBuf, Database) {
    let dir = std::env::temp_dir().join(format!(
        "rrm_rebuild_{name}_{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    test_env::set_var(ARCHIVE_DIR_ENV, dir.join("archive"));
    test_env::remove_var(MESSAGE_TOOLS_ENV);
    let db = Database::open(dir.join("remind_me.db")).unwrap();
    (dir, db)
}

fn done(dir: &Path) {
    test_env::remove_var(MODE_ENV);
    test_env::remove_var(ARCHIVE_DIR_ENV);
    test_env::set_var(SHADOW_ENV, "0");
    test_env::remove_var(MESSAGE_TOOLS_ENV);
    let _ = std::fs::remove_dir_all(dir);
}

fn line(n: usize, role: &str, content: serde_json::Value) -> String {
    serde_json::json!({
        "type": role,
        "uuid": format!("u-{n}"),
        "sessionId": "sess_rebuild",
        "message": { "role": role, "content": content },
    })
    .to_string()
}

fn text(n: usize, role: &str, body: &str) -> String {
    line(n, role, serde_json::json!(body))
}

/// An assistant turn that replies through the claude.ai thread tool, which
/// a capture renders in full only while that tool is a message tool.
fn posted(n: usize, body: &str) -> String {
    line(
        n,
        "assistant",
        serde_json::json!([{
            "type": "tool_use",
            "name": "mcp__hearthbot__post_message",
            "input": { "text": body },
        }]),
    )
}

/// An assistant turn that runs `command` through Bash: a capture keeps a
/// preview of its first `TOOL_INPUT_CHARS`.
fn bash(n: usize, command: &str) -> String {
    tool(n, "Bash", serde_json::json!({ "command": command }))
}

/// An assistant turn that calls `name` with `input`.
fn tool(n: usize, name: &str, input: serde_json::Value) -> String {
    line(
        n,
        "assistant",
        serde_json::json!([{ "type": "tool_use", "name": name, "input": input }]),
    )
}

fn capture(db: &Database, lines: &[String]) -> String {
    capture_as(db, "sess_rebuild", lines)
}

fn capture_as(db: &Database, session_id: &str, lines: &[String]) -> String {
    let raw = lines.join("\n") + "\n";
    let request = TranscriptRequest {
        session_id,
        cwd: None,
        reason: Some("stop"),
        context: None,
    };
    capture_transcript(&db.store(), &raw, &request)
        .unwrap()
        .capture_id
}

/// A capture with no archived source; its capture id.
fn plain(db: &Database) -> String {
    let input = AutoCaptureInput {
        conversation: "user: hi\nassistant: hello".into(),
        summary: "A greeting.".into(),
        title: String::new(),
        tags: vec![],
        category: "conversation".into(),
        metadata: serde_json::json!({}),
        project: None,
    };
    auto_capture(&db.store(), &input).unwrap().capture_id
}

/// A one-node skeleton over `lines` of `capture_id`'s dialog.
fn sketch(db: &Database, capture_id: &str, lines: (usize, usize)) {
    let mut nodes = std::collections::BTreeMap::new();
    nodes.insert("n".to_string(), lines);
    let skeleton = SkeletonWriteInput {
        capture_id: capture_id.to_string(),
        mermaid: "graph TD; n".into(),
        nodes,
    };
    write_skeleton(&db.store(), &skeleton).unwrap();
}

#[test]
fn every_archived_dialog_replays_to_its_stored_body() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("clean");
    test_env::set_var(SHADOW_ENV, "1");
    let first = [
        text(1, "user", &format!("my card is {CARD}")),
        text(2, "assistant", "noted"),
    ];
    let capture_id = capture(&db, &first);
    let mut grown = first.to_vec();
    grown.push(text(3, "user", "and one more thing"));
    capture(&db, &grown); // a continuation row
    let unsourced = plain(&db); // no source: not replayable
    sketch(&db, &capture_id, (1, 1));
    sketch(&db, &unsourced, (1, 1));
    // A fact decomposed from the capture: linked by `source_capture_id`.
    let now = chrono::Utc::now().to_rfc3339();
    let fact = NewMemory {
        source_capture_id: Some(capture_id.clone()),
        ..NewMemory::new("mem_fact", "a decomposed fact", &now)
    };
    Memories::new(&db.store()).insert(&fact).unwrap();

    let live = Memories::new(&db.store()).all_live().unwrap();
    assert!(
        live.iter().all(|m| !m.content.contains(CARD)),
        "the card was redacted"
    );
    let scratch = dir.join("scratch");
    let report = check(&db.store(), Some(&scratch), false).unwrap();

    assert_eq!(report.findings(), 0, "{report:?}");
    assert_eq!((report.dialogs, report.replayed), (3, 2));
    assert_eq!(report.not_replayable, 1);
    assert_eq!(report.not_in_store, 0);
    // One skeleton checked on replayed lines, one only on live lines.
    assert_eq!(
        (report.skeletons_replayed, report.skeletons_live_only),
        (1, 1)
    );
    assert_eq!(report.source_capture_links_unchecked, 1);
    // Both sides by kind: every live memory, and only the replayed rows.
    let live_total = Memories::new(&db.store()).all_live().unwrap().len() as u64;
    let sides = report.by_kind.values();
    assert_eq!(sides.clone().map(|k| k.live).sum::<u64>(), live_total);
    assert_eq!(sides.map(|k| k.rebuilt).sum::<u64>(), report.replayed);
    assert!(report.redact);
    assert!(!report.kept && !scratch.exists());
    done(&dir);
}

#[test]
fn a_truncated_transcript_replays_with_its_cut() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("cut");
    let long = "y".repeat(MAX_DIALOG_CHARS + 50);
    capture(
        &db,
        &[text(1, "user", "start"), text(2, "assistant", &long)],
    );

    let report = check(&db.store(), Some(&dir.join("scratch")), true).unwrap();

    assert_eq!(report.findings(), 0, "{report:?}");
    assert_eq!(report.replayed, 1);
    // Kept on request; no dialog store, so the row is counted as missing.
    assert!(report.kept && dir.join("scratch").exists());
    assert_eq!(report.not_in_store, 1);
    done(&dir);
}

#[test]
fn a_cut_row_whose_source_was_redacted_is_listed_not_replayed() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("cut_redacted");
    // The card falls in the kept tail; its replacement has another length,
    // so the archive (redacted before the cut) would cut elsewhere.
    let long = format!("{} card {CARD}", "y".repeat(MAX_DIALOG_CHARS + 50));
    capture(
        &db,
        &[text(1, "user", "start"), text(2, "assistant", &long)],
    );

    let report = check(&db.store(), Some(&dir.join("scratch")), false).unwrap();

    assert_eq!(report.findings(), 0, "{report:?}");
    assert_eq!(
        (report.replayed, report.redacted_source_differs.len()),
        (0, 1)
    );
    done(&dir);
}

#[test]
fn a_tool_line_that_renders_differently_from_a_redacted_source_is_listed() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("tool_redacted");
    let tail = "z".repeat(TOOL_INPUT_CHARS);
    // The card falls inside a cut preview; its replacement has another
    // length, so the archived (redacted) argument cuts elsewhere.
    let cut = bash(2, &format!("echo {CARD} {tail}"));
    // A numeric card in a serialised input: the archive holds it as a
    // string, so the replayed preview gains quotes.
    let numeric = tool(
        2,
        "Custom",
        serde_json::json!({ "card": 4111111111111111u64 }),
    );
    // A token whose replacement is shorter takes the argument from over the
    // cap to under it: the archive no longer shows that a cut happened.
    let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abc-DEF_123";
    let pad = "z".repeat(TOOL_INPUT_CHARS - 30);
    let shrunk = bash(2, &format!("echo {jwt} {pad}"));
    // A long command with no redaction still replays.
    let plain = bash(2, &format!("echo {tail} {tail}"));
    for (session, turn) in [
        ("sess_cut", cut),
        ("sess_num", numeric),
        ("sess_shrunk", shrunk),
        ("sess_plain", plain),
    ] {
        capture_as(&db, session, &[text(1, "user", "run it"), turn]);
    }

    let report = check(&db.store(), Some(&dir.join("scratch")), false).unwrap();

    assert_eq!(report.findings(), 0, "{report:?}");
    assert_eq!(
        (report.replayed, report.redacted_source_differs.len()),
        (1, 3)
    );
    done(&dir);
}

#[test]
fn a_changed_message_tools_setting_is_a_mismatch_and_named() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("tools");
    capture(&db, &[text(1, "user", "ask"), posted(2, "the full reply")]);
    test_env::set_var(MESSAGE_TOOLS_ENV, "");

    let scratch = dir.join("scratch");
    let report = check(&db.store(), Some(&scratch), false).unwrap();

    assert_eq!(report.replay_mismatch.len(), 1, "{report:?}");
    assert_eq!(report.message_tools.as_deref(), Some(""));
    assert!(
        report.kept && scratch.exists(),
        "a failing check keeps its scratch"
    );
    // It holds conversation bodies: owner-only, and everything in it is
    // reached through it.
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&scratch).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);
    done(&dir);
}

#[test]
fn a_skeleton_is_checked_against_the_replayed_lines() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("sketch");
    // Kept in full while the tool is a message tool: ten lines.
    let reply = (1..=10)
        .map(|n| format!("line {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    let capture_id = capture(&db, &[text(1, "user", "ask"), posted(2, &reply)]);
    let live = Memories::new(&db.store()).all_live().unwrap();
    let lines = live
        .iter()
        .find(|m| m.category == "dialog")
        .map(|m| m.content.lines().count())
        .unwrap();
    sketch(&db, &capture_id, (1, lines)); // holds on the live lines
                                          // Replayed without the message tool, the reply is a short preview.
    test_env::set_var(MESSAGE_TOOLS_ENV, "");

    let report = check(&db.store(), Some(&dir.join("scratch")), false).unwrap();

    assert_eq!(report.skeletons_replayed, 1);
    assert_eq!(report.bad_skeleton, [capture_id], "{report:?}");
    done(&dir);
}

#[test]
fn an_existing_scratch_is_refused() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("exists");
    let scratch = dir.join("scratch");
    std::fs::create_dir(&scratch).unwrap();

    assert!(check(&db.store(), Some(&scratch), false).is_err());
    done(&dir);
}

/// The dialog store beside the test database.
fn store_dir(dir: &Path) -> PathBuf {
    dir.join("remind_me.db.dialogs")
}

/// A shadow vault: two transcript rows (one a continuation) and an unsourced
/// capture, all in the store.
fn shadow_vault(name: &str) -> (PathBuf, Database) {
    let (dir, db) = fresh(name);
    test_env::set_var(SHADOW_ENV, "1");
    let first = [text(1, "user", "first"), text(2, "assistant", "noted")];
    let capture_id = capture(&db, &first);
    let mut grown = first.to_vec();
    grown.push(text(3, "user", "and one more thing"));
    capture(&db, &grown);
    plain(&db);
    sketch(&db, &capture_id, (1, 1));
    (dir, db)
}

/// The check in `mode`, keeping nothing.
fn check_in(mode: &str, db: &Database, scratch: &Path) -> Report {
    test_env::set_var(MODE_ENV, mode);
    let report = check(&db.store(), Some(scratch), false).unwrap();
    test_env::remove_var(MODE_ENV);
    report
}

#[test]
fn primary_reads_the_store_and_counts_as_shadow_does() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = shadow_vault("primary_parity");

    let shadow = check_in("shadow", &db, &dir.join("s1"));
    let primary = check_in("primary", &db, &dir.join("s2"));

    assert_eq!(shadow.source, Source::Memories);
    assert_eq!(primary.source, Source::Store);
    assert_eq!(primary.findings(), 0, "{primary:?}");
    assert_eq!(
        (primary.dialogs, primary.replayed, primary.not_replayable),
        (shadow.dialogs, shadow.replayed, shadow.not_replayable)
    );
    assert_eq!((primary.dialogs, primary.replayed), (3, 2));
    assert_eq!(
        (primary.skeletons_replayed, primary.not_in_store),
        (shadow.skeletons_replayed, 0)
    );
    assert_eq!(primary.store_only_skipped, 0);
    assert_eq!(primary.by_kind, shadow.by_kind);
    done(&dir);
}

#[test]
fn primary_skips_a_store_row_with_no_memories_row() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = shadow_vault("primary_orphan");
    let mut log = DialogLog::new(
        SqliteDialogs::open(&store_dir(&dir)).unwrap(),
        BlobStore::new(store_dir(&dir).join("blobs")),
    );
    log.record(&NewDialog {
        id: "mem_store_only",
        capture_id: "cap_store_only",
        session_id: None,
        project: None,
        created_at: "2026-12-01T00:00:00Z",
        body: "a capture whose memories write failed",
    })
    .unwrap();
    drop(log);

    let report = check_in("primary", &db, &dir.join("scratch"));

    assert_eq!(report.findings(), 0, "{report:?}");
    assert_eq!(report.store_only_skipped, 1);
    assert_eq!((report.dialogs, report.replayed), (3, 2));
    done(&dir);
}

#[test]
fn primary_finds_a_dialog_the_store_lacks_and_never_reads_memories_for_it() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = shadow_vault("primary_missing");
    test_env::set_var(SHADOW_ENV, "0");
    Memories::new(&db.store())
        .insert(&NewMemory {
            category: DIALOG_CATEGORY.into(),
            capture_id: Some("cap_unstored".into()),
            metadata: serde_json::json!({"type": "dialog", "capture_id": "cap_unstored"}),
            ..NewMemory::new("mem_unstored", "memories text", "2026-12-01T00:00:00Z")
        })
        .unwrap();

    let shadow = check_in("shadow", &db, &dir.join("s1"));
    let primary = check_in("primary", &db, &dir.join("s2"));

    assert_eq!(shadow.findings(), 0, "{shadow:?}");
    assert_eq!(primary.missing_from_store, vec!["mem_unstored".to_string()]);
    assert_eq!(primary.findings(), 1, "{primary:?}");
    assert!(primary.kept, "a finding keeps the scratch");
    done(&dir);
}

#[test]
fn primary_finds_a_missing_blob_and_falls_back_to_nothing() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = shadow_vault("primary_blob");
    std::fs::remove_dir_all(store_dir(&dir).join("blobs")).unwrap();

    let report = check_in("primary", &db, &dir.join("scratch"));

    assert_eq!(report.blob_unreadable.len(), 3, "{report:?}");
    assert_eq!(report.findings(), 3);
    assert_eq!(
        report.replayed, 0,
        "no row is replayed from memories instead"
    );
    done(&dir);
}

#[test]
fn primary_with_no_dialog_store_is_an_error() {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("primary_none");
    test_env::set_var(SHADOW_ENV, "0");
    plain(&db);
    test_env::set_var(MODE_ENV, "primary");

    let err = check(&db.store(), Some(&dir.join("scratch")), false).unwrap_err();

    assert!(err.to_string().contains("dialog store"), "{err}");
    done(&dir);
}
