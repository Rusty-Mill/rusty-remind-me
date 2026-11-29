//! The dialog package restore drill (#528, D169): restore into a new
//! directory, then every restored row must be in the live store as is.

use remind_me_core::blobs::BlobStore;
use remind_me_core::db::dialogs::DialogStore;
use remind_me_core::db::dialogs::{DialogLog, NewDialog};
use remind_me_core::db::sqlite::{SqliteDialogs, DIALOGS_FILE};
use remind_me_core::db::StoreError;
use remind_me_core::dialog_backup;
use remind_me_core::dialog_drill::restore;
use std::path::{Path, PathBuf};

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rrm_drill_{name}_{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Append `(id, body)` rows to the store directory `dir`.
fn write(dir: &Path, rows: &[(&str, &str)]) {
    let mut log = DialogLog::new(
        SqliteDialogs::open(dir).unwrap(),
        BlobStore::new(dir.join("blobs")),
    );
    for (id, body) in rows {
        log.record(&NewDialog {
            id,
            capture_id: "cap_1",
            session_id: None,
            project: None,
            created_at: "2026-11-29T00:00:00Z",
            body,
        })
        .unwrap();
    }
}

/// A live store with two rows and a package of it.
fn packaged(root: &Path) -> (PathBuf, PathBuf) {
    let live = root.join("memory.db.dialogs");
    write(&live, &[("d1", "first"), ("d2", "second")]);
    let package = root.join("backups").join("drill.dialogs");
    std::fs::create_dir_all(package.parent().unwrap()).unwrap();
    assert_eq!(dialog_backup::create(&live, &package).unwrap(), 2);
    (live, package)
}

#[test]
#[cfg_attr(
    not(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )),
    ignore = "restore fails closed without a rename that refuses to replace"
)]
fn a_restored_package_matches_the_live_store_and_later_captures_are_drift() {
    let root = temp("pass");
    let (live, package) = packaged(&root);
    write(&live, &[("d3", "captured after the backup")]);

    let restored = restore(&package, &root.join("scratch"), &live, true).unwrap();
    assert_eq!(restored.dialogs, 2);
    let cmp = restored.live.clone().unwrap();
    assert_eq!((cmp.live_rows, cmp.matched, cmp.live_only), (3, 2, 1));
    assert!(!cmp.failed());

    // The digest is the restored rows', the same from any restore.
    let again = restore(&package, &root.join("scratch2"), &live, false).unwrap();
    assert_eq!(again.store_digest, restored.store_digest);
    assert_eq!(again.live, None);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
#[cfg_attr(
    not(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )),
    ignore = "restore fails closed without a rename that refuses to replace"
)]
fn rows_missing_or_different_in_the_live_store_fail_the_drill() {
    let root = temp("fail");
    let (_, package) = packaged(&root);
    let other = root.join("other.dialogs");
    write(&other, &[("d1", "a different body")]);

    let cmp = restore(&package, &root.join("scratch"), &other, true)
        .unwrap()
        .live
        .unwrap();
    assert_eq!(cmp.mismatched, vec!["d1".to_string()]);
    assert_eq!(cmp.missing, vec!["d2".to_string()]);
    assert_eq!((cmp.matched, cmp.live_only), (0, 0));
    assert!(cmp.failed());
    let _ = std::fs::remove_dir_all(root);
}

/// Refused with nothing written: no scratch store and the live rows kept.
fn refused(package: &Path, into: &Path, live: &Path, compare_live: bool) {
    let had_store = into.join(DIALOGS_FILE).exists();
    let err = restore(package, into, live, compare_live).unwrap_err();
    assert!(matches!(err, StoreError::Invalid(_)), "{err}");
    assert_eq!(
        into.join(DIALOGS_FILE).exists(),
        had_store,
        "nothing restored at {}",
        into.display()
    );
}

fn live_rows(live: &Path) -> u64 {
    SqliteDialogs::open_read_only(&live.join(DIALOGS_FILE))
        .unwrap()
        .count()
        .unwrap()
}

#[test]
fn a_scratch_restore_never_touches_or_nests_in_the_live_store() {
    let root = temp("guard");
    let (live, package) = packaged(&root);

    for compare_live in [true, false] {
        // The live store itself, spelled directly, through `..`, or through
        // a symlinked parent.
        refused(&package, &live, &live, compare_live);
        let dotted = root.join("backups").join("..").join("memory.db.dialogs");
        refused(&package, &dotted, &live, compare_live);
        #[cfg(unix)]
        {
            let link = root.join(format!("alias_{compare_live}"));
            std::os::unix::fs::symlink(&root, &link).unwrap();
            refused(
                &package,
                &link.join("memory.db.dialogs"),
                &live,
                compare_live,
            );
        }
        // Inside the live store, existing or not yet.
        refused(&package, &live.join("scratch"), &live, compare_live);
        refused(
            &package,
            &live.join("blobs").join("scratch"),
            &live,
            compare_live,
        );
        // A directory that holds the live store.
        refused(&package, &root, &live, compare_live);
    }
    assert_eq!(live_rows(&live), 2, "the live store is untouched");
    assert!(!live.join("scratch").exists());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_restore_whose_staging_directory_holds_the_live_store_is_refused() {
    let root = temp("staging");
    let (_, package) = packaged(&root);
    // The live store sits inside what would be `<into>.partial`.
    let live = root.join("drill.partial").join("memory.db.dialogs");
    write(&live, &[("d1", "first")]);

    for compare_live in [true, false] {
        refused(&package, &root.join("drill"), &live, compare_live);
    }
    assert_eq!(live_rows(&live), 1, "the live store survives");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn an_existing_staging_directory_is_kept_and_nothing_is_published() {
    let root = temp("stale");
    let (live, package) = packaged(&root);
    let into = root.join("scratch");
    let staging = root.join("scratch.partial");
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join("unrelated.txt"), b"keep me").unwrap();

    refused(&package, &into, &live, false);
    assert_eq!(
        std::fs::read(staging.join("unrelated.txt")).unwrap(),
        b"keep me"
    );
    assert!(!into.exists(), "nothing published");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
#[cfg_attr(
    not(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )),
    ignore = "restore fails closed without a rename that refuses to replace"
)]
fn the_live_path_is_refused_even_while_its_store_is_moved_aside() {
    let root = temp("aside");
    let (live, package) = packaged(&root);
    let aside = root.join("memory.db.dialogs.aside");
    std::fs::rename(&live, &aside).unwrap();

    refused(&package, &live, &live, false);
    assert!(!live.exists(), "no store published at the live path");
    // An operator restores beside it and moves it into place offline.
    let beside = root.join("memory.db.dialogs.restored");
    assert_eq!(restore(&package, &beside, &live, false).unwrap().dialogs, 2);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_scratch_restore_refuses_an_existing_target_or_a_missing_live_store() {
    let root = temp("refuse");
    let (live, package) = packaged(&root);
    let taken = root.join("taken");
    std::fs::create_dir_all(&taken).unwrap();
    assert!(matches!(
        restore(&package, &taken, &live, false),
        Err(StoreError::Invalid(_))
    ));
    let scratch = root.join("scratch");
    refused(&package, &scratch, &root.join("absent"), true);
    assert!(!scratch.exists(), "refused before restoring");
    // On Unix, `..` below the part that exists cannot be resolved. Windows
    // collapses `..` lexically in `std::path::absolute`, as its filesystem
    // does, so there the path is simply `root\x`.
    #[cfg(unix)]
    refused(
        &package,
        &root.join("new").join("..").join("x"),
        &live,
        false,
    );
    let _ = std::fs::remove_dir_all(root);
}
