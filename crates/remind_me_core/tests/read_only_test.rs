//! Read-only node mode (R4 write fence): a fenced node serves searches and
//! leaves every row of the store as it found it.
//!
//! One test function, because it sets process-wide environment variables.

#[path = "../src/test_env.rs"]
mod test_env;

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
    let conn = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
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
        let worker = start_scheduler_for(&db.store());
        assert!(worker.is_some(), "a writable node runs its scheduler");
        worker.unwrap().stop();
        id
    };
    let before = snapshot(&file);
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

    // Background workers stand down.
    assert!(start_scheduler_for(&db.store()).is_none());
    assert!(remind_me_core::sync::retention::start_pruner_for(&db.store()).is_none());
    assert!(remind_me_core::promotion::start_nudge_for(&db.store()).is_none());
    assert!(remind_me_core::watcher::start_watcher_for(&db.store()).is_none());
    drop(db);

    assert_eq!(snapshot(&file), before, "no row changed");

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

    let _ = std::fs::remove_dir_all(&dir);
}
