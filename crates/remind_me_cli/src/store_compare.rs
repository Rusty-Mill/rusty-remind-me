//! `rusty-remind-me store parity|preflight --source <dir> --target <dir>`
//! (R4, card #1756): read-only checks that a copied store matches its source.
//!
//! Point both at copies or backups, never at a live store directory. SQLite
//! opens immutable; the engine has no read-only open and may recover its
//! journal or upgrade an old layout, so an engine directory must be a
//! disposable copy. Neither command runs start-up reconciliation, so
//! neither can clear a vector. Output is counts and names, no ids.

use remind_me_core::db::engine::{self, EngineTables};
use remind_me_core::db::sqlite::{self, SqliteTables};
use remind_me_core::db::Database;
use remind_me_core::{store_parity, store_preflight};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Parity,
    Preflight,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub kind: Kind,
    pub source: PathBuf,
    pub target: PathBuf,
}

impl Args {
    /// `source` and `target` must differ.
    pub fn new(kind: Kind, source: &str, target: &str) -> Result<Self, String> {
        if source == target {
            return Err("--source and --target are the same directory".into());
        }
        Ok(Self {
            kind,
            source: source.into(),
            target: target.into(),
        })
    }
}

/// Open `dir` without start-up reconciliation. The directory must hold
/// exactly one backend's files: an unrelated or empty directory is refused,
/// so a typo is never read as an empty store. SQLite opens read only; the
/// engine has no read-only open and may recover its journal or upgrade an
/// old layout, so an engine directory must be a disposable copy.
fn open(dir: &Path) -> Result<Database, Box<dyn std::error::Error>> {
    let kinds = (sqlite::holds_store(dir), engine::holds_store(dir));
    Ok(match kinds {
        (true, false) => {
            Database::open_unreconciled(Box::new(SqliteTables::open_existing_read_only(dir)?))
        }
        (false, true) => Database::open_unreconciled(Box::new(EngineTables::open(dir)?)),
        (false, false) => {
            return Err(format!("{} holds no engine or SQLite store", dir.display()).into())
        }
        (true, true) => {
            return Err(format!("{} holds both an engine and a SQLite store", dir.display()).into())
        }
    })
}

/// Run the command, printing its report. Whether there was a finding.
pub fn run(args: &Args) -> Result<bool, Box<dyn std::error::Error>> {
    let (source, target) = (open(&args.source)?, open(&args.target)?);
    let (source, target) = (source.store(), target.store());
    match args.kind {
        Kind::Preflight => {
            let checks = store_preflight::run(&source, &target)?;
            for check in &checks {
                match &check.failure {
                    None => println!("pass  {}", check.name),
                    Some(why) => println!("FAIL  {}: {why}", check.name),
                }
            }
            Ok(checks.iter().any(|c| c.failure.is_some()))
        }
        Kind::Parity => {
            let report = store_parity::compare(&source, &target)?;
            print!("{}", render(&report));
            Ok(report.findings() > 0)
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
            "{name}: {} run, {} empty, {} reordered, {} differing, {} unexercised\n",
            t.run, t.empty, t.order_differs, t.differing, t.unexercised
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

    #[test]
    fn the_same_directory_twice_is_refused() {
        assert!(Args::new(Kind::Parity, "d", "d").is_err());
        assert!(Args::new(Kind::Parity, "a", "b").is_ok());
    }

    #[test]
    fn a_missing_directory_is_refused_not_read_as_empty() {
        let err = open(Path::new("/nonexistent/store")).err().unwrap();
        assert!(err.to_string().contains("holds no engine or SQLite store"));
    }
}
