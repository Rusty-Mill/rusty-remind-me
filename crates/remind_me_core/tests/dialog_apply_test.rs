//! The dialog backfill apply (#528, D168): digest-gated, idempotent,
//! verified, and never writes `memories`.

#[path = "../src/test_env.rs"]
mod test_env;

use remind_me_core::blobs::BlobStore;
use remind_me_core::capture::auto_capture;
use remind_me_core::db::dialogs::{dir_beside, DialogLog, DialogStore, NewDialog};
use remind_me_core::db::memories::{Memories, MemoryEdit, NewMemory};
use remind_me_core::db::sqlite::SqliteDialogs;
use remind_me_core::dialog_apply::{apply, ApplyError, Refused};
use remind_me_core::dialog_backfill::{plan, planned};
use remind_me_core::dialog_shadow::ENV;
use remind_me_core::{AutoCaptureInput, Database};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The shadow flag is process-global.
static LOCK: Mutex<()> = Mutex::new(());

fn fresh(name: &str) -> (PathBuf, Database) {
    let dir = std::env::temp_dir().join(format!(
        "rrm_apply_{name}_{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db = Database::open(dir.join("remind_me.db")).unwrap();
    (dir, db)
}

fn capture(db: &Database, text: &str, shadow: bool) {
    test_env::set_var(ENV, if shadow { "1" } else { "0" });
    let made = auto_capture(
        &db.store(),
        &AutoCaptureInput {
            conversation: format!("user: {text}\nassistant: noted"),
            summary: format!("About {text}."),
            title: String::new(),
            tags: vec![],
            category: "conversation".into(),
            metadata: serde_json::json!({}),
            project: None,
        },
    );
    test_env::set_var(ENV, "0");
    made.unwrap();
}

/// July-style rows: no capture id, one import file each.
fn imported(db: &Database, rows: &[(&str, &str, &str)]) {
    let store = db.store();
    let memories = Memories::new(&store);
    for (id, import_id, text) in rows {
        memories
            .insert(&NewMemory {
                category: "dialog".into(),
                source: "import".into(),
                metadata: serde_json::json!({ "import_id": import_id }),
                ..NewMemory::new(*id, *text, "2026-07-31T00:00:00Z")
            })
            .unwrap();
    }
}

fn store_dir(dir: &Path) -> PathBuf {
    dir_beside(&dir.join("remind_me.db")).unwrap()
}

/// Every live memory, serialized: `Memory` has no `PartialEq`.
fn live_json(db: &Database) -> String {
    serde_json::to_string(&Memories::new(&db.store()).all_live().unwrap()).unwrap()
}

fn store_rows(dir: &Path) -> u64 {
    SqliteDialogs::open(&store_dir(dir))
        .unwrap()
        .count()
        .unwrap()
}

#[test]
fn an_approved_plan_is_appended_verified_and_backed_up_first() {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("happy");
    capture(&db, "shadowed before the apply", true);
    capture(&db, "captured with the shadow off", false);
    imported(
        &db,
        &[
            ("mem_a", "imp_1", "first file"),
            ("mem_b", "imp_2", "second file"),
        ],
    );
    let memories_before = live_json(&db);

    let p = planned(&db.store()).unwrap();
    assert_eq!(
        (p.report().would_append, p.report().already_present),
        (3, 1)
    );
    let digest = p.report().append_digest.clone();
    let target = p.report().target_digest.clone();
    let applied = apply(&db, p, &digest).unwrap();

    assert_eq!(
        (applied.appended, applied.already_present, applied.verified),
        (3, 0, 3)
    );
    assert_eq!(applied.appended_since, 0);
    let backup = applied
        .backup
        .expect("the store existed, so it was packaged");
    assert_eq!(
        remind_me_core::dialog_backup::verify(Path::new(&backup)).unwrap(),
        1
    );
    assert_eq!(store_rows(&dir), 4);
    assert_eq!(live_json(&db), memories_before, "memories is never written");

    // The store is now the target: a new dry run has nothing left to do.
    let after = plan(&db.store()).unwrap();
    assert_eq!((after.would_append, after.findings()), (0, 0));
    assert_eq!(after.target_digest, target);
    assert_eq!(after.store_digest, target);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn with_no_store_yet_the_apply_creates_it_and_takes_no_backup() {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("nostore");
    imported(&db, &[("mem_a", "imp_1", "only row")]);

    let p = planned(&db.store()).unwrap();
    let digest = p.report().append_digest.clone();
    let applied = apply(&db, p, &digest).unwrap();

    assert_eq!((applied.backup, applied.appended), (None, 1));
    assert_eq!(store_rows(&dir), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_plan_other_than_the_approved_one_is_refused() {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("refused");
    imported(&db, &[("mem_a", "imp_1", "a row")]);
    let approved = plan(&db.store()).unwrap().append_digest;
    imported(&db, &[("mem_b", "imp_1", "a row added after the dry run")]);

    let p = planned(&db.store()).unwrap();
    let refused = apply(&db, p, &approved);
    assert!(
        matches!(refused, Err(ApplyError::Refused(Refused::Digest { .. }))),
        "{refused:?}"
    );
    assert!(!store_dir(&dir).exists(), "nothing written");
    assert!(!dir.join("backups").exists(), "no backup taken");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_plan_with_findings_is_refused_at_the_write_entry_point() {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("findings");
    imported(&db, &[("mem_a", "imp_1", "a row")]);
    // A store row with no memory behind it is a finding.
    let store = store_dir(&dir);
    DialogLog::new(
        SqliteDialogs::open(&store).unwrap(),
        BlobStore::new(store.join("blobs")),
    )
    .record(&NewDialog {
        id: "mem_orphan",
        capture_id: "cap_orphan",
        session_id: None,
        project: None,
        created_at: "2026-07-31T00:00:00Z",
        body: "no memory",
    })
    .unwrap();
    let p = planned(&db.store()).unwrap();
    assert!(p.report().findings() > 0);
    let digest = p.report().append_digest.clone();

    let refused = apply(&db, p, &digest);
    assert!(
        matches!(refused, Err(ApplyError::Refused(Refused::Findings(_)))),
        "{refused:?}"
    );
    assert_eq!(store_rows(&dir), 1, "nothing appended");
    assert!(!dir.join("backups").exists(), "no backup taken");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_row_edited_after_the_plan_stops_the_apply_and_a_fresh_plan_finishes() {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("edited");
    imported(
        &db,
        &[
            ("mem_a", "imp_1", "kept"),
            ("mem_b", "imp_1", "edited later"),
        ],
    );
    let p = planned(&db.store()).unwrap();
    let digest = p.report().append_digest.clone();
    let edit = MemoryEdit {
        content: Some("edited after the plan".into()),
        ..MemoryEdit::at("2026-11-29T00:00:00Z")
    };
    Memories::new(&db.store())
        .apply_edit("mem_b", &edit)
        .unwrap();

    let err = apply(&db, p, &digest).unwrap_err().to_string();
    assert!(
        err.contains("mem_b") && err.contains("rerun the dry run"),
        "{err}"
    );

    // Resume: the dry run sees the written prefix as present, and its new
    // digest applies the rest.
    let again = planned(&db.store()).unwrap();
    assert_eq!(
        (again.report().would_append, again.report().already_present),
        (1, 1)
    );
    let digest = again.report().append_digest.clone();
    let applied = apply(&db, again, &digest).unwrap();
    assert_eq!((applied.appended, applied.verified), (1, 1));
    assert_eq!(store_rows(&dir), 2);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn rows_already_written_by_an_interrupted_run_count_as_present() {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("resume");
    imported(&db, &[("mem_a", "imp_1", "one"), ("mem_b", "imp_2", "two")]);
    let p = planned(&db.store()).unwrap();
    let first = p.appends()[0].clone();
    // An interrupted run wrote the first row, blob then row.
    let store = store_dir(&dir);
    DialogLog::new(
        SqliteDialogs::open(&store).unwrap(),
        BlobStore::new(store.join("blobs")),
    )
    .record(&NewDialog {
        id: &first.record.id,
        capture_id: &first.record.capture_id,
        session_id: first.record.session_id.as_deref(),
        project: first.record.project.as_deref(),
        created_at: &first.record.created_at,
        body: &first.row.content,
    })
    .unwrap();

    // Applying the same plan again is idempotent for that row.
    let digest = p.report().append_digest.clone();
    let applied = apply(&db, p, &digest).unwrap();
    assert_eq!(
        (applied.appended, applied.already_present, applied.verified),
        (1, 1, 2)
    );
    assert!(applied.backup.is_some());
    assert_eq!(store_rows(&dir), 2);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_damaged_blob_under_a_present_row_stops_the_apply_before_any_write() {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("damaged");
    imported(&db, &[("mem_a", "imp_1", "one"), ("mem_b", "imp_2", "two")]);
    let p = planned(&db.store()).unwrap();
    let first = p.appends()[0].clone();
    let store = store_dir(&dir);
    DialogLog::new(
        SqliteDialogs::open(&store).unwrap(),
        BlobStore::new(store.join("blobs")),
    )
    .record(&NewDialog {
        id: &first.record.id,
        capture_id: &first.record.capture_id,
        session_id: first.record.session_id.as_deref(),
        project: first.record.project.as_deref(),
        created_at: &first.record.created_at,
        body: &first.row.content,
    })
    .unwrap();
    let blob = BlobStore::new(store.join("blobs")).path(&first.record.body_hash);
    std::fs::write(&blob, b"damaged").unwrap();

    let digest = p.report().append_digest.clone();
    let err = apply(&db, p, &digest).unwrap_err();
    assert!(
        matches!(&err, ApplyError::Store(_)) && err.to_string().contains("blob"),
        "{err}"
    );
    assert_eq!(store_rows(&dir), 1, "nothing appended, no verified success");
    assert_eq!(std::fs::read(&blob).unwrap(), b"damaged");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_row_moved_to_another_import_after_the_plan_stops_the_apply() {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("regrouped");
    imported(&db, &[("mem_a", "imp_1", "same text")]);
    let p = planned(&db.store()).unwrap();
    let digest = p.report().append_digest.clone();
    let moved = MemoryEdit {
        metadata: Some(serde_json::json!({ "import_id": "imp_2" })),
        ..MemoryEdit::at("2026-07-31T00:00:00Z")
    };
    Memories::new(&db.store())
        .apply_edit("mem_a", &moved)
        .unwrap();

    let err = apply(&db, p, &digest).unwrap_err().to_string();
    assert!(err.contains("changed since the plan"), "{err}");
    assert_eq!(store_rows(&dir), 0, "the regrouped row was not written");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn rows_applied_under_a_conversation_id_pass_the_store_check() {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("split");
    let bytes = serde_json::to_vec(&serde_json::json!([
        { "uuid": "c1", "chat_messages": [
            { "sender": "human", "text": "how do tides work" },
            { "sender": "assistant", "text": "the moon pulls the sea" },
        ]},
        { "uuid": "c2", "chat_messages": [
            { "sender": "human", "text": "best bread flour" },
        ]},
    ]))
    .unwrap();
    test_env::set_var(
        remind_me_core::archive::ARCHIVE_DIR_ENV,
        dir.join("archive"),
    );
    remind_me_core::archive::store(
        &db.store(),
        "imp_split",
        "conversations.json",
        &remind_me_core::blobs::content_key(&bytes),
        &bytes,
    )
    .unwrap()
    .unwrap();
    test_env::remove_var(remind_me_core::archive::ARCHIVE_DIR_ENV);
    imported(
        &db,
        &[
            ("mem_t1", "imp_split", "how do tides work"),
            ("mem_t2", "imp_split", "the moon pulls the sea"),
            ("mem_b1", "imp_split", "best bread flour"),
        ],
    );

    let p = planned(&db.store()).unwrap();
    assert_eq!(p.report().minted_by_key["conversation"].groups, 2);
    let digest = p.report().append_digest.clone();
    apply(&db, p, &digest).unwrap();

    let check = remind_me_core::dialog_reconcile::check(
        &db.store(),
        remind_me_core::dialog_reconcile::Depth::Full,
    )
    .unwrap()
    .expect("the store exists");
    assert_eq!(
        (check.rows, check.findings(), check.not_migrated),
        (3, 0, 0)
    );

    // With the export gone, a new plan would mint one id for the whole
    // file, yet the rows already stored under conversation ids stand.
    std::fs::remove_dir_all(dir.join("archive")).unwrap();
    let after = plan(&db.store()).unwrap();
    assert!(
        !after.minted_by_key.contains_key("conversation"),
        "{after:?}"
    );
    assert_eq!(
        (after.findings(), after.already_present, after.would_append),
        (0, 3, 0)
    );
    let _ = std::fs::remove_dir_all(dir);
}
