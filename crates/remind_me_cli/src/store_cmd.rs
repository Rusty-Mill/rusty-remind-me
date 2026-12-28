//! `rusty-remind-me store`: check, restore and verify the SQLite store (R4).
//!
//! None of these opens the store as a node does (that runs housekeeping
//! that writes), and none touches a running daemon: they read files and
//! write only a new directory. Exit status is 1 on any finding.

use remind_me_core::{artifact_backup, dialog_backup, docs_backup, store_tools};
use std::path::{Path, PathBuf};

pub const USAGE: &str = "Usage:\n\
  rusty-remind-me store check [--backup DIR [--receipt FILE]]\n\
      SQLite integrity and foreign-key checks on the main, dialog, artifact and\n\
      documents files, and every body re-hashed. Default: the configured node (stop the\n\
      daemon first, it holds the file). --backup DIR checks a backup and its sibling packages.\n\
      --receipt FILE is the JSON `admin backup` printed for that backup: with it a\n\
      package the run wrote that is missing, or one it did not write, fails. Without\n\
      it only packages present are checked, so green is not proof of full-node coverage.\n\
  rusty-remind-me store restore BACKUP --into DIR [--receipt FILE]\n\
      Restore a `.sqlite` backup and the `.dialogs`, `.artifacts` and `.docs` packages\n\
      beside it as a new node directory DIR (it must not exist), then check it.\n\
  rusty-remind-me store verify PACKAGE\n\
      Check a `.dialogs`, `.artifacts`, `.docs` or `.sqlite` backup without restoring it.";

/// A parsed `store` command.
#[derive(Debug, PartialEq, Eq)]
pub enum Verb {
    Check {
        backup: Option<(PathBuf, Option<PathBuf>)>,
    },
    Restore {
        backup: PathBuf,
        into: PathBuf,
        receipt: Option<PathBuf>,
    },
    Verify {
        package: PathBuf,
    },
}

/// Parse the arguments after `store`.
pub fn parse(args: &[String]) -> Result<Verb, String> {
    let usage = || USAGE.to_string();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["check"] => Ok(Verb::Check { backup: None }),
        ["check", "--backup", dir] => Ok(Verb::Check {
            backup: Some((dir.into(), None)),
        }),
        ["check", "--backup", dir, "--receipt", receipt] => Ok(Verb::Check {
            backup: Some((dir.into(), Some(receipt.into()))),
        }),
        ["restore", backup, "--into", into] => Ok(Verb::Restore {
            backup: backup.into(),
            into: into.into(),
            receipt: None,
        }),
        ["restore", backup, "--into", into, "--receipt", receipt] => Ok(Verb::Restore {
            backup: backup.into(),
            into: into.into(),
            receipt: Some(receipt.into()),
        }),
        ["verify", package] => Ok(Verb::Verify {
            package: package.into(),
        }),
        ["copy" | "parity" | "preflight", ..] => Err(format!(
            "`store {}` is retired with the engine store (card #1756 phase H, D1226); \
             build revision ab1e4569 with `--features engine` to copy an engine store (README, section 13)\n{USAGE}",
            args[0]
        )),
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
        Verb::Check {
            backup: Some((dir, receipt)),
        } => {
            let report = store_tools::check_backup(dir, read_receipt(receipt)?.as_ref())?;
            let failed = report.findings() > 0;
            (serde_json::to_value(report)?, failed)
        }
        Verb::Restore {
            backup,
            into,
            receipt,
        } => {
            let restored = store_tools::restore(backup, into, read_receipt(receipt)?.as_ref())?;
            let failed = restored.check.findings() > 0;
            (serde_json::to_value(restored)?, failed)
        }
        Verb::Verify { package } => (verify(package)?, false),
    };
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(failed)
}

pub const LINKS_USAGE: &str = "Usage:\n\
  rusty-remind-me links backfill --dry-run\n\
      Print, as JSON, the links the backfill would add from the stored answers,\n\
      supersessions and capture ids, and the entries it would skip as dangling,\n\
      ambiguous or invalid. Read-only. There is no apply: that needs its own go.";

/// Accept only `backfill --dry-run`: the one links command there is.
pub fn parse_links(args: &[String]) -> Result<(), String> {
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["backfill", "--dry-run"] => Ok(()),
        _ => Err(LINKS_USAGE.to_string()),
    }
}

/// Print the dry-run plan; whether the store could not give one.
pub fn links_dry_run(db_path: &Path) -> Result<bool, Box<dyn std::error::Error>> {
    match store_tools::link_backfill_dry_run(db_path)? {
        Some(plan) => {
            println!("{}", serde_json::to_string_pretty(&plan)?);
            Ok(false)
        }
        None => {
            eprintln!("this store has no links table yet; open it writable once, then retry");
            Ok(true)
        }
    }
}

/// The outcome `admin backup` printed, from `path`.
fn read_receipt(
    path: &Option<PathBuf>,
) -> Result<Option<remind_me_core::backup::BackupOutcome>, Box<dyn std::error::Error>> {
    let Some(path) = path else { return Ok(None) };
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let receipt = serde_json::from_str(&text)
        .map_err(|e| format!("{}: not an `admin backup` outcome: {e}", path.display()))?;
    Ok(Some(receipt))
}

/// Verify a package by its extension; a mismatch is an error (exit 1).
fn verify(package: &Path) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
    let ext = package.extension().and_then(|e| e.to_str());
    let rows = match ext {
        Some(dialog_backup::EXTENSION) => dialog_backup::verify(package)?,
        Some(artifact_backup::EXTENSION) => artifact_backup::verify(package)?,
        Some(docs_backup::EXTENSION) => docs_backup::verify(package)?,
        Some("sqlite") => {
            let report = store_tools::check_backup(package, None)?;
            if report.findings() > 0 {
                return Err(format!("{report:?}").into());
            }
            report.store.rows
        }
        _ => {
            return Err(format!(
                "{}: not a .dialogs, .artifacts, .docs or .sqlite backup",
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
                backup: Some(("b.sqlite".into(), None))
            })
        );
        assert_eq!(
            parse(&args(&["restore", "b.sqlite", "--into", "n"])),
            Ok(Verb::Restore {
                backup: "b.sqlite".into(),
                into: "n".into(),
                receipt: None
            })
        );
        assert_eq!(
            parse(&args(&[
                "restore",
                "b",
                "--into",
                "n",
                "--receipt",
                "r.json"
            ])),
            Ok(Verb::Restore {
                backup: "b".into(),
                into: "n".into(),
                receipt: Some("r.json".into())
            })
        );
        assert_eq!(
            parse(&args(&["check", "--backup", "b", "--receipt", "r.json"])),
            Ok(Verb::Check {
                backup: Some(("b".into(), Some("r.json".into())))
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
        ] {
            assert!(parse(&args(bad)).unwrap_err().contains("Usage"), "{bad:?}");
        }
    }

    #[test]
    fn the_retired_engine_verbs_say_so() {
        for verb in [
            &["copy", "--from", "e", "--to", "s"][..],
            &["parity", "--source", "a", "--target", "b"],
            &["preflight", "--source", "a", "--target", "b"],
        ] {
            assert!(
                parse(&args(verb)).unwrap_err().contains("retired"),
                "{verb:?}"
            );
        }
    }

    #[test]
    fn links_takes_backfill_dry_run_and_nothing_else() {
        assert!(parse_links(&args(&["backfill", "--dry-run"])).is_ok());
        for bad in [&["backfill"][..], &["backfill", "--apply"], &["undo"], &[]] {
            assert_eq!(parse_links(&args(bad)).unwrap_err(), LINKS_USAGE);
        }
    }

    #[test]
    fn an_unknown_package_kind_is_refused() {
        assert!(verify(Path::new("b.zip")).is_err());
    }
}
