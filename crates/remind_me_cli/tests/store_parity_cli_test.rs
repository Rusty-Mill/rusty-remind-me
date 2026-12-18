//! `store parity` and `store preflight` on a real engine directory and a real
//! SQLite directory, run through the binary.

#![cfg(feature = "engine")]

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
    // The binary's temp directory is private to the test, so what it leaves
    // behind can be counted.
    let tmp = root.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    Command::new(env!("CARGO_BIN_EXE_rusty-remind-me"))
        .env("TMPDIR", &tmp)
        .env("TMP", &tmp)
        .env("TEMP", &tmp)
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
fn a_faithful_copy_has_zero_findings() {
    let root = scratch("ok");
    let (engine, sqlite) = stores(&root);
    let (e, s) = (engine.to_str().unwrap(), sqlite.to_str().unwrap());
    let parity = store(&["parity", "--source", e, "--target", s], &root);
    let findings = format!(
        "findings: {}",
        remind_me_core::store_parity::NOT_COMPARED.len()
    );
    assert!(text(&parity).contains(&findings), "{}", text(&parity));
    assert!(!text(&parity).contains("DIFF"), "{}", text(&parity));
    // Both directions.
    let back = store(&["parity", "--source", s, "--target", e], &root);
    assert!(text(&back).contains(&findings), "{}", text(&back));
    // Vectors are stored and no embedder is configured: preflight fails on identity only.
    let pre = store(&["preflight", "--source", e, "--target", s], &root);
    let out = text(&pre);
    assert!(out.contains("pass  raw row parity"), "{out}");
    assert!(out.contains("FAIL  embedding identity"), "{out}");
    assert!(out.contains("pass  table coverage"), "{out}");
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
    assert!(String::from_utf8_lossy(&out.stderr).contains("holds no engine or SQLite store"));
    assert!(!gone.exists());
    // An existing but empty directory is no store either, and stays empty.
    let empty = root.join("empty");
    std::fs::create_dir(&empty).unwrap();
    let out = store(
        &[
            "parity",
            "--source",
            empty.to_str().unwrap(),
            "--target",
            root.to_str().unwrap(),
        ],
        &root,
    );
    assert!(!out.status.success());
    assert_eq!(std::fs::read_dir(&empty).unwrap().count(), 0);
}

/// Every file under `dir` with its size and modified time.
fn listing(dir: &Path) -> Vec<(PathBuf, u64, std::time::SystemTime)> {
    let mut all: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| {
            let e = e.unwrap();
            let m = e.metadata().unwrap();
            (e.path(), m.len(), m.modified().unwrap())
        })
        .collect();
    all.sort();
    all
}

#[test]
fn the_sqlite_side_is_opened_immutable_and_its_directory_is_left_as_it_was() {
    let root = scratch("ro");
    let (engine, sqlite) = stores(&root);
    let (before, engine_before) = (listing(&sqlite), listing(&engine));
    let args = [
        "parity",
        "--source",
        engine.to_str().unwrap(),
        "--target",
        sqlite.to_str().unwrap(),
    ];
    store(&args, &root);
    store(&["preflight", args[1], args[2], args[3], args[4]], &root);
    assert_eq!(
        listing(&sqlite),
        before,
        "no sidecar created, nothing modified"
    );
    assert_eq!(
        listing(&engine),
        engine_before,
        "the engine directory is copied, never opened"
    );
    assert_eq!(
        std::fs::read_dir(root.join("tmp")).unwrap().count(),
        0,
        "scratch copies are removed"
    );

    let db = remind_me_core::db::sqlite::SqliteTables::open_existing_read_only(&sqlite).unwrap();
    let store = Database::open_unreconciled(Box::new(db));
    assert!(Vectors::new(&store.store())
        .put("m", 0, &[0, 0, 0, 0])
        .is_err());
}

#[test]
fn a_sqlite_store_with_unapplied_wal_content_is_refused() {
    let root = scratch("wal");
    let (_, sqlite) = stores(&root);
    std::fs::write(sqlite.join("remind_me.sqlite3-wal"), b"pending").unwrap();
    let err = remind_me_core::db::sqlite::SqliteTables::open_existing_read_only(&sqlite)
        .err()
        .unwrap();
    assert!(err.to_string().contains("exists beside the store"), "{err}");
}

#[test]
fn a_directory_name_with_uri_characters_still_opens() {
    let root = scratch("uri");
    // `?` is not a legal file name character on Windows.
    let odd = root.join(if cfg!(windows) {
        "a b#c%d"
    } else {
        "a b?c#d%e"
    });
    std::fs::create_dir(&odd).unwrap();
    let (_, sqlite) = stores(&root);
    std::fs::copy(
        sqlite.join("remind_me.sqlite3"),
        odd.join("remind_me.sqlite3"),
    )
    .unwrap();
    assert!(remind_me_core::db::sqlite::SqliteTables::open_existing_read_only(&odd).is_ok());
}

#[cfg(unix)]
#[test]
fn a_symlinked_database_file_or_a_non_utf8_path_is_refused() {
    use std::os::unix::ffi::OsStrExt;
    let root = scratch("link");
    let (_, sqlite) = stores(&root);
    let linked = root.join("linked");
    std::fs::create_dir(&linked).unwrap();
    std::os::unix::fs::symlink(
        sqlite.join("remind_me.sqlite3"),
        linked.join("remind_me.sqlite3"),
    )
    .unwrap();
    let open = remind_me_core::db::sqlite::SqliteTables::open_existing_read_only;
    assert!(open(&linked)
        .err()
        .unwrap()
        .to_string()
        .contains("symbolic link"));

    let odd = root.join(std::ffi::OsStr::from_bytes(b"bad\xff"));
    std::fs::create_dir(&odd).unwrap();
    std::fs::copy(
        sqlite.join("remind_me.sqlite3"),
        odd.join("remind_me.sqlite3"),
    )
    .unwrap();
    assert!(open(&odd)
        .err()
        .unwrap()
        .to_string()
        .contains("not a UTF-8 path"));
}

/// `store` with the embedder the vectors of [`stores`] (dim 4) were made for.
fn store_with_embedder(args: &[&str], root: &Path) -> Output {
    let tmp = root.join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    Command::new(env!("CARGO_BIN_EXE_rusty-remind-me"))
        .env("TMPDIR", &tmp)
        .arg("store")
        .args(args)
        .env("REMIND_ME_DB_PATH", root.join("never.db"))
        .env("REMIND_ME_DAEMON", "0")
        .env("REMIND_ME_EMBEDDING_BACKEND", "ollama")
        .env("REMIND_ME_EMBEDDING_DIM", "4")
        .output()
        .expect("the CLI binary should be runnable")
}

/// Whether `--apply` can publish here (needs a rename that refuses to replace).
const CAN_APPLY: bool = remind_me_core::dialog_backup::NO_REPLACE_RENAME;

/// Where `--apply` is refused it must leave neither the destination nor a partial.
fn assert_apply_refused(e: &str, root: &Path) {
    let t = root.join("out");
    let out = store_with_embedder(
        &["copy", "--from", e, "--to", t.to_str().unwrap(), "--apply"],
        root,
    );
    assert!(!out.status.success());
    assert!(!t.exists() && !root.join("out.partial").exists());
}

#[test]
fn copy_rehearses_by_default_and_renames_only_with_apply() {
    let root = scratch("copy");
    let (engine, _) = stores(&root);
    let (e, to) = (engine.to_str().unwrap(), root.join("out"));
    let t = to.to_str().unwrap();

    let dry = store_with_embedder(&["copy", "--from", e, "--to", t], &root);
    assert!(dry.status.success(), "{}", text(&dry));
    assert!(
        text(&dry).contains("dry run: no findings"),
        "{}",
        text(&dry)
    );
    assert!(!to.exists() && !root.join("out.partial").exists());

    if !CAN_APPLY {
        return assert_apply_refused(e, &root);
    }
    let applied = store_with_embedder(&["copy", "--from", e, "--to", t, "--apply"], &root);
    assert!(applied.status.success(), "{}", text(&applied));
    assert!(to.join(remind_me_core::db::sqlite::FILE).is_file());
    assert!(!root.join("out.partial").exists());
    let parity = store_with_embedder(&["parity", "--source", e, "--target", t], &root);
    assert!(parity.status.success(), "{}", text(&parity));

    // A second run refuses the existing target and leaves it alone.
    let again = store_with_embedder(&["copy", "--from", e, "--to", t, "--apply"], &root);
    assert!(!again.status.success());
    assert!(to.join(remind_me_core::db::sqlite::FILE).is_file());
}

#[test]
fn a_finding_keeps_the_partial_and_never_renames() {
    // Vectors and no configured embedder: preflight's identity check fails.
    let root = scratch("copy-finding");
    let (engine, _) = stores(&root);
    let (e, to) = (engine.to_str().unwrap(), root.join("out"));
    let t = to.to_str().unwrap();
    if !CAN_APPLY {
        return assert_apply_refused(e, &root);
    }
    let out = store(&["copy", "--from", e, "--to", t, "--apply"], &root);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out));
    assert!(!to.exists());
    assert!(root.join("out.partial").exists());
    // The partial blocks a retry until removed.
    assert!(!store(&["copy", "--from", e, "--to", t, "--apply"], &root)
        .status
        .success());
    // A rehearsal leaves nothing behind.
    let dry = store(
        &[
            "copy",
            "--from",
            e,
            "--to",
            root.join("o2").to_str().unwrap(),
        ],
        &root,
    );
    assert_eq!(dry.status.code(), Some(1));
    assert!(!root.join("o2").exists() && !root.join("o2.partial").exists());
}

#[test]
fn copy_refuses_a_source_that_is_not_an_engine_store() {
    let root = scratch("copy-bad");
    let (_, sqlite) = stores(&root);
    let out = store(
        &[
            "copy",
            "--from",
            sqlite.to_str().unwrap(),
            "--to",
            root.join("o").to_str().unwrap(),
        ],
        &root,
    );
    assert!(!out.status.success());
    assert!(!root.join("o").exists() && !root.join("o.partial").exists());
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[test]
fn a_trailing_separator_still_stages_beside_the_destination() {
    let root = scratch("copy-slash");
    let (engine, _) = stores(&root);
    if !CAN_APPLY {
        return assert_apply_refused(engine.to_str().unwrap(), &root);
    }
    let to = format!("{}/", root.join("out").display());
    let out = store_with_embedder(
        &[
            "copy",
            "--from",
            engine.to_str().unwrap(),
            "--to",
            &to,
            "--apply",
        ],
        &root,
    );
    assert!(out.status.success(), "{}", text(&out));
    assert!(root
        .join("out")
        .join(remind_me_core::db::sqlite::FILE)
        .is_file());
    assert!(!root.join("out.partial").exists());
}
