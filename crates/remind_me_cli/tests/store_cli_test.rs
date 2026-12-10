//! `store parity` and `store preflight` on a real engine directory and a real
//! SQLite directory, run through the binary.

use remind_me_core::db::engine::EngineTables;
use remind_me_core::db::sqlite::SqliteTables;
use remind_me_core::db::vectors::Vectors;
use remind_me_core::db::{queries, Database};
use remind_me_core::models::MemoryAddInput;
use remind_me_core::store_copy;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rrm-store-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// An engine directory with memories and vectors, and a SQLite copy of it.
fn stores(root: &Path) -> (PathBuf, PathBuf) {
    let (engine_dir, sqlite_dir) = (root.join("memory.engine"), root.join("memory.sqlite"));
    let source = Database::open_unreconciled(Box::new(EngineTables::open(&engine_dir).unwrap()));
    let target = Database::open_unreconciled(Box::new(SqliteTables::create(&sqlite_dir).unwrap()));
    for text in ["storage engines compared", "latency budget for servers"] {
        let store = source.store();
        let id = queries::add_memory(
            &store,
            MemoryAddInput {
                content: text.into(),
                ..Default::default()
            },
        )
        .unwrap()
        .id;
        Vectors::new(&store)
            .put(&id, 0, &1.0f32.to_le_bytes().repeat(4))
            .unwrap();
    }
    store_copy::copy(&source.store(), &target.store()).unwrap();
    (engine_dir, sqlite_dir)
}

fn store(args: &[&str], root: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rusty-remind-me"))
        .arg("store")
        .args(args)
        .env("REMIND_ME_DB_PATH", root.join("never.db"))
        .env("REMIND_ME_DAEMON", "0")
        .env_remove("REMIND_ME_EMBEDDING_BACKEND")
        .output()
        .expect("the CLI binary should be runnable")
}

fn text(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn a_faithful_copy_exits_zero_with_zero_findings() {
    let root = scratch("ok");
    let (engine, sqlite) = stores(&root);
    let (e, s) = (engine.to_str().unwrap(), sqlite.to_str().unwrap());
    let parity = store(&["parity", "--source", e, "--target", s], &root);
    assert!(parity.status.success(), "{}", text(&parity));
    assert!(text(&parity).contains("findings: 0"), "{}", text(&parity));
    // Both directions.
    let back = store(&["parity", "--source", s, "--target", e], &root);
    assert!(back.status.success(), "{}", text(&back));
    // Vectors are stored and no embedder is configured: preflight fails on identity only.
    let pre = store(&["preflight", "--source", e, "--target", s], &root);
    let out = text(&pre);
    assert!(out.contains("pass  raw row parity"), "{out}");
    assert!(out.contains("FAIL  embedding identity"), "{out}");
    assert_eq!(pre.status.code(), Some(1));
    assert!(
        !root.join("never.db").exists(),
        "the node's own store must not be touched"
    );
}

#[test]
fn a_changed_target_exits_one_and_names_the_table() {
    let root = scratch("diff");
    let (engine, sqlite) = stores(&root);
    {
        let target =
            Database::open_unreconciled(Box::new(SqliteTables::open_existing(&sqlite).unwrap()));
        Vectors::new(&target.store())
            .put("stray", 0, &[0, 0, 0, 0])
            .unwrap();
    }
    let out = store(
        &[
            "parity",
            "--source",
            engine.to_str().unwrap(),
            "--target",
            sqlite.to_str().unwrap(),
        ],
        &root,
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out).contains("DIFF  VecChunks"), "{}", text(&out));
}

#[test]
fn a_missing_directory_or_bad_usage_exits_nonzero_and_creates_nothing() {
    let root = scratch("bad");
    let gone = root.join("typo");
    let out = store(
        &[
            "parity",
            "--source",
            gone.to_str().unwrap(),
            "--target",
            gone.to_str().unwrap(),
        ],
        &root,
    );
    assert!(!out.status.success());
    let out = store(
        &[
            "parity",
            "--source",
            gone.to_str().unwrap(),
            "--target",
            root.to_str().unwrap(),
        ],
        &root,
    );
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("not a directory"));
    assert!(!gone.exists());
}
