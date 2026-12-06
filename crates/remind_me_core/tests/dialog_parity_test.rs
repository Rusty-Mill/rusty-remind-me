//! The parity probe (#1655, D228): dialog keyword hits on the `memories`
//! path and the dialog store path, compared per query, read only.

#[path = "../src/test_env.rs"]
mod test_env;

use remind_me_core::blobs::BlobStore;
use remind_me_core::capture::auto_capture;
use remind_me_core::db::dialogs::{DialogLog, NewDialog};
use remind_me_core::db::memories::{Memories, NewMemory};
use remind_me_core::db::sqlite::SqliteDialogs;
use remind_me_core::dialog_parity::probe;
use remind_me_core::dialog_shadow::{ENV, MODE_ENV};
use remind_me_core::{AutoCaptureInput, Database, DIALOG_CATEGORY};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The mode settings are process-global.
static ENV_LOCK: Mutex<()> = Mutex::new(());

fn fresh(name: &str) -> (PathBuf, Database) {
    let dir = std::env::temp_dir().join(format!("rrm_parity_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    test_env::remove_var(ENV);
    test_env::set_var(MODE_ENV, "shadow");
    let db = Database::open(dir.join("remind_me.db")).unwrap();
    (dir, db)
}

fn done(dir: &Path) {
    test_env::remove_var(MODE_ENV);
    let _ = std::fs::remove_dir_all(dir);
}

fn capture(db: &Database, conversation: &str) {
    capture_tagged(db, conversation, &[]);
}

fn capture_tagged(db: &Database, conversation: &str, tags: &[&str]) {
    auto_capture(
        &db.store(),
        &AutoCaptureInput {
            conversation: conversation.into(),
            summary: "A talk.".into(),
            title: String::new(),
            tags: tags.iter().map(|t| t.to_string()).collect(),
            category: "conversation".into(),
            metadata: serde_json::json!({}),
            project: None,
        },
    )
    .unwrap();
}

fn queries(list: &[&str]) -> Vec<String> {
    list.iter().map(|q| q.to_string()).collect()
}

/// A shadow vault of three dialogs, its index built.
fn vault(name: &str) -> (PathBuf, Database) {
    let (dir, db) = fresh(name);
    capture(
        &db,
        "user: the walrus migration plan\nassistant: walrus first",
    );
    capture(&db, "user: walrus again\nassistant: and the heron cutover");
    capture(&db, "user: heron notes\nassistant: noted");
    remind_me_core::dialog_index::reindex(&db.store(), true).unwrap();
    (dir, db)
}

#[test]
fn both_paths_agree_on_a_shadow_vault() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = vault("agree");

    let report = probe(
        &db.store(),
        &queries(&["walrus", "heron cutover", "absent"]),
        20,
    )
    .unwrap();

    assert_eq!(report.findings(), 0, "{report:?}");
    assert_eq!(report.queries[0].memories.len(), 2);
    assert_eq!(report.queries[1].store.len(), 2, "either word matches");
    assert_eq!(report.empty, 1, "the query that matches nothing is shown");
    done(&dir);
}

#[test]
fn a_dialog_found_by_its_tags_only_is_found_on_both_paths() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = vault("tags");
    capture_tagged(&db, "user: the totals\nassistant: summed", &["ledger"]);
    remind_me_core::dialog_index::reindex(&db.store(), true).unwrap();

    let report = probe(&db.store(), &queries(&["ledger", "walrus"]), 20).unwrap();

    assert_eq!(report.findings(), 0, "{report:?}");
    assert_eq!(report.queries[0].memories.len(), 1);
    assert_eq!(report.queries[0].store, report.queries[0].memories);
    assert_eq!(report.ranked_apart, 0);
    done(&dir);
}

#[test]
fn a_tagged_dialog_the_store_lacks_differs() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = vault("tag_missing");
    // In `memories` only, as if never moved to the store.
    test_env::set_var(MODE_ENV, "off");
    Memories::new(&db.store())
        .insert(&NewMemory {
            category: DIALOG_CATEGORY.into(),
            tags: vec!["ledger".into()],
            metadata: serde_json::json!({"type": "dialog"}),
            ..NewMemory::new("mem_lost", "the totals", "2026-12-01T00:00:00Z")
        })
        .unwrap();
    test_env::set_var(MODE_ENV, "shadow");

    let report = probe(&db.store(), &queries(&["ledger"]), 20).unwrap();

    assert_eq!(report.differing, 1, "{report:?}");
    assert_eq!(report.queries[0].memories, ["mem_lost"]);
    assert!(report.queries[0].store.is_empty());
    done(&dir);
}

#[test]
fn a_stale_index_entry_without_a_store_row_differs() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = vault("stale_index");
    // The index still names a dialog whose store row is gone, as no write
    // path leaves it: the disposable store's delete guard is dropped first.
    let file = dir.join("remind_me.db.dialogs").join("dialogs.sqlite3");
    let conn = rusqlite::Connection::open(&file).unwrap();
    conn.execute_batch("DROP TRIGGER dialogs_no_delete")
        .unwrap();
    let gone: String = conn
        .query_row(
            "SELECT id FROM dialogs ORDER BY created_at, id LIMIT 1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    conn.execute("DELETE FROM dialogs WHERE id = ?1", [&gone])
        .unwrap();
    drop(conn);

    let report = probe(&db.store(), &queries(&["walrus"]), 20).unwrap();

    assert_eq!(report.differing, 1, "{report:?}");
    assert!(report.queries[0].memories.contains(&gone));
    assert!(!report.queries[0].store.contains(&gone));
    done(&dir);
}

#[test]
fn a_tagged_dialog_ranked_below_the_depth_is_still_in_primary() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = vault("tag_deep");
    // Ten dialogs that say "ledger" many times outrank one that only
    // carries the tag; at limit 1 the depth is 10.
    for i in 0..10 {
        capture(
            &db,
            &format!("user: ledger ledger ledger {i}\nassistant: ledger ledger"),
        );
    }
    capture_tagged(&db, "user: the totals\nassistant: summed", &["ledger"]);
    remind_me_core::dialog_index::reindex(&db.store(), true).unwrap();

    let report = probe(&db.store(), &queries(&["ledger"]), 1).unwrap();

    // Primary leads with the tagged dialog, shadow with a body match: the
    // tops differ, so the query reads deeper and is not a pass by accident.
    assert_eq!(report.queries[0].store.len(), 1, "{report:?}");
    assert_ne!(report.queries[0].store, report.queries[0].memories);
    done(&dir);
}

#[test]
fn a_dialog_whose_texts_differ_fails_and_names_its_query() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = vault("differ");
    // A row whose `memories` text and store text disagree, as no capture
    // writes them.
    test_env::set_var(MODE_ENV, "off");
    Memories::new(&db.store())
        .insert(&NewMemory {
            category: DIALOG_CATEGORY.into(),
            capture_id: Some("cap_split".into()),
            metadata: serde_json::json!({"type": "dialog", "capture_id": "cap_split"}),
            ..NewMemory::new(
                "mem_split",
                "only memories says osprey",
                "2026-12-01T00:00:00Z",
            )
        })
        .unwrap();
    let store_dir = dir.join("remind_me.db.dialogs");
    let mut log = DialogLog::new(
        SqliteDialogs::open(&store_dir).unwrap(),
        BlobStore::new(store_dir.join("blobs")),
    );
    log.record(&NewDialog {
        id: "mem_split",
        capture_id: "cap_split",
        session_id: None,
        project: None,
        created_at: "2026-12-01T00:00:00Z",
        body: "only the store says kestrel",
    })
    .unwrap();
    drop(log);
    test_env::set_var(MODE_ENV, "shadow");
    remind_me_core::dialog_index::reindex(&db.store(), true).unwrap();

    let report = probe(&db.store(), &queries(&["walrus", "osprey", "kestrel"]), 20).unwrap();

    assert_eq!(report.differing, 2, "{report:?}");
    let failed: Vec<&str> = report
        .queries
        .iter()
        .filter(|q| !q.same_ids)
        .map(|q| q.query.as_str())
        .collect();
    assert_eq!(failed, ["osprey", "kestrel"]);
    assert_eq!(report.queries[1].memories, ["mem_split"]);
    assert!(report.queries[1].store.is_empty());
    done(&dir);
}

#[test]
fn no_queries_or_a_bad_limit_is_refused() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = vault("refused");

    assert!(probe(&db.store(), &[], 20).is_err());
    assert!(probe(&db.store(), &queries(&["walrus"]), 0).is_err());
    assert!(probe(&db.store(), &queries(&["walrus"]), 101).is_err());
    done(&dir);
}

#[test]
fn no_dialog_store_is_an_error_not_a_pass() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("nostore");
    test_env::set_var(MODE_ENV, "off");
    capture(&db, "user: an unmatched word\nassistant: ok");

    let err = probe(&db.store(), &queries(&["absent"]), 20).unwrap_err();

    assert!(err.to_string().contains("dialog store"), "{err}");
    done(&dir);
}

#[test]
fn a_missing_index_is_an_error_not_a_pass() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = vault("noindex");
    let store_dir = dir.join("remind_me.db.dialogs");
    for entry in std::fs::read_dir(&store_dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if name.starts_with("dialogs-fts") {
            std::fs::remove_file(path).unwrap();
        }
    }

    let err = probe(&db.store(), &queries(&["walrus"]), 20).unwrap_err();

    assert!(err.to_string().contains("reindex"), "{err}");
    done(&dir);
}

#[test]
fn an_unbuilt_index_file_is_an_error_and_is_left_as_it_was() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = vault("unbuilt");
    let store_dir = dir.join("remind_me.db.dialogs");
    for entry in std::fs::read_dir(&store_dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if name.starts_with("dialogs-fts") {
            std::fs::remove_file(path).unwrap();
        }
    }
    let index = store_dir.join("dialogs-fts.sqlite3");
    std::fs::write(&index, b"").unwrap();

    let err = probe(&db.store(), &queries(&["nothing matches this"]), 20).unwrap_err();

    assert!(err.to_string().contains("reindex"), "{err}");
    assert_eq!(
        std::fs::metadata(&index).unwrap().len(),
        0,
        "never initialized"
    );
    done(&dir);
}

#[test]
fn a_run_where_every_query_is_empty_is_a_finding() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = vault("allempty");

    let none = probe(&db.store(), &queries(&["zebra", "okapi"]), 20).unwrap();
    let some = probe(&db.store(), &queries(&["zebra", "walrus"]), 20).unwrap();

    assert_eq!((none.empty, none.differing, none.findings()), (2, 0, 1));
    assert_eq!((some.empty, some.differing, some.findings()), (1, 0, 0));
    done(&dir);
}
