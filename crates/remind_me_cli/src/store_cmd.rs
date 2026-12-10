//! `rusty-remind-me store parity|preflight --source <dir> --target <dir>`
//! (R4, card #1756): read-only checks that a copied store matches its source.
//!
//! Point both at copies or backups, never at a live store directory: an
//! engine directory is opened as the engine opens it, and a running node
//! holding it refuses us. Neither command runs start-up reconciliation, so
//! neither can clear a vector. Output is counts and names, no ids.

use remind_me_core::db::engine::{self, EngineTables};
use remind_me_core::db::sqlite::{self, SqliteTables};
use remind_me_core::db::Database;
use remind_me_core::{store_parity, store_preflight};
use std::path::{Path, PathBuf};

pub const USAGE: &str =
    "Usage: rusty-remind-me store <parity|preflight> --source <dir> --target <dir>\n\
Each dir is an engine directory (memory.engine) or a SQLite store directory\n\
(memory.sqlite). Use copies or backups, never a live store: SQLite opens read\n\
only, but the engine may recover its journal or upgrade on open. Exits 1 on any\n\
finding, and parity names any group it does not compare.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Parity,
    Preflight,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub verb: Verb,
    pub source: PathBuf,
    pub target: PathBuf,
}

/// Parse the arguments after `store`.
pub fn parse(args: &[String]) -> Result<Args, String> {
    let fail = |why: String| format!("Error: {why}\n{USAGE}");
    let verb = match args.first().map(String::as_str) {
        Some("parity") => Verb::Parity,
        Some("preflight") => Verb::Preflight,
        other => return Err(fail(format!("unknown store command {other:?}"))),
    };
    let (mut source, mut target) = (None, None);
    let mut rest = args[1..].iter();
    while let Some(flag) = rest.next() {
        let slot = match flag.as_str() {
            "--source" => &mut source,
            "--target" => &mut target,
            other => return Err(fail(format!("unknown argument {other:?}"))),
        };
        let value = rest
            .next()
            .ok_or_else(|| fail(format!("{flag} expects a value")))?;
        *slot = Some(PathBuf::from(value));
    }
    let (Some(source), Some(target)) = (source, target) else {
        return Err(fail("--source and --target are required".into()));
    };
    if source == target {
        return Err(fail("--source and --target are the same directory".into()));
    }
    Ok(Args {
        verb,
        source,
        target,
    })
}

/// Open `dir` without start-up reconciliation. The directory must hold
/// exactly one backend's files: an unrelated or empty directory is refused,
/// so a typo is never read as an empty store. SQLite opens read only; the
/// engine has no read-only open and may recover its journal or upgrade an
/// old layout, so an engine directory must be a disposable copy.
fn open(dir: &Path) -> Result<Database, Box<dyn std::error::Error>> {
    let kinds = (sqlite::holds_store(dir), engine::holds_store(dir));
    Ok(match kinds {
        (true, false) => Database::open_unreconciled(Box::new(SqliteTables::open_read_only(dir)?)),
        (false, true) => Database::open_unreconciled(Box::new(EngineTables::open(dir)?)),
        (false, false) => {
            return Err(format!("{} holds no engine or SQLite store", dir.display()).into())
        }
        (true, true) => {
            return Err(format!("{} holds both an engine and a SQLite store", dir.display()).into())
        }
    })
}

/// Run the command, printing its report. The count of findings.
pub fn run(args: &Args) -> Result<usize, Box<dyn std::error::Error>> {
    let (source, target) = (open(&args.source)?, open(&args.target)?);
    let (source, target) = (source.store(), target.store());
    match args.verb {
        Verb::Preflight => {
            let checks = store_preflight::run(&source, &target)?;
            for check in &checks {
                match &check.failure {
                    None => println!("pass  {}", check.name),
                    Some(why) => println!("FAIL  {}: {why}", check.name),
                }
            }
            Ok(checks.iter().filter(|c| c.failure.is_some()).count())
        }
        Verb::Parity => {
            let report = store_parity::compare(&source, &target)?;
            print!("{}", render(&report));
            Ok(report.findings())
        }
    }
}

fn render(r: &store_parity::Report) -> String {
    let mut out = String::new();
    for t in &r.tables {
        let mark = if t.same && t.source == t.target {
            "same"
        } else {
            "DIFF"
        };
        out += &format!("{mark}  {}: {} / {}\n", t.table, t.source, t.target);
    }
    let yes = |same: bool| if same { "same" } else { "DIFF" };
    out += &format!("{}  embedding identity\n", yes(r.embedding_identity_same));
    out += &format!(
        "vitality: {} checked, {} off by more than {:e}\n",
        r.vitality_checked,
        r.vitality_off,
        store_parity::VITALITY_TOLERANCE
    );
    out += &format!(
        "entities: {} checked, {} differ; log keys differing: {}\n",
        r.entities_checked, r.entities_differing, r.log_keys_differing
    );
    for (name, t) in [
        ("keyword", &r.keyword),
        ("semantic", &r.semantic),
        ("hybrid", &r.hybrid),
    ] {
        out += &format!(
            "{name}: {} run, {} empty, {} reordered, {} differing\n",
            t.run, t.empty, t.order_differs, t.differing
        );
    }
    if !store_parity::NOT_COMPARED.is_empty() {
        out += &format!("NOT COMPARED: {}\n", store_parity::NOT_COMPARED.join(", "));
    }
    out += &format!("findings: {}\n", r.findings());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn both_verbs_parse_with_both_directories() {
        let a = parse(&args(&["parity", "--source", "e", "--target", "s"])).unwrap();
        assert_eq!(a.verb, Verb::Parity);
        assert_eq!((a.source, a.target), ("e".into(), "s".into()));
        let a = parse(&args(&["preflight", "--target", "s", "--source", "e"])).unwrap();
        assert_eq!(a.verb, Verb::Preflight);
    }

    #[test]
    fn a_missing_flag_value_stray_argument_or_same_directory_is_refused() {
        for (list, want) in [
            (&["parity", "--source", "e"][..], "required"),
            (&["parity", "--source"], "expects a value"),
            (&["parity", "x"], "unknown argument"),
            (&["copy"], "unknown store command"),
            (&[], "unknown store command"),
            (
                &["parity", "--source", "d", "--target", "d"],
                "same directory",
            ),
        ] {
            let err = parse(&args(list)).unwrap_err();
            assert!(err.contains(want), "{list:?}: {err}");
        }
    }

    #[test]
    fn a_missing_directory_is_refused_not_read_as_empty() {
        let err = open(Path::new("/nonexistent/store")).err().unwrap();
        assert!(err.to_string().contains("holds no engine or SQLite store"));
    }
}
