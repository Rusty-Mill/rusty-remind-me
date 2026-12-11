//! `rusty-remind-me store copy --from <engine dir> --to <dir> [--apply]`
//! (R4, card #1756): copy an engine store into a new SQLite store.
//!
//! Point `--from` at a backup, never a live store (the engine is opened from
//! a private copy, as in `store parity`). The copy goes into `<to>.partial`,
//! is checked with `store preflight` and `store parity`, and is renamed to
//! `<to>` only with zero findings. Without `--apply` it is a rehearsal: the
//! same copy and checks run in a scratch directory that is then removed, so
//! nothing is left at `<to>` and the timings are those of the real run.
//! Dialogs and artifacts are not carried: they move as their backup packages.

use crate::store_compare::{self, Scratch};
use remind_me_core::db::engine;
use remind_me_core::db::sqlite::{self, SqliteTables};
use remind_me_core::db::Database;
use remind_me_core::dialog_backup::{rename_new, NO_REPLACE_RENAME};
use remind_me_core::{store_copy, store_preflight};
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub from: PathBuf,
    pub to: PathBuf,
    pub apply: bool,
}

impl Args {
    /// `from` and `to` must differ.
    pub fn new(from: &str, to: &str, apply: bool) -> Result<Self, String> {
        if from == to {
            return Err("--from and --to are the same directory".into());
        }
        Ok(Self {
            from: from.into(),
            // Components drop a trailing separator, so `out/` stages at the
            // sibling `out.partial`, not inside `out`.
            to: Path::new(to).components().collect(),
            apply,
        })
    }

    /// Where an applied copy is built until it passes.
    fn partial(&self) -> PathBuf {
        let mut name = self.to.clone().into_os_string();
        name.push(".partial");
        name.into()
    }
}

/// Run the command, printing its report. Whether there was a finding.
pub fn run(args: &Args) -> Result<bool, Box<dyn std::error::Error>> {
    if !engine::holds_store(&args.from) || sqlite::holds_store(&args.from) {
        return Err(format!("{} is not an engine store directory", args.from.display()).into());
    }
    if args.apply && !NO_REPLACE_RENAME {
        return Err("--apply needs a rename that refuses to replace (Linux x86_64 or aarch64); rehearse instead".into());
    }
    let partial = args.partial();
    for path in [&args.to, &partial] {
        if path.exists() {
            return Err(format!(
                "{} already exists; remove it or pick another",
                path.display()
            )
            .into());
        }
    }
    let source = store_compare::open(&args.from)?;
    // A rehearsal builds in scratch, removed on drop; an apply keeps its partial.
    let scratch = (!args.apply)
        .then(|| Scratch::create(store_compare::scratch_dir()))
        .transpose()?;
    let work = scratch.as_ref().map_or(partial.as_path(), |s| s.path());
    let findings = build(&source.db, work)?;
    if findings > 0 {
        let kept = if args.apply {
            format!(
                " {} was kept to inspect; remove it before trying again.",
                work.display()
            )
        } else {
            String::new()
        };
        println!("findings: {findings}; nothing was renamed.{kept}");
        return Ok(true);
    }
    if args.apply {
        // Refuses a destination that appeared during the run; the partial stays.
        rename_new(work, &args.to).map_err(|e| format!("{e}; {} was kept", work.display()))?;
        println!("renamed {} to {}", work.display(), args.to.display());
    } else {
        println!(
            "dry run: no findings; {} was not written. Re-run with --apply.",
            args.to.display()
        );
    }
    Ok(false)
}

/// Copy `source` into a new SQLite store at `dir`, then check it read-only.
/// The number of findings.
fn build(source: &Database, dir: &Path) -> Result<usize, Box<dyn std::error::Error>> {
    let started = Instant::now();
    let target = Database::open_unreconciled(Box::new(SqliteTables::create(dir)?));
    let copied = store_copy::copy(&source.store(), &target.store())?;
    // Close the writer so the checker opens a settled file with no sidecars.
    drop(target);
    println!("{copied:?} in {:.1}s", started.elapsed().as_secs_f64());
    let target = Database::open_unreconciled(Box::new(SqliteTables::open_existing_read_only(dir)?));
    let (source, target) = (source.store(), target.store());
    let checks = store_preflight::run(&source, &target)?;
    let mut findings = 0;
    for check in &checks {
        match &check.failure {
            None => println!("pass  {}", check.name),
            Some(why) => {
                findings += 1;
                println!("FAIL  {}: {why}", check.name);
            }
        }
    }
    let report = remind_me_core::store_parity::compare(&source, &target)?;
    print!("{}", store_compare::render(&report));
    println!("total {:.1}s", started.elapsed().as_secs_f64());
    Ok(findings + report.findings())
}
