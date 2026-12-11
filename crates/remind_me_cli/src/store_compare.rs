//! `rusty-remind-me store parity|preflight --source <dir> --target <dir>`
//! (R4, card #1756): read-only checks that a copied store matches its source.
//!
//! Point both at backups, never at a live store directory. SQLite opens
//! immutable. The engine has no read-only open, so an engine directory is
//! copied to the temp directory and the copy is opened: the supplied
//! directory is only read. Neither command runs start-up reconciliation, so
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

/// A store opened for comparison. An engine directory is opened from a
/// private copy in the temp directory, because the engine has no read-only
/// open (it recovers its journal and upgrades old layouts), so the supplied
/// directory is never opened and stays as it was.
pub(crate) struct Opened {
    /// Declared first, so it drops, and unmaps the copy, before `_scratch`.
    pub(crate) db: Database,
    _scratch: Option<Scratch>,
}

/// A directory this process created, removed on drop. Cleanup is armed only
/// once exclusive creation succeeds, so an occupied path is never removed.
pub(crate) struct Scratch(PathBuf);

impl Scratch {
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    /// Create `dir`, which must not exist, readable by this user only (0700
    /// on Unix, checked after). On Windows no ACL is set: the copy sits in the
    /// per-user temp directory (`%TEMP%`, via `std::env::temp_dir`), whose
    /// inherited ACL is assumed to exclude other users, as on a default
    /// install. Point `TMPDIR`/`TEMP` at a private location otherwise.
    pub(crate) fn create(dir: PathBuf) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
            std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
            let scratch = Self(dir);
            let mode = std::fs::metadata(&scratch.0)?.permissions().mode() & 0o777;
            if mode != 0o700 {
                return Err(std::io::Error::other(format!(
                    "scratch created with mode {mode:o}, not 700"
                )));
            }
            Ok(scratch)
        }
        #[cfg(not(unix))]
        {
            std::fs::create_dir(&dir)?;
            Ok(Self(dir))
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Open `dir` without start-up reconciliation. The directory must hold
/// exactly one backend's files: an unrelated or empty directory is refused,
/// so a typo is never read as an empty store. SQLite opens immutable; an
/// engine directory is copied first (see [`Opened`]), so it must be
/// quiescent: a backup, or a store no process is writing.
pub(crate) fn open(dir: &Path) -> Result<Opened, Box<dyn std::error::Error>> {
    let kinds = (sqlite::holds_store(dir), engine::holds_store(dir));
    match kinds {
        (true, false) => Ok(Opened {
            db: Database::open_unreconciled(Box::new(SqliteTables::open_existing_read_only(dir)?)),
            _scratch: None,
        }),
        (false, true) => {
            let scratch = Scratch::create(scratch_dir())
                .map_err(|e| format!("creating a private scratch directory: {e}"))?;
            copy_dir(dir, &scratch.0).map_err(|e| format!("copying {}: {e}", dir.display()))?;
            let tables = EngineTables::open(&scratch.0)?;
            Ok(Opened {
                db: Database::open_unreconciled(Box::new(tables)),
                _scratch: Some(scratch),
            })
        }
        (false, false) => Err(format!("{} holds no engine or SQLite store", dir.display()).into()),
        (true, true) => {
            Err(format!("{} holds both an engine and a SQLite store", dir.display()).into())
        }
    }
}

/// A fresh path under the temp directory, unique per process and call.
pub(crate) fn scratch_dir() -> PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    std::env::temp_dir().join(format!("rrm-store-compare-{}-{n}", std::process::id()))
}

/// Copy the files of `from` into the existing directory `to`, reading `from`
/// only. Subdirectories are copied too; links are refused rather than
/// followed out of the tree.
fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_dir() {
            std::fs::create_dir(&dst)?;
            copy_dir(&src, &dst)?;
        } else if kind.is_file() {
            std::fs::copy(&src, &dst)?;
        } else {
            return Err(std::io::Error::other(format!(
                "{} is a link or special file",
                src.display()
            )));
        }
    }
    Ok(())
}

/// Run the command, printing its report. Whether there was a finding.
pub fn run(args: &Args) -> Result<bool, Box<dyn std::error::Error>> {
    let (source, target) = (open(&args.source)?, open(&args.target)?);
    let (source, target) = (source.db.store(), target.db.store());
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

pub(crate) fn render(r: &store_parity::Report) -> String {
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
            "{name}: {} run, {} empty, {} reordered, {} tied at cutoff, {} differing, {} unexercised\n",
            t.run, t.empty, t.order_differs, t.tied, t.differing, t.unexercised
        );
    }
    out += &render_differences(&r.semantic_differences);
    if !store_parity::NOT_COMPARED.is_empty() {
        out += &format!("NOT COMPARED: {}\n", store_parity::NOT_COMPARED.join(", "));
    }
    out += &format!("findings: {}\n", r.findings());
    out
}

/// One line per differing semantic probe: scores at the cutoff and whether
/// an index or a tie explains it. Never ids or text.
fn render_differences(differences: &[store_parity::Difference]) -> String {
    use store_parity::{Kind, Side};
    let score = |s: Option<f32>| s.map_or("none".into(), |s| format!("{s:.6}"));
    let side = |name: &str, s: &Side| {
        format!(
            "{name} rank10 {} rank11 {} ({}{})",
            score(s.rank10),
            score(s.rank11),
            if s.index_used {
                "ANN index"
            } else {
                "exact scan"
            },
            if s.index_missed_better {
                ", missed a better match"
            } else {
                ""
            },
        )
    };
    let mut out = String::new();
    for (i, d) in differences.iter().enumerate() {
        let what = match d.kind {
            Kind::Ids => format!(
                "ids differ ({} source only, {} target only)",
                d.only_source, d.only_target
            ),
            Kind::Order => "same ids, other order".into(),
            Kind::Tied => format!(
                "ids differ only among memories tied at the cutoff ({} source only, {} target only)",
                d.only_source, d.only_target
            ),
        };
        out += &format!(
            "semantic probe {}: {what}; {}; {}; {}\n",
            i + 1,
            side("source", &d.source),
            side("target", &d.target),
            if d.tied {
                "TIED at the cutoff"
            } else {
                "not tied at the cutoff"
            },
        );
    }
    if !differences.is_empty() {
        let tied = differences.iter().filter(|d| d.tied).count();
        out += &format!(
            "semantic differences: {} explained by ties of {}\n",
            tied,
            differences.len()
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_differing_probe_is_explained_without_ids() {
        let side = |index_used| store_parity::Side {
            rank10: Some(0.5),
            rank11: Some(0.5),
            index_used,
            index_missed_better: false,
        };
        let report = store_parity::Report {
            embedding_identity_same: true,
            semantic_differences: vec![store_parity::Difference {
                kind: store_parity::Kind::Tied,
                only_source: 2,
                only_target: 2,
                source: side(true),
                target: side(false),
                tied: true,
            }],
            ..Default::default()
        };
        let text = render(&report);
        assert!(text.contains(
            "semantic probe 1: ids differ only among memories tied at the cutoff (2 source only, 2 target only)"
        ));
        assert!(text.contains("source rank10 0.500000 rank11 0.500000 (ANN index)"));
        assert!(text.contains("target rank10 0.500000 rank11 0.500000 (exact scan)"));
        assert!(text.contains("TIED at the cutoff"));
        assert!(text.contains("1 explained by ties of 1"));
        assert!(!render(&Default::default()).contains("semantic probe"));
    }

    #[test]
    fn an_occupied_scratch_path_is_refused_and_left_intact() {
        // The fixture lives in an exclusively created outer scratch, so a
        // failed test can never touch a directory this process did not make.
        let outer = Scratch::create(scratch_dir()).unwrap();
        let occupied = outer.0.join("occupied");
        std::fs::create_dir(&occupied).unwrap();
        std::fs::write(occupied.join("keep"), b"x").unwrap();
        assert!(Scratch::create(occupied.clone()).is_err());
        assert_eq!(std::fs::read(occupied.join("keep")).unwrap(), b"x");
    }

    #[cfg(unix)]
    #[test]
    fn a_scratch_is_owner_only_and_removed_on_drop() {
        use std::os::unix::fs::PermissionsExt;
        let scratch = Scratch::create(scratch_dir()).unwrap();
        let dir = scratch.0.clone();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        drop(scratch);
        assert!(!dir.exists());
    }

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
