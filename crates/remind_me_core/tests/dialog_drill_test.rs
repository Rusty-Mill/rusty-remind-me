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
fn a_restored_package_matches_the_live_store_and_later_captures_are_drift() {
    let root = temp("pass");
    let (live, package) = packaged(&root);
    write(&live, &[("d3", "captured after the backup")]);

    let restored = restore(&package, &root.join("scratch"), Some(&live)).unwrap();
    assert_eq!(restored.dialogs, 2);
    let cmp = restored.live.clone().unwrap();
    assert_eq!((cmp.live_rows, cmp.matched, cmp.live_only), (3, 2, 1));
    assert!(!cmp.failed());

    // The digest is the restored rows', the same from any restore.
    let again = restore(&package, &root.join("scratch2"), None).unwrap();
    assert_eq!(again.store_digest, restored.store_digest);
    assert_eq!(again.live, None);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn rows_missing_or_different_in_the_live_store_fail_the_drill() {
    let root = temp("fail");
    let (_, package) = packaged(&root);
    let other = root.join("other.dialogs");
    write(&other, &[("d1", "a different body")]);

    let cmp = restore(&package, &root.join("scratch"), Some(&other))
        .unwrap()
        .live
        .unwrap();
    assert_eq!(cmp.mismatched, vec!["d1".to_string()]);
    assert_eq!(cmp.missing, vec!["d2".to_string()]);
    assert_eq!((cmp.matched, cmp.live_only), (0, 0));
    assert!(cmp.failed());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn the_drill_never_restores_over_a_store() {
    let root = temp("guard");
    let (live, package) = packaged(&root);

    let into_live = restore(&package, &live, Some(&live)).unwrap_err();
    assert!(matches!(into_live, StoreError::Invalid(_)), "{into_live}");
    // The same directory through `..` or a symlinked parent is still it.
    let dotted = root.join("backups").join("..").join("memory.db.dialogs");
    assert!(remind_me_core::dialog_drill::same_dir(&dotted, &live).unwrap());
    #[cfg(unix)]
    {
        let link = root.join("alias");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        let aliased = link.join("memory.db.dialogs");
        assert!(remind_me_core::dialog_drill::same_dir(&aliased, &live).unwrap());
        assert!(restore(&package, &aliased, Some(&live)).is_err());
    }
    assert!(!remind_me_core::dialog_drill::same_dir(&root.join("scratch"), &live).unwrap());
    let existing = restore(&package, &live, None).unwrap_err();
    assert!(matches!(existing, StoreError::Invalid(_)), "{existing}");
    let scratch = root.join("scratch");
    let no_live = restore(&package, &scratch, Some(&root.join("absent")));
    assert!(matches!(no_live, Err(StoreError::Invalid(_))));
    assert!(!scratch.exists(), "refused before restoring");
    let rows = SqliteDialogs::open_read_only(&live.join(DIALOGS_FILE))
        .unwrap()
        .count()
        .unwrap();
    assert_eq!(rows, 2, "the live store is untouched");
    let _ = std::fs::remove_dir_all(root);
}
