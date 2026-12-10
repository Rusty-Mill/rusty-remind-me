//! Read-only node mode (R4 write fence): a fenced node serves searches and
//! leaves every row of the store as it found it.
//!
//! One test function, because it sets process-wide environment variables.

#[path = "../src/test_env.rs"]
mod test_env;

use remind_me_core::daemon::ops::{self, Op, OpReply};
use remind_me_core::db::queries;
use remind_me_core::scheduler::start_scheduler_for;
use remind_me_core::vitality::record_accesses;
use remind_me_core::{Database, MemoryAddInput, MemorySearchInput};
use rusqlite::{Connection, OpenFlags};

fn add(db: &Database, content: &str) -> String {
    queries::add_memory(
        &db.store(),
        MemoryAddInput {
            content: content.to_string(),
            category: "fact".into(),
            source: "manual".into(),
            metadata: serde_json::json!({}),
            ..Default::default()
        },
    )
    .unwrap()
    .id
}

fn search(db: &Database, query: &str) -> usize {
    let input = MemorySearchInput {
        query: query.to_string(),
        limit: 20,
        token_budget: 100_000,
        include_dormant: true,
        include_expired: true,
        ..Default::default()
    };
    queries::search_with_expansions(&db.store(), &input)
        .unwrap()
        .memories
        .len()
}

/// Every row of every readable table, as text: equal snapshots mean no write.
fn snapshot(file: &std::path::Path) -> Vec<String> {
    // Immutable, so looking never creates a `-wal` or `-shm` of its own.
    let uri = format!("file:{}?immutable=1", file.display());
    let conn = Connection::open_with_flags(
        uri,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )
    .unwrap();
    let tables: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let mut out = Vec::new();
    for table in tables {
        let Ok(mut stmt) = conn.prepare(&format!("SELECT * FROM \"{table}\"")) else {
            continue;
        };
        let cols = stmt.column_count();
        let Ok(rows) = stmt.query_map([], |r| {
            Ok((0..cols)
                .map(|i| format!("{:?}", r.get_ref(i).unwrap()))
                .collect::<Vec<_>>()
                .join("|"))
        }) else {
            continue;
        };
        out.extend(
            rows.filter_map(Result::ok)
                .map(|row| format!("{table}:{row}")),
        );
    }
    out.sort();
    out
}

/// Every file under `dir`: relative name, size and a hash of its bytes.
fn fingerprint(dir: &std::path::Path) -> Vec<String> {
    use std::hash::{Hash, Hasher};
    fn walk(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, root, out);
                continue;
            }
            let bytes = std::fs::read(&path).unwrap();
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            bytes.hash(&mut hasher);
            let name = path.strip_prefix(root).unwrap().display().to_string();
            out.push(format!("{name} {} {:x}", bytes.len(), hasher.finish()));
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

#[test]
fn a_fenced_node_serves_reads_and_changes_nothing() {
    let dir = std::env::temp_dir().join(format!("remind_me_read_only_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("memory.db");
    let file = dir.join("memory.sqlite").join("remind_me.sqlite3");

    // A writable node: the control, and the fixture.
    let id = {
        let db = Database::create_sqlite(&path).unwrap();
        let id = add(&db, "quokka sighting at the lake");
        add(&db, "numbat sighting by the road");
        id
    };
    let before = snapshot(&file);
    let files_before = fingerprint(&dir);
    assert!(!before.is_empty());

    test_env::set_var("REMIND_ME_STORE", "sqlite");
    test_env::set_var("REMIND_ME_READ_ONLY", "1");
    let db = Database::open(&path).unwrap();
    assert!(db.store().is_read_only());

    // Reads work, and recording an access is a quiet no-op.
    assert_eq!(search(&db, "quokka"), 1);
    assert_eq!(record_accesses(&db.store(), &[id]).unwrap(), 0);
    assert_eq!(db.compact_store().unwrap(), 0);

    // Writes are refused with a plain reason, whole transactions included.
    let refused = queries::add_memory(
        &db.store(),
        MemoryAddInput {
            content: "never lands".into(),
            category: "fact".into(),
            source: "manual".into(),
            metadata: serde_json::json!({}),
            ..Default::default()
        },
    )
    .unwrap_err()
    .to_string();
    assert!(refused.contains("read-only"), "{refused}");

    // Writes outside the main store are refused before any file is touched.
    let wiki_root = dir.join("wiki");
    let wiki = remind_me_core::wiki_fs::Wiki::new(&wiki_root);
    let page = wiki.write_page(&db.store(), "Quokka", "body", None);
    assert!(page.unwrap_err().to_string().contains("read-only"));
    assert!(!wiki_root.join("quokka.md").exists(), "no page file");
    for op in [
        Op::DialogsReindex { full: true },
        Op::DialogsRestoreBodies { apply: true },
        Op::WikiAutoCompile {
            max_batches: 1,
            allow_shrink: false,
        },
    ] {
        match ops::execute_on(&db, &op) {
            OpReply::Err(why) => assert!(why.contains("read-only"), "{why}"),
            OpReply::Ok(v) => panic!("{op:?} ran on a read-only node: {v}"),
        }
    }

    // The raw-archive files are refused before the blob is written.
    let archive_dir = dir.join("archive");
    test_env::set_var("REMIND_ME_ARCHIVE_DIR", archive_dir.to_str().unwrap());
    let archived =
        remind_me_core::archive::store(&db.store(), "imp_1", "chat.md", "abc123", b"raw");
    assert!(archived.unwrap_err().to_string().contains("read-only"));
    assert!(!archive_dir.exists(), "no archive blob or directory");
    let replaced = remind_me_core::archive::replace(&db.store(), "imp_1", b"raw");
    assert!(replaced.unwrap_err().to_string().contains("read-only"));
    test_env::remove_var("REMIND_ME_ARCHIVE_DIR");

    // Background workers stand down.
    assert!(start_scheduler_for(&db.store()).is_none());
    assert!(remind_me_core::sync::retention::start_pruner_for(&db.store()).is_none());
    assert!(remind_me_core::promotion::start_nudge_for(&db.store()).is_none());
    assert!(remind_me_core::watcher::start_watcher_for(&db.store()).is_none());
    drop(db);

    assert_eq!(snapshot(&file), before, "no row changed");
    assert_eq!(
        fingerprint(&dir),
        files_before,
        "no file under the store was created, resized or rewritten"
    );

    // The engine cannot be fenced: refused, not opened writable.
    test_env::set_var("REMIND_ME_STORE", "engine");
    let engine = Database::open(&path).err().unwrap().to_string();
    assert!(engine.contains("sqlite"), "{engine}");

    // A missing store is an error, never an empty node.
    test_env::set_var("REMIND_ME_STORE", "sqlite");
    let missing = dir.join("other.db");
    assert!(Database::open(&missing).is_err());
    assert!(!dir.join("other.sqlite").exists());

    // A misspelt fence is refused, not read as off.
    test_env::set_var("REMIND_ME_READ_ONLY", "yes");
    assert!(Database::open(&path).is_err());

    // The control: a writable node does run its scheduler.
    let control = Database::create_sqlite(&dir.join("control.db")).unwrap();
    let worker = start_scheduler_for(&control.store());
    assert!(worker.is_some(), "a writable node runs its scheduler");
    worker.unwrap().stop();

    let _ = std::fs::remove_dir_all(&dir);
}

/// A fixture store, cleanly closed: one memory, no sidecars.
fn fixture(dir: &std::path::Path) -> std::path::PathBuf {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).unwrap();
    let db = Database::create_sqlite(&dir.join("memory.db")).unwrap();
    add(&db, "quokka sighting at the lake");
    drop(db);
    dir.join("memory.sqlite")
}

fn open_fenced(store: &std::path::Path) -> remind_me_core::db::Result<Database> {
    let tables = remind_me_core::db::sqlite::SqliteTables::open_existing_read_only(store)?;
    Database::open_backend(Box::new(tables), Some(store.with_extension("db")))
}

#[test]
fn a_fenced_open_changes_nothing_for_wal_and_non_wal_stores() {
    let base = std::env::temp_dir().join(format!("remind_me_ro_modes_{}", std::process::id()));
    let wal = base.join("wal");
    let rollback = base.join("rollback");

    // WAL input: the header a daemon-written store carries.
    let store = fixture(&wal);
    let before = fingerprint(&wal);
    let db = open_fenced(&store).unwrap();
    assert_eq!(search(&db, "quokka"), 1);
    drop(db);
    assert_eq!(fingerprint(&wal), before, "WAL store untouched");

    // Non-WAL input: the same store switched to a rollback journal, on a
    // disposable copy.
    let store = fixture(&rollback);
    let file = store.join("remind_me.sqlite3");
    let conn = Connection::open(&file).unwrap();
    let mode: String = conn
        .query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "delete");
    drop(conn);
    let before = fingerprint(&rollback);
    let db = open_fenced(&store).unwrap();
    assert_eq!(search(&db, "quokka"), 1);
    drop(db);
    assert_eq!(fingerprint(&rollback), before, "rollback store untouched");

    // A store with a sidecar is refused, and left exactly as it was.
    let store = fixture(&base.join("sidecar"));
    let wal_file = store.join("remind_me.sqlite3-wal");
    std::fs::write(&wal_file, b"pending frames").unwrap();
    let before = fingerprint(&base.join("sidecar"));
    let refused = open_fenced(&store).err().unwrap().to_string();
    assert!(refused.contains("-wal"), "{refused}");
    assert_eq!(
        fingerprint(&base.join("sidecar")),
        before,
        "refusal touched nothing"
    );

    // A missing store is refused and nothing is created.
    let missing = base.join("none").join("memory.sqlite");
    assert!(open_fenced(&missing).is_err());
    assert!(!missing.exists());

    let _ = std::fs::remove_dir_all(&base);
}
