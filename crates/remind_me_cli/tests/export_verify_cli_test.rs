//! `export --verify` checks a generated file's seal and touches no store
//! (card #1712): CI runs it with no database at all.

use std::process::Command;

fn verify(path: &std::path::Path, db: &std::path::Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rusty-remind-me"))
        .args(["export", "--verify"])
        .arg(path)
        .env("REMIND_ME_DB_PATH", db)
        .env("REMIND_ME_DAEMON", "0")
        .output()
        .expect("the CLI binary should be runnable")
}

#[test]
fn export_verify_checks_the_seal_without_creating_a_store() {
    let dir = std::env::temp_dir().join(format!("rrm-export-verify-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let db = dir.join("store").join("remind_me.db");
    let file = dir.join("DECISIONS.md");
    let sealed = remind_me_core::export_seal::seal("# Decisions: mill\n\n| D1 | keep |\n");

    std::fs::write(&file, &sealed).expect("write");
    assert!(verify(&file, &db).status.success(), "an intact seal holds");

    std::fs::write(&file, sealed.replace("keep", "kept")).expect("write");
    let edited = verify(&file, &db);
    assert_eq!(edited.status.code(), Some(1), "a hand edit fails");
    assert!(String::from_utf8_lossy(&edited.stdout).contains("edited after generation"));

    assert!(
        !db.parent().is_some_and(|p| p.exists()),
        "--verify must not create the store's directory"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
