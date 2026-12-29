//! The build script's commit probe, against throwaway repositories.

#[path = "../build_commit.rs"]
mod build_commit;

use build_commit::probe;
use std::path::{Path, PathBuf};
use std::process::Command;

fn git(dir: &Path, args: &[&str]) {
    let ran = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.logAllRefUpdates=false",
        ])
        .args(args)
        .output()
        .expect("git runs");
    assert!(ran.status.success(), "{args:?}: {ran:?}");
}

fn commit(dir: &Path, message: &str) {
    git(dir, &["commit", "-q", "--allow-empty", "-m", message]);
}

/// A workspace with no reflog and one commit; returns its root and crate dir.
fn workspace(name: &str) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("rrm-commit-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let krate = root.join("crates").join("core");
    std::fs::create_dir_all(&krate).unwrap();
    git(&root, &["init", "-q", "-b", "topic/x"]);
    git(&root, &["config", "core.logAllRefUpdates", "false"]);
    commit(&root, "one");
    (root, krate)
}

/// What Cargo would see of the watched paths.
fn state(watch: &[PathBuf]) -> Vec<(PathBuf, Vec<u8>)> {
    let mut seen = Vec::new();
    let mut left = watch.to_vec();
    while let Some(path) = left.pop() {
        match std::fs::read_dir(&path) {
            Ok(entries) => left.extend(entries.map(|e| e.unwrap().path())),
            Err(_) => seen.push((path.clone(), std::fs::read(&path).unwrap())),
        }
    }
    seen.sort();
    seen
}

#[test]
fn a_commit_without_a_reflog_changes_a_watched_file() {
    let (root, krate) = workspace("noreflog");
    for packed in [false, true] {
        if packed {
            git(&root, &["pack-refs", "--all"]);
        }
        let before = probe(&krate);
        let seen = state(&before.watch);
        commit(&root, "next");

        assert_ne!(state(&before.watch), seen, "packed: {packed}");
        assert_ne!(probe(&krate).commit, before.commit);
        assert!(
            before.watch.iter().all(|p| p.exists()),
            "{:?}",
            before.watch
        );
    }
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn sources_inside_another_repository_have_no_commit() {
    let (root, _) = workspace("enclosed");
    let krate = root.join("vendor/src/crates/core");
    std::fs::create_dir_all(&krate).unwrap();

    let found = probe(&krate);

    assert_eq!(found.commit, None);
    assert!(found.watch.is_empty());
    std::fs::remove_dir_all(&root).unwrap();
}
