//! `export --template adr --out DIR` (write or `--check` a directory of
//! sealed ADR files) and `adr dry-run DIR` (cards #1880, #1881).

use remind_me_core::adr_log::{self, AdrFile};
use std::path::Path;

/// Extra ADR files in `dir`: `NNNN-slug.md` names the bundle does not hold.
/// Other files, and the index, are left alone.
fn extras(dir: &Path, files: &[AdrFile]) -> Result<Vec<String>, String> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("Error: cannot read {}: {e}", dir.display())),
    };
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| adr_log::valid_name(n) && !files.iter().any(|f| &f.name == n))
        .collect();
    names.sort();
    Ok(names)
}

/// Whether `path` exists as a symlink (which a write must never follow).
fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// Write `text` as `path` through a new temporary file renamed over it, so a
/// destination that became a symlink is replaced, never written through.
fn write_file(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let tmp = path.with_extension("md.tmp");
    let fail = |e: std::io::Error| format!("Error: cannot write {}: {e}", path.display());
    let _ = std::fs::remove_file(&tmp);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(fail)?;
    file.write_all(text.as_bytes()).map_err(fail)?;
    std::fs::rename(&tmp, path).map_err(fail)
}

/// Write the bundle into `dir`, or with `check` write nothing and print a
/// `stale:` line for each file that is missing, different or extra. Returns
/// whether anything is stale (always false when writing; extras are only
/// reported, never deleted).
pub fn run(dir: &Path, bundle: &str, check: bool) -> Result<bool, String> {
    let files: Vec<AdrFile> =
        serde_json::from_str(bundle).map_err(|e| format!("Error: bad adr bundle: {e}"))?;
    let extra = extras(dir, &files)?;
    if !check {
        // Refuse before any write when a destination or extra is a symlink.
        let suspect = files
            .iter()
            .map(|f| f.name.clone())
            .chain(extra.iter().cloned());
        for name in suspect {
            if is_symlink(&dir.join(&name)) {
                return Err(format!(
                    "Error: {} is a symlink; not writing",
                    dir.join(name).display()
                ));
            }
        }
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Error: cannot create {}: {e}", dir.display()))?;
        for f in &files {
            let path = dir.join(&f.name);
            write_file(&path, &f.text)?;
        }
        for name in &extra {
            eprintln!("extra: {} (not deleted)", dir.join(name).display());
        }
        return Ok(false);
    }
    let mut stale = false;
    for f in &files {
        let path = dir.join(&f.name);
        let current = match std::fs::read(&path).map(|b| (b, is_symlink(&path))) {
            Ok((bytes, linked)) => !linked && bytes == f.text.as_bytes(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => return Err(format!("Error: cannot read {}: {e}", path.display())),
        };
        if !current {
            println!("stale: {}", path.display());
            stale = true;
        }
    }
    for name in &extra {
        println!("stale: {} (extra)", dir.join(name).display());
        stale = true;
    }
    Ok(stale)
}

/// Parse every ADR file in `dir`, render it back and report, one line per
/// file, whether it round-trips. Store-free and read-only. Returns whether
/// any file failed to parse or differs.
pub fn dry_run(dir: &Path) -> Result<bool, String> {
    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("Error: cannot read {}: {e}", dir.display()))?;
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| adr_log::valid_name(n))
        .collect();
    names.sort();
    let mut problems = false;
    for name in &names {
        let text = std::fs::read_to_string(dir.join(name))
            .map_err(|e| format!("Error: cannot read {name}: {e}"))?;
        match adr_log::dry_run(&text) {
            Ok(run) if run.diff.is_empty() => {
                println!(
                    "ok     {name}  {} {} sections",
                    run.adr.reference(),
                    run.adr.sections.len()
                );
            }
            Ok(run) => {
                problems = true;
                println!("differs {name}  {}", run.adr.reference());
                for line in &run.diff {
                    println!("    {line}");
                }
            }
            Err(why) => {
                problems = true;
                println!("error  {name}: {why}");
            }
        }
    }
    println!(
        "{} files, {}",
        names.len(),
        if problems {
            "differences found"
        } else {
            "all round-trip"
        }
    );
    Ok(problems)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle() -> String {
        let files = vec![
            AdrFile {
                name: "0001-a.md".into(),
                text: "one\n".into(),
            },
            AdrFile {
                name: "README.md".into(),
                text: "index\n".into(),
            },
        ];
        serde_json::to_string(&files).expect("json")
    }

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("rrm-adr-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn write_then_check_is_current_and_each_stale_case_is_reported() {
        let dir = scratch("check");
        assert_eq!(
            run(&dir, &bundle(), true),
            Ok(true),
            "missing directory is stale"
        );
        assert_eq!(run(&dir, &bundle(), false), Ok(false));
        assert_eq!(run(&dir, &bundle(), true), Ok(false), "current");
        std::fs::write(dir.join("0001-a.md"), "hand edit\n").expect("edit");
        assert_eq!(run(&dir, &bundle(), true), Ok(true), "edited");
        run(&dir, &bundle(), false).expect("rewrite");
        std::fs::remove_file(dir.join("README.md")).expect("rm");
        assert_eq!(run(&dir, &bundle(), true), Ok(true), "missing");
        run(&dir, &bundle(), false).expect("rewrite");
        std::fs::write(dir.join("0002-b.md"), "extra\n").expect("extra");
        std::fs::write(dir.join("notes.txt"), "ignored\n").expect("other");
        assert_eq!(run(&dir, &bundle(), true), Ok(true), "extra");
        assert_eq!(run(&dir, &bundle(), false), Ok(false));
        assert!(
            dir.join("0002-b.md").exists(),
            "an extra file is never deleted"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_destination_is_never_written_through() {
        let dir = scratch("link");
        let outside = scratch("outside");
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(&outside, "precious\n").expect("outside");
        std::os::unix::fs::symlink(&outside, dir.join("0001-a.md")).expect("link");
        assert_eq!(run(&dir, &bundle(), true), Ok(true), "a link is stale");
        assert!(run(&dir, &bundle(), false).is_err(), "refused");
        assert_eq!(
            std::fs::read_to_string(&outside).expect("read"),
            "precious\n"
        );
        assert!(
            !dir.join("README.md").exists(),
            "nothing written after a refusal"
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_file(&outside);
    }

    #[test]
    fn dry_run_flags_a_file_that_does_not_round_trip() {
        let dir = scratch("dry");
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(
            dir.join("0001-a.md"),
            "# ADR-0001: A\n\nStatus: Accepted\n\n## Context\n\nWhy.\n",
        )
        .expect("w");
        assert_eq!(dry_run(&dir), Ok(false));
        std::fs::write(
            dir.join("0002-b.md"),
            "# ADR-0002: B\n\n\n\nStatus: Accepted\n\n## Context\n\nWhy.\n",
        )
        .expect("w");
        assert_eq!(dry_run(&dir), Ok(true));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
