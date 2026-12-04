//! Reading dialogs from the dialog store in primary mode, the after-switch
//! check, and switching modes back and forth (#1655, D211, D213, D76).

#[path = "../src/test_env.rs"]
mod test_env;

use remind_me_core::blobs::BlobStore;
use remind_me_core::capture::{auto_capture, get_capture};
use remind_me_core::db::dialogs::{DialogLog, DialogStore, NewDialog};
use remind_me_core::db::memories::{Memories, NewMemory};
use remind_me_core::db::sqlite::SqliteDialogs;
use remind_me_core::dialog_reconcile::{check, Depth};
use remind_me_core::dialog_shadow::{ENV, MODE_ENV};
use remind_me_core::{AutoCaptureInput, Database, DIALOG_CATEGORY};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The mode settings are process-global.
static ENV_LOCK: Mutex<()> = Mutex::new(());

fn fresh(name: &str) -> (PathBuf, Database) {
    let dir = std::env::temp_dir().join(format!("rrm_primary_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Database::open(dir.join("remind_me.db")).unwrap();
    (dir, db)
}

fn in_mode<T>(mode: &str, f: impl FnOnce() -> T) -> T {
    test_env::remove_var(ENV);
    test_env::set_var(MODE_ENV, mode);
    let out = f();
    test_env::remove_var(MODE_ENV);
    out
}

fn store_dir(dir: &Path) -> PathBuf {
    dir.join("remind_me.db.dialogs")
}

/// A `memories` dialog row and a store row of the same id with another body,
/// as no real capture writes them, so a read shows which one it took.
fn split_row(db: &Database, dir: &Path, store_body: Option<&str>) {
    Memories::new(&db.store())
        .insert(&NewMemory {
            category: DIALOG_CATEGORY.into(),
            capture_id: Some("cap_split".into()),
            metadata: serde_json::json!({"type": "dialog", "capture_id": "cap_split"}),
            ..NewMemory::new("mem_split", "memories text", "2026-12-01T00:00:00Z")
        })
        .unwrap();
    let mut log = DialogLog::new(
        SqliteDialogs::open(&store_dir(dir)).unwrap(),
        BlobStore::new(store_dir(dir).join("blobs")),
    );
    if let Some(body) = store_body {
        log.record(&NewDialog {
            id: "mem_split",
            capture_id: "cap_split",
            session_id: None,
            project: None,
            created_at: "2026-12-01T00:00:00Z",
            body,
        })
        .unwrap();
    }
}

#[test]
fn primary_reads_the_dialog_text_from_the_store() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("reads");
    split_row(&db, &dir, Some("store text"));
    let text = |mode: &str| {
        in_mode(mode, || {
            get_capture(&db.store(), "cap_split")
                .unwrap()
                .unwrap()
                .dialog
                .unwrap()
                .content
        })
    };
    assert_eq!(text("primary"), "store text");
    assert_eq!(text("shadow"), "memories text");
}

#[test]
fn primary_refuses_a_dialog_the_store_does_not_hold() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("missing");
    split_row(&db, &dir, None);
    let read = in_mode("primary", || get_capture(&db.store(), "cap_split"));
    let error = read.expect_err("never the memories text").to_string();
    assert!(error.contains("not in the dialog store"), "{error}");
}

#[test]
fn primary_reports_a_derived_memory_whose_capture_has_no_dialog() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, db) = fresh("unresolved");
    in_mode("primary", || {
        auto_capture(&db.store(), &input("kept")).unwrap();
    });
    Memories::new(&db.store())
        .insert(&NewMemory {
            category: "fact".into(),
            capture_id: Some("cap_gone".into()),
            ..NewMemory::new("mem_fact", "a fact", "2026-12-01T00:00:00Z")
        })
        .unwrap();
    let primary = in_mode("primary", || check(&db.store(), Depth::Quick))
        .unwrap()
        .unwrap();
    assert_eq!(primary.unresolved_capture, ["mem_fact"]);
    assert_eq!(primary.findings(), 1);
    let shadow = in_mode("shadow", || check(&db.store(), Depth::Quick))
        .unwrap()
        .unwrap();
    assert!(
        shadow.unresolved_capture.is_empty(),
        "a primary-mode check only"
    );
}

fn input(text: &str) -> AutoCaptureInput {
    AutoCaptureInput {
        conversation: format!("user: {text}\nassistant: noted"),
        summary: format!("About {text}."),
        title: String::new(),
        tags: vec![],
        category: "conversation".into(),
        metadata: serde_json::json!({}),
        project: None,
    }
}

#[test]
fn switching_modes_back_and_forth_loses_and_duplicates_nothing() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("switch");
    let mut made = Vec::new();
    for (n, mode) in ["shadow", "primary", "shadow", "primary", "primary"]
        .into_iter()
        .enumerate()
    {
        made.push(in_mode(mode, || {
            auto_capture(&db.store(), &input(&format!("turn{n}"))).unwrap()
        }));
    }
    let dialogs = SqliteDialogs::open(&store_dir(&dir)).unwrap();
    assert_eq!(dialogs.count().unwrap(), made.len() as u64);
    for capture in &made {
        assert_eq!(dialogs.for_capture(&capture.capture_id).unwrap().len(), 1);
        for mode in ["shadow", "primary"] {
            let read = in_mode(mode, || get_capture(&db.store(), &capture.capture_id));
            let dialog = read.unwrap().unwrap().dialog.unwrap();
            assert_eq!(dialog.id, capture.dialog_id, "{mode}");
        }
    }
    for mode in ["shadow", "primary"] {
        let report = in_mode(mode, || check(&db.store(), Depth::Full))
            .unwrap()
            .unwrap();
        assert_eq!(report.findings(), 0, "{mode}: {report:?}");
        assert_eq!(report.not_migrated, 0, "{mode}");
    }
}

#[test]
fn primary_reads_a_summary_filed_as_a_dialog_from_memories() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, db) = fresh("summary_dialog");
    let made = in_mode("primary", || {
        auto_capture(
            &db.store(),
            &AutoCaptureInput {
                category: DIALOG_CATEGORY.into(),
                ..input("bitterns")
            },
        )
        .unwrap()
    });
    let capture = in_mode("primary", || get_capture(&db.store(), &made.capture_id))
        .unwrap()
        .unwrap();
    assert_eq!(capture.dialog.unwrap().id, made.dialog_id);
    assert_eq!(capture.summary.unwrap().id, made.summary_id);
}
