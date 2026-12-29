//! Which commit the build script is building, and which files say when that
//! changes. A file of its own so `tests/build_commit_test.rs` can include it.

use std::path::{Path, PathBuf};
use std::process::Command;

/// What the build script records.
pub struct Probe {
    /// The short commit, or `None` when it cannot be known.
    pub commit: Option<String>,
    /// Paths whose change can move `commit`.
    pub watch: Vec<PathBuf>,
}

/// Probe the checkout holding `manifest_dir`, a crate at `<root>/crates/<name>`.
///
/// Only a checkout rooted at that workspace counts: git also searches upward,
/// so a source archive unpacked inside another repository would otherwise
/// report that repository's commit. Uncommitted edits are not detected; the
/// commit is the one they sit on.
pub fn probe(manifest_dir: &Path) -> Probe {
    let git = |args: &[&str]| git(manifest_dir, args);
    let root = manifest_dir.ancestors().nth(2);
    let top = git(&["rev-parse", "--show-toplevel"]).map(PathBuf::from);
    let ours = match (root, top) {
        (Some(root), Some(top)) => same_dir(root, &top),
        _ => false,
    };
    if !ours {
        return Probe {
            commit: None,
            watch: Vec::new(),
        };
    }
    let commit = git(&["rev-parse", "--short=9", "HEAD"]).filter(|c| is_hex(c));
    Probe {
        commit,
        watch: watched(manifest_dir),
    }
}

/// HEAD, the branch it names and the packed refs. The branch is watched itself:
/// without a reflog a new commit moves neither `HEAD` nor `logs/HEAD`.
fn watched(manifest_dir: &Path) -> Vec<PathBuf> {
    let path = |name: &str| {
        git(manifest_dir, &["rev-parse", "--git-path", name]).map(|p| manifest_dir.join(p))
    };
    let mut names = vec!["HEAD".to_string(), "logs/HEAD".into(), "packed-refs".into()];
    let branch = git(manifest_dir, &["symbolic-ref", "-q", "HEAD"]);
    // A missing path would make Cargo rerun the script on every build.
    let mut found: Vec<PathBuf> = names
        .drain(..)
        .filter_map(|name| path(&name))
        .filter(|p| p.exists())
        .collect();
    // A packed branch has no file until the next commit writes one, so watch
    // the nearest directory that will gain it.
    if let Some(branch) = branch.and_then(|name| path(&name)) {
        found.extend(
            branch
                .ancestors()
                .find(|p| p.exists())
                .map(Path::to_path_buf),
        );
    }
    found
}

fn same_dir(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

fn is_hex(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The trimmed output of a git command run in `dir`, or `None` if it failed.
fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .ok()?;
    let text = String::from_utf8(out.stdout).ok()?;
    Some(text.trim().to_string()).filter(|t| out.status.success() && !t.is_empty())
}
