//! `rusty-remind-me store`: check, restore and verify the SQLite store (R4).
//!
//! None of these opens the store as a node does (that runs housekeeping
//! that writes), and none touches a running daemon: they read files and
//! write only a new directory. Exit status is 1 on any finding.

use remind_me_core::{artifact_backup, dialog_backup, store_tools};
use std::path::{Path, PathBuf};

pub const USAGE: &str = "Usage:\n\
  rusty-remind-me store check [--backup DIR]\n\
      SQLite integrity and foreign-key checks on the main, dialog and artifact\n\
      files, and every body re-hashed. Default: the configured node (stop the\n\
      daemon first, it holds the file). --backup DIR checks a backup and its sibling packages.\n\
  rusty-remind-me store restore BACKUP --into DIR\n\
      Restore a `.sqlite` backup and the `.dialogs` and `.artifacts` packages\n\
      beside it as a new node directory DIR (it must not exist), then check it.\n\
  rusty-remind-me store verify PACKAGE\n\
      Check a `.dialogs`, `.artifacts` or `.sqlite` backup without restoring it.";

/// A parsed `store` command.
#[derive(Debug, PartialEq, Eq)]
pub enum Verb {
    Check { backup: Option<PathBuf> },
    Restore { backup: PathBuf, into: PathBuf },
    Verify { package: PathBuf },
}

/// Parse the arguments after `store`.
pub fn parse(args: &[String]) -> Result<Verb, String> {
    let usage = || USAGE.to_string();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["check"] => Ok(Verb::Check { backup: None }),
        ["check", "--backup", dir] => Ok(Verb::Check {
            backup: Some(dir.into()),
        }),
        ["restore", backup, "--into", into] => Ok(Verb::Restore {
            backup: backup.into(),
            into: into.into(),
        }),
        ["verify", package] => Ok(Verb::Verify {
            package: package.into(),
        }),
        _ => Err(usage()),
    }
}

/// Run `verb`, print its JSON report and return whether it found a problem.
pub fn run(verb: &Verb, db_path: &Path) -> Result<bool, Box<dyn std::error::Error>> {
    let (report, failed) = match verb {
        Verb::Check { backup: None } => {
            let report = store_tools::check(db_path)?;
            let failed = report.findings() > 0;
            (serde_json::to_value(report)?, failed)
        }
        Verb::Check { backup: Some(dir) } => {
            let report = store_tools::check_backup(dir)?;
            let failed = report.findings() > 0;
            (serde_json::to_value(report)?, failed)
        }
        Verb::Restore { backup, into } => {
            let restored = store_tools::restore(backup, into)?;
            let failed = restored.check.findings() > 0;
            (serde_json::to_value(restored)?, failed)
        }
        Verb::Verify { package } => (verify(package)?, false),
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(failed)
}

/// Verify a package by its extension; a mismatch is an error (exit 1).
fn verify(package: &Path) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let ext = package.extension().and_then(|e| e.to_str());
    let rows = match ext {
        Some(dialog_backup::EXTENSION) => dialog_backup::verify(package)?,
        Some(artifact_backup::EXTENSION) => artifact_backup::verify(package)?,
        Some("sqlite") => {
            let report = store_tools::check_backup(package)?;
            if report.findings() > 0 {
                return Err(format!("{report:?}").into());
            }
            report.store.rows
        }
        _ => {
            return Err(format!(
                "{}: not a .dialogs, .artifacts or .sqlite backup",
                package.display()
            )
            .into())
        }
    };
    Ok(serde_json::json!({ "package": package, "rows": rows }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_verbs_parse_and_anything_else_prints_the_usage() {
        assert_eq!(parse(&args(&["check"])), Ok(Verb::Check { backup: None }));
        assert_eq!(
            parse(&args(&["check", "--backup", "b.sqlite"])),
            Ok(Verb::Check {
                backup: Some("b.sqlite".into())
            })
        );
        assert_eq!(
            parse(&args(&["restore", "b.sqlite", "--into", "n"])),
            Ok(Verb::Restore {
                backup: "b.sqlite".into(),
                into: "n".into()
            })
        );
        assert_eq!(
            parse(&args(&["verify", "b.dialogs"])),
            Ok(Verb::Verify {
                package: "b.dialogs".into()
            })
        );
        for bad in [
            &[][..],
            &["restore", "b"],
            &["restore", "b", "--to", "n"],
            &["check", "x"],
            &["parity"],
        ] {
            assert!(parse(&args(bad)).unwrap_err().contains("Usage"), "{bad:?}");
        }
    }

    #[test]
    fn an_unknown_package_kind_is_refused() {
        assert!(verify(Path::new("b.zip")).is_err());
    }
}
