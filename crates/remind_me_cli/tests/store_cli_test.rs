//! `store check`, `store restore` and `store verify` end to end (R4 plan,
//! phase A): a SQLite node is backed up, checked, restored as a new node and
//! damaged, and the exit status follows the findings.

use remind_me_core::db::memories::{Memories, NewMemory};
use remind_me_core::db::sqlite::SqliteTables;
use remind_me_core::db::{store_kind::sqlite_dir, Database};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn store(db: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rusty-remind-me"))
        .arg("store")
        .args(args)
        .env("REMIND_ME_DB_PATH", db)
        .env("REMIND_ME_DAEMON", "0")
        .output()
        .expect("the CLI binary should be runnable")
}

/// A SQLite node with one memory, backed up; the backup's path.
fn backed_up_node(root: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let db = root.join("memory.db");
    let live = Database::create_sqlite(&db).expect("create");
    let row = NewMemory::new("m1".to_string(), "text".to_string(), "2026-12-01T00:00:00Z");
    Memories::new(&live.store()).insert(&row).expect("insert");
    drop(live);
    let live = Database::open_backend(
        Box::new(SqliteTables::open_existing(&sqlite_dir(&db)).expect("open")),
        Some(db.clone()),
    )
    .expect("database");
    let outcome = remind_me_core::backup::create_backup(&live.store(), "cli").expect("backup");
    let receipt = root.join("receipt.json");
    std::fs::write(&receipt, serde_json::to_string(&outcome).expect("json")).expect("receipt");
    (db, PathBuf::from(outcome.path), receipt)
}

#[test]
fn check_restore_and_verify_follow_the_files() {
    let root = std::env::temp_dir().join(format!("rrm-store-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("scratch dir");
    let (db, backup, receipt) = backed_up_node(&root);
    let backup_arg = backup.to_str().expect("utf-8");

    let verified = store(&db, &["verify", backup_arg]);
    assert!(verified.status.success(), "{verified:?}");
    let checked = store(&db, &["check", "--backup", backup_arg]);
    assert!(checked.status.success(), "{checked:?}");

    // The receipt says no companions were written: a main-only backup is
    // valid, and a package that shows up anyway fails the check.
    let receipt_arg = receipt.to_str().expect("utf-8");
    let with_receipt = ["check", "--backup", backup_arg, "--receipt", receipt_arg];
    let ok = store(&db, &with_receipt);
    assert!(ok.status.success(), "{ok:?}");
    std::fs::create_dir(backup.with_extension("dialogs")).expect("stray package");
    assert_eq!(store(&db, &with_receipt).status.code(), Some(1));
    std::fs::remove_dir(backup.with_extension("dialogs")).expect("remove");

    let into = root.join("restored");
    let restored = store(
        &db,
        &[
            "restore",
            backup_arg,
            "--into",
            into.to_str().expect("utf-8"),
        ],
    );
    // Restore needs a rename that refuses to replace: only these targets.
    let can_restore = cfg!(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ));
    if can_restore {
        assert!(restored.status.success(), "{restored:?}");
        assert!(String::from_utf8_lossy(&restored.stdout).contains("\"memories\": 1"));
        assert!(into.join("memory.sqlite").is_dir());
    } else {
        assert_eq!(restored.status.code(), Some(1), "refused, not half done");
        assert!(!into.exists());
    }
    let again = store(
        &db,
        &[
            "restore",
            backup_arg,
            "--into",
            into.to_str().expect("utf-8"),
        ],
    );
    assert_eq!(again.status.code(), Some(1), "never over an existing node");

    let file = backup.join("remind_me.sqlite3");
    let mut bytes = std::fs::read(&file).expect("read");
    // Everything after page 1 (the schema): a fixed mid-file range can fall on
    // an empty page whenever a table is added, and then damages nothing.
    assert!(
        bytes.len() > 4096,
        "the backup holds more than the schema page"
    );
    bytes[4096..].fill(0xA5);
    std::fs::write(&file, bytes).expect("damage");
    let damaged = store(&db, &["check", "--backup", backup_arg]);
    assert_eq!(damaged.status.code(), Some(1), "{damaged:?}");
    assert_eq!(store(&db, &["verify", backup_arg]).status.code(), Some(1));
    assert_eq!(store(&db, &["bogus"]).status.code(), Some(1));
    let _ = std::fs::remove_dir_all(&root);
}
