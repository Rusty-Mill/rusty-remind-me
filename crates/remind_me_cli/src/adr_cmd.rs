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

/// Whether `path` is a regular file (not a link, FIFO, device or directory),
/// so reading it cannot block or leave the directory.
fn is_regular(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file())
}

/// Write `text` as `path` through a new temporary file renamed over it, so a
/// destination that became a symlink is replaced, never written through.
fn write_file(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("adr");
    // A hidden, per-process name created exclusively: an existing file of the
    // same name makes the write fail instead of being removed or reused.
    let tmp = path.with_file_name(format!(".{name}.adr-tmp-{}", std::process::id()));
    let fail = |e: std::io::Error| format!("Error: cannot write {}: {e}", path.display());
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(fail)?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| std::fs::rename(&tmp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.map_err(fail)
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
    let mut seen: std::collections::HashMap<u32, String> = std::collections::HashMap::new();
    for name in &names {
        if !is_regular(&dir.join(name)) {
            problems = true;
            println!("error  {name}: is not a regular file");
            continue;
        }
        let text = std::fs::read_to_string(dir.join(name))
            .map_err(|e| format!("Error: cannot read {name}: {e}"))?;
        match adr_log::dry_run(&text) {
            // Directory-level checks: the heading number is the file's
            // number, and no two files hold the same one.
            Ok(run) if name[..4].parse::<u32>().ok() != Some(run.adr.number) => {
                problems = true;
                println!(
                    "error  {name}: heading is {}, file name says {}",
                    run.adr.reference(),
                    &name[..4]
                );
            }
            Ok(run) if seen.contains_key(&run.adr.number) => {
                problems = true;
                println!(
                    "error  {name}: {} is also {}",
                    run.adr.reference(),
                    seen[&run.adr.number]
                );
            }
            Ok(run) if run.diff.is_empty() => {
                seen.insert(run.adr.number, name.clone());
                println!(
                    "ok     {name}  {} {} sections",
                    run.adr.reference(),
                    run.adr.sections.len()
                );
            }
            Ok(run) => {
                seen.insert(run.adr.number, name.clone());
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

/// `adr import DIR --project P --repo R [--path docs/adr] [--apply]`.
#[derive(Debug, PartialEq, Eq)]
pub struct ImportArgs {
    dir: std::path::PathBuf,
    project: String,
    repo: String,
    path: String,
    apply: bool,
}

pub const IMPORT_USAGE: &str = "\
Usage: rusty-remind-me adr import <DIR> --project <P> --repo <REPO> [--path docs/adr] [--apply]
  Reads DIR's NNNN-*.md files and plans their import as P's ADR decisions
  (see `adr dry-run`). Without --apply nothing is written. --apply writes
  the new ones in one transaction, and only when there is no problem. It
  never overwrites a stored ADR; a second run finds every ADR unchanged.
  REPO and --path (default docs/adr) are recorded so `export --template adr`
  can put each file back. Runs in an already-running daemon.";

pub fn parse_import(args: &[String]) -> Result<ImportArgs, String> {
    let (mut dir, mut project, mut repo, mut apply) = (None, None, None, false);
    let mut path = "docs/adr".to_string();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = |flag: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| format!("Error: {flag} needs a value.\n{IMPORT_USAGE}"))
        };
        match arg.as_str() {
            "--apply" => apply = true,
            "--project" => project = Some(value("--project")?),
            "--repo" => repo = Some(value("--repo")?),
            "--path" => path = value("--path")?,
            other if !other.starts_with("--") && dir.is_none() => dir = Some(other.into()),
            other => return Err(format!("Error: unexpected {other:?}.\n{IMPORT_USAGE}")),
        }
    }
    let need = |v: Option<String>, what: &str| {
        v.map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("Error: {what} is required.\n{IMPORT_USAGE}"))
    };
    let path = path.trim_matches('/').to_string();
    if path.is_empty()
        || path
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == "..")
    {
        return Err(format!(
            "Error: --path must be a plain relative path.\n{IMPORT_USAGE}"
        ));
    }
    Ok(ImportArgs {
        dir: dir.ok_or_else(|| format!("Error: DIR is required.\n{IMPORT_USAGE}"))?,
        project: need(project, "--project")?,
        repo: need(repo, "--repo")?,
        path,
        apply,
    })
}

/// Read the files, run the import in the daemon and print the report.
/// Returns whether there were problems.
pub fn import(db_path: &Path, args: ImportArgs) -> Result<bool, Box<dyn std::error::Error>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&args.dir)
        .map_err(|e| format!("Error: cannot read {}: {e}", args.dir.display()))?
    {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if !adr_log::valid_name(&name) {
            continue;
        }
        let file = args.dir.join(&name);
        if !is_regular(&file) {
            return Err(format!("Error: {} is not a regular file", file.display()).into());
        }
        let text = std::fs::read_to_string(&file)
            .map_err(|e| format!("Error: cannot read {}: {e}", file.display()))?;
        files.push(AdrFile { name, text });
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    let mut daemon = crate::daemon::existing_daemon(db_path)?;
    let report: adr_log::ImportReport = daemon
        .call(&remind_me_core::daemon::ops::Op::AdrImport {
            project: args.project,
            repo: args.repo,
            dir: args.path,
            files,
            apply: args.apply,
        })?
        .into_result()?;
    println!("new {}: {}", report.new.len(), report.new.join(" "));
    println!(
        "unchanged {}: {}",
        report.unchanged.len(),
        report.unchanged.join(" ")
    );
    for note in &report.notes {
        println!("note: {note}");
    }
    for problem in &report.problems {
        println!("problem: {problem}");
    }
    println!(
        "{}",
        match (report.applied, args.apply, report.problems.is_empty()) {
            (true, _, _) => "applied",
            (false, _, false) => "refused: nothing written",
            (false, true, true) => "nothing to write",
            (false, false, true) => "dry run: nothing written (add --apply to write)",
        }
    );
    Ok(!report.problems.is_empty())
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
    fn writing_keeps_unrelated_files_even_ones_named_like_temporaries() {
        let dir = scratch("keep");
        std::fs::create_dir_all(&dir).expect("dir");
        for name in ["0001-a.md.tmp", "README.md.tmp", "notes.txt"] {
            std::fs::write(dir.join(name), "mine\n").expect("seed");
        }
        assert_eq!(run(&dir, &bundle(), false), Ok(false));
        for name in ["0001-a.md.tmp", "README.md.tmp", "notes.txt"] {
            assert_eq!(
                std::fs::read_to_string(dir.join(name)).expect("read"),
                "mine\n",
                "{name}"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_args_need_a_dir_project_repo_and_a_plain_path() {
        let a = |s: &[&str]| parse_import(&s.iter().map(|x| x.to_string()).collect::<Vec<_>>());
        let ok = a(&["d", "--project", "p", "--repo", "r", "--apply"]).expect("ok");
        assert_eq!((ok.path.as_str(), ok.apply), ("docs/adr", true));
        assert!(a(&["d", "--project", "p"]).is_err(), "repo");
        assert!(a(&["--project", "p", "--repo", "r"]).is_err(), "dir");
        assert!(a(&["d", "--project", "p", "--repo", "r", "--path", "../x"]).is_err());
        assert!(
            a(&["d", "e", "--project", "p", "--repo", "r"]).is_err(),
            "two dirs"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_is_refused_without_being_opened() {
        let dir = scratch("fifo");
        std::fs::create_dir_all(&dir).expect("dir");
        let made = std::process::Command::new("mkfifo")
            .arg(dir.join("0001-a.md"))
            .status();
        if made.is_ok_and(|s| s.success()) {
            assert!(!is_regular(&dir.join("0001-a.md")));
            assert_eq!(dry_run(&dir), Ok(true), "reported, not blocked on");
        }
        let _ = std::fs::remove_dir_all(&dir);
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

    fn adr(number: u32) -> String {
        format!("# ADR-{number:04}: T\n\nStatus: Accepted\n\n## Context\n\nWhy.\n")
    }

    #[test]
    fn dry_run_refuses_a_directory_that_is_not_import_ready() {
        let dir = scratch("ready");
        std::fs::create_dir_all(&dir).expect("dir");
        let put = |name: &str, text: &str| std::fs::write(dir.join(name), text).expect("write");
        // A clean multi-file control.
        put("0001-a.md", &adr(1));
        put("0002-b.md", &adr(2));
        assert_eq!(dry_run(&dir), Ok(false), "clean control");
        // Two files with the same heading number.
        put("0003-c.md", &adr(2));
        assert_eq!(dry_run(&dir), Ok(true), "duplicate heading number");
        // A heading that disagrees with its file name.
        put("0003-c.md", &adr(9));
        assert_eq!(dry_run(&dir), Ok(true), "name and heading differ");
        put("0003-c.md", &adr(3));
        assert_eq!(dry_run(&dir), Ok(false), "fixed");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
