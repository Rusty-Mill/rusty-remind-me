//! The dialog keyword index (#1655, D212): filled after each append, caught up
//! from the store, rebuilt on request; derived, so the store is never written.

#[path = "../src/test_env.rs"]
mod test_env;

use remind_me_core::capture::auto_capture;
use remind_me_core::db::dialogs::DialogStore;
use remind_me_core::db::sqlite::SqliteDialogIndex;
use remind_me_core::dialog_index::{catch_up, index_file, rebuild, reindex, start_for};
use remind_me_core::dialog_shadow::{ENV, MODE_ENV};
use remind_me_core::{AutoCaptureInput, Database};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The mode settings are process-global.
static ENV_LOCK: Mutex<()> = Mutex::new(());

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

fn fresh(name: &str) -> (PathBuf, Database) {
    let dir = std::env::temp_dir().join(format!("rrm_index_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Database::open(dir.join("remind_me.db")).unwrap();
    (dir, db)
}

fn store_dir(dir: &Path) -> PathBuf {
    dir.join("remind_me.db.dialogs")
}

fn in_mode(mode: &str, f: impl FnOnce()) {
    test_env::remove_var(ENV);
    test_env::set_var(MODE_ENV, mode);
    f();
    test_env::remove_var(MODE_ENV);
}

fn found(dir: &Path, word: &str) -> Vec<String> {
    SqliteDialogIndex::open(&index_file(&store_dir(dir)))
        .unwrap()
        .search(word, 10)
        .unwrap()
        .into_iter()
        .map(|h| h.id)
        .collect()
}

/// The dialog store's own files, by name and bytes.
fn store_files(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<_> = std::fs::read_dir(store_dir(dir))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_string_lossy() == "dialogs.sqlite3")
        .map(|p| (p.display().to_string(), std::fs::read(&p).unwrap()))
        .collect();
    out.sort();
    out
}

#[test]
fn an_append_is_indexed_in_shadow_and_primary() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    for mode in ["shadow", "primary"] {
        let (dir, db) = fresh(mode);
        let mut made = None;
        in_mode(mode, || {
            made = Some(auto_capture(&db.store(), &input("zebrafish")).unwrap())
        });
        assert_eq!(
            found(&dir, "zebrafish"),
            [made.unwrap().dialog_id],
            "{mode}"
        );
        assert!(
            found(&dir, "About").is_empty(),
            "the summary is not a dialog"
        );
    }
}

#[test]
fn off_indexes_nothing_and_starts_no_catch_up() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("off");
    in_mode("shadow", || {
        auto_capture(&db.store(), &input("first")).unwrap();
    });
    std::fs::remove_file(index_file(&store_dir(&dir))).unwrap();
    in_mode("off", || assert!(start_for(&db.store()).is_none()));
    assert!(!index_file(&store_dir(&dir)).exists());
}

#[test]
fn catch_up_indexes_what_the_index_lacks_and_leaves_the_store_alone() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("catch_up");
    in_mode("shadow", || {
        auto_capture(&db.store(), &input("alpha")).unwrap();
        auto_capture(&db.store(), &input("beta")).unwrap();
    });
    // An index lost meanwhile: the store still holds both.
    std::fs::remove_file(index_file(&store_dir(&dir))).unwrap();
    let before = store_files(&dir);
    let first = catch_up(&store_dir(&dir)).unwrap();
    assert_eq!((first.rows, first.indexed, first.already), (2, 2, 0));
    let again = catch_up(&store_dir(&dir)).unwrap();
    assert_eq!((again.indexed, again.already), (0, 2), "idempotent");
    assert_eq!(found(&dir, "beta").len(), 1);
    assert_eq!(store_files(&dir), before, "the store is only read");
}

#[test]
fn the_catch_up_on_open_fills_a_missing_index() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("on_open");
    in_mode("shadow", || {
        auto_capture(&db.store(), &input("gamma")).unwrap();
    });
    std::fs::remove_file(index_file(&store_dir(&dir))).unwrap();
    in_mode("shadow", || start_for(&db.store()).unwrap().join().unwrap());
    assert_eq!(found(&dir, "gamma").len(), 1);
}

#[test]
fn a_full_rebuild_replaces_a_damaged_index_with_the_same_rows() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("rebuild");
    in_mode("shadow", || {
        auto_capture(&db.store(), &input("delta")).unwrap();
        auto_capture(&db.store(), &input("epsilon")).unwrap();
    });
    let live = index_file(&store_dir(&dir));
    std::fs::write(&live, b"not an index").unwrap();
    let report = rebuild(&store_dir(&dir)).unwrap();
    assert!(report.rebuilt);
    assert_eq!((report.rows, report.indexed), (2, 2));
    assert_eq!(found(&dir, "epsilon").len(), 1);
}

#[test]
fn a_full_rebuild_in_place_drops_what_the_store_does_not_hold() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("in_place");
    in_mode("shadow", || {
        auto_capture(&db.store(), &input("eta")).unwrap();
    });
    // A connection held open across the rebuild, as the catch-up thread may.
    let mut held = SqliteDialogIndex::open(&index_file(&store_dir(&dir))).unwrap();
    held.add("mem_stray", "theta").unwrap();
    let report = rebuild(&store_dir(&dir)).unwrap();
    assert_eq!((report.rows, report.indexed), (1, 1));
    assert!(
        held.search("theta", 10).unwrap().is_empty(),
        "same file, new contents"
    );
    assert_eq!(held.search("eta", 10).unwrap().len(), 1);
}

#[test]
fn a_full_rebuild_recovers_an_index_whose_pages_are_damaged() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("pages");
    in_mode("shadow", || {
        auto_capture(&db.store(), &input("kappa")).unwrap();
    });
    let live = index_file(&store_dir(&dir));
    {
        // Enough rows to span pages past the schema, then a clean close.
        let mut index = SqliteDialogIndex::open(&live).unwrap();
        for n in 0..2000 {
            index
                .add(&format!("mem_pad_{n}"), &"lambda ".repeat(20))
                .unwrap();
        }
    }
    let mut bytes = std::fs::read(&live).unwrap();
    assert!(bytes.len() > 4096 * 6, "{}", bytes.len());
    // Keep the header and schema page; damage everything after them.
    for b in &mut bytes[4096 * 2..] {
        *b = 0xA5;
    }
    std::fs::write(&live, &bytes).unwrap();
    let report = rebuild(&store_dir(&dir)).unwrap();
    assert_eq!((report.rows, report.indexed), (1, 1));
    assert_eq!(found(&dir, "kappa").len(), 1);
    assert!(found(&dir, "lambda").is_empty());
}

#[test]
fn a_damaged_body_is_not_indexed_until_it_is_repaired() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("damaged");
    let mut made = None;
    in_mode("shadow", || {
        made = Some(auto_capture(&db.store(), &input("iota")).unwrap())
    });
    let id = made.unwrap().dialog_id;
    std::fs::remove_file(index_file(&store_dir(&dir))).unwrap();
    let blobs = remind_me_core::blobs::BlobStore::new(store_dir(&dir).join("blobs"));
    let record = remind_me_core::db::sqlite::SqliteDialogs::open(&store_dir(&dir))
        .unwrap()
        .get(&id)
        .unwrap()
        .unwrap();
    let path = blobs.path(&record.body_hash);
    let good = std::fs::read(&path).unwrap();
    let mut bad = good.clone();
    bad[0] = if bad[0] == b'x' { b'y' } else { b'x' };
    std::fs::write(&path, &bad).unwrap();
    let report = catch_up(&store_dir(&dir)).unwrap();
    assert_eq!(report.unreadable, std::slice::from_ref(&id));
    std::fs::write(&path, &good).unwrap();
    let repaired = catch_up(&store_dir(&dir)).unwrap();
    assert_eq!(repaired.indexed, 1);
    assert_eq!(found(&dir, "iota"), [id]);
}

#[test]
fn a_missing_body_is_reported_not_indexed() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("unreadable");
    let mut made = None;
    in_mode("shadow", || {
        made = Some(auto_capture(&db.store(), &input("zeta")).unwrap())
    });
    std::fs::remove_file(index_file(&store_dir(&dir))).unwrap();
    std::fs::remove_dir_all(store_dir(&dir).join("blobs")).unwrap();
    let id = made.unwrap().dialog_id;
    let report = catch_up(&store_dir(&dir)).unwrap();
    assert_eq!(report.unreadable, std::slice::from_ref(&id));
    assert_eq!(report.indexed, 0);
    // A full rebuild reports the outcome of its last pass, once.
    let rebuilt = rebuild(&store_dir(&dir)).unwrap();
    assert_eq!(rebuilt.unreadable, [id]);
    assert_eq!(rebuilt.indexed, 0);
}

#[test]
fn no_dialog_store_is_none() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("none");
    assert_eq!(reindex(&db.store(), true).unwrap(), None);
    assert!(!store_dir(&dir).exists());
}

/// What a rebuild must not change: the bytes of the index file and its
/// write-ahead log, and whether its shared-memory file exists. The `-shm`
/// file's bytes are left out: SQLite rewrites them whenever any connection
/// reads, as on Windows.
fn index_files(dir: &Path) -> (Option<Vec<u8>>, Option<Vec<u8>>, bool) {
    let live = index_file(&store_dir(dir));
    let sidecar = |suffix: &str| {
        let mut name = live.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    };
    (
        std::fs::read(&live).ok(),
        std::fs::read(sidecar("-wal")).ok(),
        sidecar("-shm").exists(),
    )
}

#[test]
fn a_rebuild_whose_open_meets_a_lock_leaves_the_index_alone() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("open_locked");
    in_mode("shadow", || {
        auto_capture(&db.store(), &input("mu")).unwrap();
    });
    let live = index_file(&store_dir(&dir));
    // Another connection holds the file in rollback mode with an exclusive
    // lock, so opening it (which sets WAL mode) fails with SQLITE_BUSY.
    let other = rusqlite::Connection::open(&live).unwrap();
    other
        .execute_batch("PRAGMA journal_mode = DELETE; BEGIN EXCLUSIVE;")
        .unwrap();
    let before = index_files(&dir);
    let err = rebuild(&store_dir(&dir)).unwrap_err().to_string();
    assert!(err.contains("locked") || err.contains("busy"), "{err}");
    assert_eq!(index_files(&dir), before, "the index and sidecars are kept");
    other.execute_batch("ROLLBACK").unwrap();
    drop(other);
    assert_eq!(found(&dir, "mu").len(), 1);
}

#[test]
fn a_rebuild_that_finds_the_index_busy_leaves_it_and_its_sidecars_alone() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("busy");
    in_mode("shadow", || {
        auto_capture(&db.store(), &input("nu")).unwrap();
    });
    let mut held = SqliteDialogIndex::open(&index_file(&store_dir(&dir))).unwrap();
    let before = index_files(&dir);
    // Another writer holds the index for the whole rebuild.
    let rebuilt = held.replace_all(|_| {
        let rebuilt = rebuild(&store_dir(&dir));
        let during = index_files(&dir);
        Err::<(), _>(remind_me_core::db::StoreError::Invalid(format!(
            "{}|{}",
            rebuilt.is_err(),
            during == before
        )))
    });
    assert_eq!(rebuilt.unwrap_err().to_string(), "true|true");
    assert_eq!(
        held.search("nu", 10).unwrap().len(),
        1,
        "the index is as it was"
    );
}

#[test]
fn a_damaged_index_another_connection_holds_is_left_for_offline_recovery() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("damaged_in_use");
    in_mode("shadow", || {
        auto_capture(&db.store(), &input("xi")).unwrap();
    });
    let live = index_file(&store_dir(&dir));
    std::fs::write(&live, b"not an index").unwrap();
    // A user of the index, as another process or the catch-up thread is.
    let user =
        std::fs::File::create(remind_me_core::dialog_index::lock_file(&store_dir(&dir))).unwrap();
    user.lock_shared().unwrap();
    let err = rebuild(&store_dir(&dir)).unwrap_err().to_string();
    assert!(err.contains("offline"), "{err}");
    assert_eq!(std::fs::read(&live).unwrap(), b"not an index");
    drop(user);
    let report = rebuild(&store_dir(&dir)).unwrap();
    assert_eq!((report.rows, report.indexed), (1, 1));
}

#[test]
fn a_failed_refill_rolls_back_and_frees_the_connection() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("rollback");
    in_mode("shadow", || {
        auto_capture(&db.store(), &input("pi")).unwrap();
    });
    let mut index = SqliteDialogIndex::open(&index_file(&store_dir(&dir))).unwrap();
    let failed = index.replace_all(|index| {
        index.add("mem_half", "rho")?;
        Err::<(), _>(remind_me_core::db::StoreError::Invalid(
            "refill failed".into(),
        ))
    });
    assert_eq!(failed.unwrap_err().to_string(), "refill failed");
    assert_eq!(
        index.search("pi", 10).unwrap().len(),
        1,
        "the old index stands"
    );
    assert!(
        index.search("rho", 10).unwrap().is_empty(),
        "nothing half-written"
    );
    // No transaction is left open: another write commits on its own.
    assert!(index.add("mem_after", "sigma").unwrap());
    let other = SqliteDialogIndex::open(&index_file(&store_dir(&dir))).unwrap();
    assert_eq!(other.search("sigma", 10).unwrap().len(), 1);
}
