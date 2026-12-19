//! The documents store (card #1884): absent or present at start, revisions that
//! read back with history, the same-text skip, and a foreign file left alone.

use remind_me_core::db::docs::{dir_beside, state, DocError, DocLog, DocPath, Saved, State, FILE};
use std::path::{Path, PathBuf};

/// A scratch directory that cleans itself up.
struct Tmp(PathBuf);

impl Tmp {
    fn new() -> Self {
        let name = format!(
            "rmm_docs_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        );
        let path = std::env::temp_dir().join(name.replace(['(', ')', ' '], ""));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn db(dir: &Path) -> PathBuf {
    dir.join("memory.db")
}

fn docs_dir(dir: &Path) -> PathBuf {
    dir_beside(&db(dir)).unwrap()
}

fn path(s: &str) -> DocPath {
    DocPath::parse(s).unwrap()
}

#[test]
fn dir_is_named_beside_the_database() {
    assert_eq!(
        dir_beside(Path::new("/d/memory.db")).unwrap(),
        Path::new("/d/memory.db.docs")
    );
}

#[test]
fn absent_at_start_and_looking_creates_nothing() {
    let t = Tmp::new();
    assert_eq!(state(&db(t.path())), State::Absent);
    assert!(!docs_dir(t.path()).exists());
}

#[test]
fn save_reads_back_with_history_across_a_reopen() {
    let t = Tmp::new();
    let dir = docs_dir(t.path());
    let p = path("notes/a.md");
    let mut log = DocLog::open(&dir).unwrap();
    let first = log.save(&p, "one", None, 10).unwrap();
    let second = log.save(&p, "two", Some(first.rev().id), 20).unwrap();
    assert!(matches!(first, Saved::Written(_)));
    assert!(matches!(second, Saved::Written(_)));
    drop(log);

    let log = DocLog::open(&dir).unwrap();
    assert_eq!(log.read(&p, None).unwrap().body, "two");
    assert_eq!(log.read(&p, Some(10)).unwrap().body, "one");
    let bodies: Vec<_> = log.history(&p).unwrap().iter().map(|r| r.at).collect();
    assert_eq!(bodies, [10, 20]);
    assert_eq!(state(&db(t.path())), State::Ready { documents: 1 });
}

#[test]
fn identical_text_adds_no_revision() {
    let t = Tmp::new();
    let mut log = DocLog::open(&docs_dir(t.path())).unwrap();
    let p = path("a.md");
    let written = log.save(&p, "same", None, 1).unwrap();
    let head = Some(written.rev().id);
    let again = log.save(&p, "same", head, 2).unwrap();
    assert_eq!(again, Saved::Unchanged(written.rev().clone()));
    assert_eq!(log.history(&p).unwrap().len(), 1);
    log.save(&p, "different", head, 3).unwrap();
    assert_eq!(log.history(&p).unwrap().len(), 2);
}

#[test]
fn delete_keeps_history_and_a_later_save_goes_on() {
    let t = Tmp::new();
    let mut log = DocLog::open(&docs_dir(t.path())).unwrap();
    let p = path("a.md");
    let head = log.save(&p, "x", None, 1).unwrap().rev().id;
    log.delete(&p, head, 2).unwrap();
    assert!(matches!(log.read(&p, None), Err(DocError::NotFound(_))));
    assert!(log.list("").unwrap().is_empty());
    // Same text as before the delete is a new revision: the document was gone.
    assert!(matches!(
        log.save(&p, "x", None, 3).unwrap(),
        Saved::Written(_)
    ));
    assert_eq!(log.history(&p).unwrap().len(), 3);
}

#[test]
fn a_file_vs_directory_clash_is_refused() {
    let t = Tmp::new();
    let mut log = DocLog::open(&docs_dir(t.path())).unwrap();
    log.save(&path("a"), "x", None, 1).unwrap();
    assert!(matches!(
        log.save(&path("a/b.md"), "y", None, 2),
        Err(DocError::PathConflict { .. })
    ));
}

#[test]
fn a_foreign_file_is_unusable_and_left_byte_identical() {
    let t = Tmp::new();
    let dir = docs_dir(t.path());
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(FILE);
    std::fs::write(&file, b"not a database, just bytes").unwrap();
    let before = std::fs::read(&file).unwrap();

    assert!(matches!(state(&db(t.path())), State::Unusable { .. }));
    assert!(DocLog::open(&dir).is_err());
    assert_eq!(std::fs::read(&file).unwrap(), before);
    let names: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
    assert_eq!(names.len(), 1, "no sidecar or backup file appeared");
}

#[test]
fn a_stale_editor_gets_conflict_and_the_newer_head_stays() {
    let t = Tmp::new();
    let dir = docs_dir(t.path());
    let p = path("a.md");
    let mut writer = DocLog::open(&dir).unwrap();
    let a = writer.save(&p, "A", None, 1).unwrap().rev().id;
    // Two readers both read A; one saves B.
    let mut editor = DocLog::open(&dir).unwrap();
    let b = writer.save(&p, "B", Some(a), 2).unwrap().rev().id;

    let stale = editor.save(&p, "C, based on A", Some(a), 3);
    assert_eq!(
        stale,
        Err(DocError::Conflict {
            path: "a.md".into(),
            base: Some(a.0),
            head: Some(b.0)
        })
    );
    assert_eq!(writer.read(&p, None).unwrap().body, "B");
    assert_eq!(writer.history(&p).unwrap().len(), 2);
}

#[test]
fn same_text_on_a_stale_base_is_still_a_conflict() {
    let t = Tmp::new();
    let mut log = DocLog::open(&docs_dir(t.path())).unwrap();
    let p = path("a.md");
    let a = log.save(&p, "A", None, 1).unwrap().rev().id;
    log.save(&p, "B", Some(a), 2).unwrap();
    // The head's own text, but from an editor that last read A.
    assert!(matches!(
        log.save(&p, "B", Some(a), 3),
        Err(DocError::Conflict { .. })
    ));
    // Creating over an existing document is a conflict too.
    assert!(matches!(
        log.save(&p, "A", None, 4),
        Err(DocError::Conflict { .. })
    ));
    assert_eq!(log.history(&p).unwrap().len(), 2);
}
