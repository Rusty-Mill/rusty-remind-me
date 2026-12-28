//! The automatic wiki compile (card #747): grouping, marking only after every
//! page is written, and the guards that stop a batch without losing anything.

use remind_me_core::db::memories::{Memories, MemoryEdit, NewMemory};
use remind_me_core::db::queries;
use remind_me_core::db::Store;
use remind_me_core::embedder::{EmbedError, EmbedRole, Embedder, EmbeddingIdentity};
use remind_me_core::wiki_compile::{run, AutoOptions, PageDraft, PageRequest, WikiWriter};
use remind_me_core::wiki_fs::{pending_compile_count, Wiki, WikiCompile};
use remind_me_core::wiki_lane::{queue as queue_of, set_since};
use remind_me_core::Database;
use std::cell::RefCell;

/// A wiki rooted in its own scratch directory.
fn wiki(name: &str) -> (Wiki, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("rrm_autowiki_{}_{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    (Wiki::new(&root), root)
}

fn remember(store: &Store<'_>, memories: &[(&str, &str)]) {
    for (n, (id, content)) in memories.iter().enumerate() {
        let at = format!("2026-11-05T12:00:{n:02}+00:00");
        Memories::new(store)
            .insert(&NewMemory::new(*id, content.to_string(), &at))
            .unwrap();
    }
}

/// Two topics: text mentioning "rust" and text mentioning "garden".
struct Topics;

impl Embedder for Topics {
    fn embed(&self, texts: &[String], _: EmbedRole) -> Result<Vec<Vec<f32>>, EmbedError> {
        Ok(texts
            .iter()
            .map(|t| {
                let t = t.to_lowercase();
                match (t.contains("rust"), t.contains("garden")) {
                    (true, _) => vec![1.0, 0.0],
                    (_, true) => vec![0.0, 1.0],
                    _ => vec![0.6, 0.6],
                }
            })
            .collect())
    }
    fn dim(&self) -> usize {
        2
    }
    fn identity(&self) -> EmbeddingIdentity {
        EmbeddingIdentity {
            backend: "test".into(),
            model: "topics".into(),
            dim: 2,
        }
    }
}

/// How the fake model misbehaves, if it does.
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    Fails,
    Shrinks,
    ForgetsCitations,
    /// Rewrites a page without the citations it already had.
    DropsEarlierCitations,
}

/// Appends a cited line per source to the page, or titles a new page after
/// its first source's first word.
struct Scribe {
    fault: Fault,
    calls: RefCell<Vec<(Option<String>, Vec<String>)>>,
}

impl Scribe {
    fn new(fault: Fault) -> Self {
        Self {
            fault,
            calls: RefCell::new(Vec::new()),
        }
    }
}

impl WikiWriter for Scribe {
    fn write_page(&self, request: &PageRequest<'_>) -> Result<PageDraft, String> {
        let ids = request.sources.iter().map(|s| s.id.clone()).collect();
        self.calls
            .borrow_mut()
            .push((request.page.map(|p| p.title.clone()), ids));
        if self.fault == Fault::Fails {
            return Err("model offline".into());
        }
        let (title, mut content) = match request.page {
            Some(page) => (page.title.clone(), page.content.clone()),
            None => {
                let first = &request.sources[0].content;
                let word = first.split_whitespace().next().unwrap_or("Notes");
                (word.to_string(), String::new())
            }
        };
        if self.fault == Fault::Shrinks {
            content = "gone".into();
        }
        if self.fault == Fault::DropsEarlierCitations {
            content = content.replace(" (`mem_a`)", "");
        }
        for source in request.sources {
            match self.fault {
                Fault::ForgetsCitations => content.push_str(&format!("\n{}", source.content)),
                _ => content.push_str(&format!("\n{} (`{}`)", source.content, source.id)),
            }
        }
        Ok(PageDraft { title, content })
    }
}

#[test]
fn without_an_embedder_a_batch_becomes_one_page_and_is_marked() {
    let db = Database::open_in_memory().unwrap();
    let (w, root) = wiki("one-page");
    remember(
        &db.store(),
        &[
            ("mem_a", "Rust has ownership"),
            ("mem_b", "Garden needs water"),
        ],
    );

    let report = run(
        &w,
        &db,
        &Scribe::new(Fault::None),
        None,
        &AutoOptions::default(),
    )
    .unwrap();

    assert_eq!(report.stopped, None);
    assert_eq!((report.batches, report.sources_integrated), (1, 2));
    assert_eq!(report.pages_written, ["Rust"]);
    assert_eq!(report.pending, 0);
    let page = w.read_page(&db.store(), "Rust").unwrap().unwrap();
    assert!(page.content.contains("`mem_a`") && page.content.contains("`mem_b`"));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn an_embedder_routes_sources_to_their_page_or_a_new_one() {
    let db = Database::open_in_memory().unwrap();
    let (w, root) = wiki("routing");
    w.write_page(&db.store(), "Rust", "Rust is a language.", None)
        .unwrap()
        .unwrap();
    remember(
        &db.store(),
        &[
            ("mem_a", "rust has ownership"),
            ("mem_b", "Garden needs water"),
        ],
    );
    let scribe = Scribe::new(Fault::None);

    let report = run(&w, &db, &scribe, Some(&Topics), &AutoOptions::default()).unwrap();

    assert_eq!(report.stopped, None);
    assert_eq!(report.pending, 0);
    let calls = scribe.calls.borrow();
    assert!(calls.contains(&(Some("Rust".into()), vec!["mem_a".into()])));
    assert!(calls.contains(&(None, vec!["mem_b".into()])));
    let rust = w.read_page(&db.store(), "Rust").unwrap().unwrap();
    assert!(rust.content.contains("Rust is a language.") && rust.content.contains("`mem_a`"));
    assert!(w.read_page(&db.store(), "Garden").unwrap().is_some());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_failed_batch_leaves_every_source_pending_and_frees_the_lock() {
    for fault in [Fault::Fails, Fault::Shrinks, Fault::ForgetsCitations] {
        let db = Database::open_in_memory().unwrap();
        let (w, root) = wiki("failed");
        let original = "Rust is a language with a long page. ".repeat(4);
        w.write_page(&db.store(), "Rust", &original, None)
            .unwrap()
            .unwrap();
        remember(&db.store(), &[("mem_a", "rust has ownership")]);

        let options = AutoOptions::default();
        let report = run(&w, &db, &Scribe::new(fault), Some(&Topics), &options).unwrap();

        assert!(report.stopped.is_some(), "{:?}", report.pages_written);
        assert_eq!((report.batches, report.pending), (0, 1));
        assert_eq!(pending_compile_count(&db.store()).unwrap(), 1);
        // The lock is released: a healthy writer picks the batch straight up.
        let retry = run(&w, &db, &Scribe::new(Fault::None), Some(&Topics), &options).unwrap();
        assert_eq!(
            (retry.batches, retry.pending),
            (1, 0),
            "{:?}",
            retry.stopped
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
}

#[test]
fn a_shrinking_rewrite_is_refused_unless_allowed() {
    let db = Database::open_in_memory().unwrap();
    let (w, root) = wiki("shrink");
    let original = "Rust is a language with a long page. See [[Cargo]].";
    w.write_page(&db.store(), "Rust", original, None)
        .unwrap()
        .unwrap();
    remember(&db.store(), &[("mem_a", "rust has ownership")]);

    let refused = run(
        &w,
        &db,
        &Scribe::new(Fault::Shrinks),
        Some(&Topics),
        &AutoOptions::default(),
    )
    .unwrap();
    assert!(refused.stopped.unwrap().contains("keeps"));
    assert!(w
        .read_page(&db.store(), "Rust")
        .unwrap()
        .unwrap()
        .content
        .contains("[[Cargo]]"));

    let allowed = AutoOptions {
        allow_shrink: true,
        ..AutoOptions::default()
    };
    let report = run(
        &w,
        &db,
        &Scribe::new(Fault::Shrinks),
        Some(&Topics),
        &allowed,
    )
    .unwrap();
    assert_eq!((report.batches, report.pending), (1, 0));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_new_page_that_names_an_existing_one_is_guarded_as_a_rewrite() {
    // No embedder: the batch goes out as a new page, and the scribe titles
    // it after the first word, "Rust", which already exists.
    let db = Database::open_in_memory().unwrap();
    let (w, root) = wiki("collision");
    let original = "A long page about the language, with a lot of history in it.";
    w.write_page(&db.store(), "Rust", original, None)
        .unwrap()
        .unwrap();
    remember(&db.store(), &[("mem_a", "Rust has ownership")]);

    let report = run(
        &w,
        &db,
        &Scribe::new(Fault::None),
        None,
        &AutoOptions::default(),
    )
    .unwrap();

    assert!(report.stopped.unwrap().contains("keeps"));
    assert!(w
        .read_page(&db.store(), "Rust")
        .unwrap()
        .unwrap()
        .content
        .contains(original));
    assert_eq!(pending_compile_count(&db.store()).unwrap(), 1);
    std::fs::remove_dir_all(&root).unwrap();
}

/// A writer that, mid-run, starts a second compile on the same wiki.
struct Reentrant<'a> {
    wiki: &'a Wiki,
    db: &'a Database,
    inner: Scribe,
    nested: RefCell<Option<remind_me_core::wiki_compile::AutoReport>>,
}

impl WikiWriter for Reentrant<'_> {
    fn write_page(&self, request: &PageRequest<'_>) -> Result<PageDraft, String> {
        let nested = run(
            self.wiki,
            self.db,
            &Scribe::new(Fault::None),
            None,
            &AutoOptions::default(),
        )
        .unwrap();
        *self.nested.borrow_mut() = Some(nested);
        self.inner.write_page(request)
    }
}

#[test]
fn a_second_run_on_the_same_wiki_stops_before_the_model_is_called() {
    let db = Database::open_in_memory().unwrap();
    let (w, root) = wiki("locked");
    remember(&db.store(), &[("mem_a", "Rust has ownership")]);
    let outer = Reentrant {
        wiki: &w,
        db: &db,
        inner: Scribe::new(Fault::None),
        nested: RefCell::new(None),
    };

    let report = run(&w, &db, &outer, None, &AutoOptions::default()).unwrap();

    let nested = outer.nested.borrow_mut().take().unwrap();
    assert!(nested.stopped.unwrap().contains("another compile"));
    assert_eq!(nested.batches, 0);
    // The first run carried on and finished; its claim was released after.
    assert_eq!((report.batches, report.pending), (1, 0));
    remember(&db.store(), &[("mem_b", "Rust has traits")]);
    // With topics the source joins the page rather than replacing it.
    let again = run(
        &w,
        &db,
        &Scribe::new(Fault::None),
        Some(&Topics),
        &AutoOptions::default(),
    )
    .unwrap();
    assert_eq!(again.stopped, None);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_citation_dropped_by_a_later_chunk_keeps_the_batch_pending() {
    // Two 7,000-character sources exceed one call's budget, so one new page
    // is written in two calls. The second keeps the page's length and links
    // but drops `mem_a`'s citation. The guard refuses that draft, the retry
    // drops it again, and the batch stays pending with the page as the first
    // call left it.
    let db = Database::open_in_memory().unwrap();
    let (w, root) = wiki("dropped-citation");
    let long_a = format!("Rust {}", "a".repeat(7_000));
    let long_b = format!("Rust {}", "b".repeat(7_000));
    remember(&db.store(), &[("mem_a", &long_a), ("mem_b", &long_b)]);
    let scribe = Scribe::new(Fault::DropsEarlierCitations);

    let report = run(&w, &db, &scribe, None, &AutoOptions::default()).unwrap();

    assert_eq!(scribe.calls.borrow().len(), 3);
    assert!(report.stopped.unwrap().contains("drops `mem_a`"));
    assert_eq!((report.batches, report.pending), (0, 2));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn max_batches_bounds_a_run() {
    let db = Database::open_in_memory().unwrap();
    let (w, root) = wiki("bounded");
    remember(&db.store(), &[("mem_a", "Rust has ownership")]);
    let none = AutoOptions {
        max_batches: 0,
        ..AutoOptions::default()
    };

    let report = run(&w, &db, &Scribe::new(Fault::None), None, &none).unwrap();

    assert_eq!((report.batches, report.pending), (0, 1));
    std::fs::remove_dir_all(&root).unwrap();
}

/// A writer that, while it "generates", has another thread write a memory
/// through its own store handle, as an unrelated tool call would.
struct Concurrent<'a> {
    db: &'a Database,
    inner: Scribe,
    other_write_finished: RefCell<bool>,
}

impl WikiWriter for Concurrent<'_> {
    fn write_page(&self, request: &PageRequest<'_>) -> Result<PageDraft, String> {
        let (done, finished) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                remember(&self.db.store(), &[("mem_other", "written mid-compile")]);
                let _ = done.send(());
            });
            *self.other_write_finished.borrow_mut() = finished
                .recv_timeout(std::time::Duration::from_secs(5))
                .is_ok();
        });
        self.inner.write_page(request)
    }
}

#[test]
fn other_callers_reach_the_store_while_the_model_writes() {
    let db = Database::open_in_memory().unwrap();
    let (w, root) = wiki("concurrent");
    remember(&db.store(), &[("mem_a", "Rust has ownership")]);
    let writer = Concurrent {
        db: &db,
        inner: Scribe::new(Fault::None),
        other_write_finished: RefCell::new(false),
    };

    let one = AutoOptions {
        max_batches: 1,
        ..AutoOptions::default()
    };

    let report = run(&w, &db, &writer, None, &one).unwrap();

    assert!(
        *writer.other_write_finished.borrow(),
        "the store stayed locked"
    );
    // The batch was fixed before the other write, which stays pending.
    assert_eq!((report.batches, report.pending), (1, 1));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_page_edited_while_the_model_writes_stops_the_batch() {
    let db = Database::open_in_memory().unwrap();
    let (w, root) = wiki("edited-meanwhile");
    let original = "Rust is a language with a long page. ".repeat(4);
    w.write_page(&db.store(), "Rust", &original, None)
        .unwrap()
        .unwrap();
    remember(&db.store(), &[("mem_a", "rust has ownership")]);
    let editor = Editor {
        wiki: &w,
        db: &db,
        inner: Scribe::new(Fault::None),
    };

    let report = run(&w, &db, &editor, Some(&Topics), &AutoOptions::default()).unwrap();

    assert!(report.stopped.unwrap().contains("changed while"));
    assert_eq!(report.pending, 1);
    let page = w.read_page(&db.store(), "Rust").unwrap().unwrap();
    assert!(page.content.contains("edited by hand"));
    std::fs::remove_dir_all(&root).unwrap();
}

/// A writer during whose call someone edits the page by hand.
struct Editor<'a> {
    wiki: &'a Wiki,
    db: &'a Database,
    inner: Scribe,
}

impl WikiWriter for Editor<'_> {
    fn write_page(&self, request: &PageRequest<'_>) -> Result<PageDraft, String> {
        let draft = self.inner.write_page(request)?;
        let page = request.page.expect("an update of the existing page");
        let edited = format!("{}\nedited by hand", page.content);
        self.wiki
            .write_page(&self.db.store(), &page.title, &edited, None)
            .unwrap()
            .unwrap();
        Ok(draft)
    }
}

/// A writer during whose call someone edits a source memory.
struct SourceEditor<'a> {
    db: &'a Database,
    inner: Scribe,
}

impl WikiWriter for SourceEditor<'_> {
    fn write_page(&self, request: &PageRequest<'_>) -> Result<PageDraft, String> {
        remind_me_core::db::queries::update_memory(
            &self.db.store(),
            &remind_me_core::MemoryUpdateInput {
                memory_id: "mem_a".into(),
                if_version: None,
                content: Some("Rust has ownership and borrowing".into()),
                category: None,
                tags: None,
                metadata: None,
                sensitive: None,
                clear_superseded: false,
                project: None,
            },
        )
        .unwrap();
        self.inner.write_page(request)
    }
}

#[test]
fn a_source_edited_while_the_model_writes_stays_pending() {
    let db = Database::open_in_memory().unwrap();
    let (w, root) = wiki("source-edited");
    remember(&db.store(), &[("mem_a", "Rust has ownership")]);
    let writer = SourceEditor {
        db: &db,
        inner: Scribe::new(Fault::None),
    };
    let one = AutoOptions {
        max_batches: 1,
        ..AutoOptions::default()
    };

    let report = run(&w, &db, &writer, None, &one).unwrap();

    assert!(report.stopped.unwrap().contains("`mem_a` was edited"));
    assert_eq!((report.batches, report.pending), (0, 1));
    std::fs::remove_dir_all(&root).unwrap();
}

/// Drops the page's existing citations on its first draft, and keeps them
/// once told why that draft was refused.
struct Forgetful {
    feedback: RefCell<Vec<Option<String>>>,
}

impl WikiWriter for Forgetful {
    fn write_page(&self, request: &PageRequest<'_>) -> Result<PageDraft, String> {
        self.feedback
            .borrow_mut()
            .push(request.feedback.map(str::to_string));
        let page = request.page.expect("an update");
        let mut content = match request.feedback {
            None => page.content.replace("`9001`", "its port"),
            Some(_) => page.content.clone(),
        };
        for source in request.sources {
            content.push_str(&format!("\n{} (`{}`)", source.content, source.id));
        }
        Ok(PageDraft {
            title: page.title.clone(),
            content,
        })
    }
}

#[test]
fn a_refused_draft_is_retried_once_with_the_reason() {
    let db = Database::open_in_memory().unwrap();
    let (w, root) = wiki("retry-with-reason");
    let original = "# Rust\n\nThe rust bridge listens on `9001`, a fact worth keeping.";
    w.write_page(&db.store(), "Rust", original, None)
        .unwrap()
        .unwrap();
    remember(&db.store(), &[("mem_a", "rust has ownership")]);
    let writer = Forgetful {
        feedback: RefCell::new(Vec::new()),
    };

    let report = run(&w, &db, &writer, Some(&Topics), &AutoOptions::default()).unwrap();

    assert_eq!(
        (report.batches, report.pending),
        (1, 0),
        "{:?}",
        report.stopped
    );
    let feedback = writer.feedback.borrow();
    assert_eq!(feedback.len(), 2);
    assert_eq!(feedback[0], None);
    assert!(feedback[1].as_deref().unwrap().contains("drops `9001`"));
    let saved = w.read_page(&db.store(), "Rust").unwrap().unwrap().content;
    assert!(saved.contains("`9001`") && saved.contains("`mem_a`"));
    std::fs::remove_dir_all(&root).unwrap();
}

/// One memory per second from `12:00:00`: `open`, `sensitive` or
/// `quarantined`.
fn remember_kinds(store: &Store<'_>, memories: &[(&str, &str)]) {
    for (n, (id, kind)) in memories.iter().enumerate() {
        let at = format!("2026-11-05T12:00:{n:02}+00:00");
        let mut row = NewMemory::new(*id, format!("Rust text of {id}"), &at);
        row.sensitive = *kind == "sensitive";
        if *kind == "quarantined" {
            row.metadata = serde_json::json!({"quarantined": true});
        }
        Memories::new(store).insert(&row).unwrap();
    }
}

#[test]
fn hidden_memories_reach_no_brief_batch_or_count() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (w, root) = wiki("hidden");
    remember_kinds(
        &store,
        &[
            ("mem_secret", "sensitive"),
            ("mem_open", "open"),
            ("mem_held", "quarantined"),
        ],
    );

    let batch = w.pending_batch(&store, 1).unwrap().unwrap();
    let ids: Vec<&str> = batch.sources.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["mem_open"]);
    assert_eq!(pending_compile_count(&store).unwrap(), 1);

    let WikiCompile::Brief { pending, brief, .. } = w.compile(&store, 10, false, None).unwrap()
    else {
        panic!("expected a brief");
    };
    assert_eq!(pending, 1);
    assert!(!brief.contains("mem_secret") && !brief.contains("mem_held"));

    let marked = w.compile(&store, 10, true, Some(&batch.through)).unwrap();
    assert!(matches!(
        marked,
        WikiCompile::Integrated {
            sources_marked: 1,
            ..
        }
    ));
    assert_eq!(pending_compile_count(&store).unwrap(), 0);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_queue_of_only_hidden_memories_is_empty_and_does_not_stall_later_ones() {
    let db = Database::open_in_memory().unwrap();
    let (w, root) = wiki("hidden-only");
    remember_kinds(
        &db.store(),
        &[("mem_secret", "sensitive"), ("mem_held", "quarantined")],
    );

    assert!(w.pending_batch(&db.store(), 10).unwrap().is_none());
    assert_eq!(pending_compile_count(&db.store()).unwrap(), 0);
    assert!(matches!(
        w.compile(&db.store(), 10, true, None).unwrap(),
        WikiCompile::Noop { .. }
    ));

    Memories::new(&db.store())
        .insert(&NewMemory::new(
            "mem_later",
            "Rust borrows".to_string(),
            "2026-11-05T13:00:00+00:00",
        ))
        .unwrap();
    let scribe = Scribe::new(Fault::None);
    let report = run(&w, &db, &scribe, None, &AutoOptions::default()).unwrap();
    assert_eq!((report.sources_integrated, report.pending), (1, 0));
    assert_eq!(scribe.calls.borrow()[0].1, ["mem_later"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// `(id, category, capture, client, kind)`, one per second from `13:00:00`.
type Captured<'a> = (&'a str, &'a str, Option<&'a str>, &'a str, &'a str);

fn remember_captured(store: &Store<'_>, rows: &[Captured<'_>]) {
    for (n, (id, category, capture, client, kind)) in rows.iter().enumerate() {
        let at = format!("2026-11-05T13:00:{n:02}+00:00");
        let mut row = NewMemory::new(*id, format!("Rust text of {id}"), &at);
        row.category = category.to_string();
        row.client = client.to_string();
        // A fact names its capture as a source, not as its own.
        if *category == "atomic_fact" {
            row.source_capture_id = capture.map(str::to_string);
        } else {
            row.capture_id = capture.map(str::to_string);
        }
        row.sensitive = *kind == "sensitive" || *kind == "deleted";
        if *kind == "deleted" {
            row.deleted_at = Some(at.clone());
        }
        if *kind == "quarantined" {
            row.metadata = serde_json::json!({"quarantined": true});
        }
        Memories::new(store).insert(&row).unwrap();
    }
}

#[test]
fn a_raw_row_that_is_untrusted_or_tied_to_a_hidden_memory_is_not_compiled() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (w, root) = wiki("dialogs");
    remember_captured(
        &store,
        &[
            ("d_secret", "dialog", Some("c1"), "cli", "open"),
            ("s_secret", "general", Some("c1"), "cli", "sensitive"),
            ("d_held", "dialog", Some("c2"), "cli", "open"),
            ("f_held", "atomic_fact", Some("c2"), "cli", "quarantined"),
            ("d_gone", "dialog", Some("c3"), "cli", "open"),
            ("s_gone", "general", Some("c3"), "cli", "deleted"),
            (
                "d_token",
                "dialog",
                Some("c4"),
                "remind-me-capture-token/hook",
                "open",
            ),
            ("d_open", "dialog", Some("c5"), "cli", "open"),
            ("d_import", "dialog", None, "cli", "open"),
            // A skeleton is raw text of its capture, whoever wrote it.
            ("k_secret", "skeleton", Some("c1"), "cli", "open"),
            ("k_token", "skeleton", Some("c4"), "cli", "open"),
            ("k_open", "skeleton", Some("c5"), "cli", "open"),
        ],
    );

    let batch = w.pending_batch(&store, 20).unwrap().unwrap();
    let ids: Vec<&str> = batch.sources.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["d_open", "d_import", "k_open"]);
    assert_eq!(pending_compile_count(&store).unwrap(), 3);
    let _ = std::fs::remove_dir_all(&root);
}

fn compile_ids(w: &Wiki, store: &Store<'_>) -> Vec<String> {
    let ids: Vec<String> = w
        .pending_batch(store, 20)
        .unwrap()
        .map(|b| b.sources.into_iter().map(|s| s.id).collect())
        .unwrap_or_default();
    assert_eq!(pending_compile_count(store).unwrap(), ids.len());
    ids
}

#[test]
fn deleting_a_hidden_memory_keeps_its_whole_capture_out() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (w, root) = wiki("deleted-hold");
    remember_captured(
        &store,
        &[
            ("d", "dialog", Some("c1"), "cli", "open"),
            ("s", "general", Some("c1"), "cli", "sensitive"),
            ("f", "atomic_fact", Some("c1"), "cli", "open"),
            ("k", "skeleton", Some("c1"), "cli", "open"),
            ("other", "general", Some("c2"), "cli", "open"),
        ],
    );
    assert_eq!(compile_ids(&w, &store), ["other"]);

    assert!(queries::delete_memory(&store, "s").unwrap());
    assert_eq!(compile_ids(&w, &store), ["other"]);

    // A fact drawn from the capture afterwards is held too.
    remember_captured(
        &store,
        &[("late", "atomic_fact", Some("c1"), "cli", "open")],
    );
    assert_eq!(compile_ids(&w, &store), ["other"]);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn unmarking_or_deleting_an_open_memory_holds_nothing() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (w, root) = wiki("released");
    remember_captured(
        &store,
        &[
            ("d", "dialog", Some("c1"), "cli", "open"),
            ("s", "general", Some("c1"), "cli", "sensitive"),
            ("f", "atomic_fact", Some("c1"), "cli", "open"),
        ],
    );
    let edit = MemoryEdit {
        sensitive: Some(false),
        ..MemoryEdit::at("2026-11-05T14:00:00+00:00")
    };
    Memories::new(&store).apply_edit("s", &edit).unwrap();
    assert_eq!(compile_ids(&w, &store), ["d", "s", "f"]);

    assert!(queries::delete_memory(&store, "s").unwrap());
    assert_eq!(compile_ids(&w, &store), ["d", "f"]);
    let _ = std::fs::remove_dir_all(&root);
}

/// A writer during whose call the source it was handed gets marked
/// sensitive, as another caller could.
struct MarksSensitive<'a>(&'a Database, Scribe);

impl WikiWriter for MarksSensitive<'_> {
    fn write_page(&self, request: &PageRequest<'_>) -> Result<PageDraft, String> {
        let edit = MemoryEdit {
            sensitive: Some(true),
            ..MemoryEdit::at("2026-11-05T14:00:00+00:00")
        };
        Memories::new(&self.0.store())
            .apply_edit(&request.sources[0].id, &edit)
            .map_err(|e| e.to_string())?;
        self.1.write_page(request)
    }
}

#[test]
fn a_source_flagged_while_its_page_is_written_is_not_saved() {
    let db = Database::open_in_memory().unwrap();
    let (w, root) = wiki("flagged-midway");
    remember_kinds(&db.store(), &[("mem_a", "open")]);

    let writer = MarksSensitive(&db, Scribe::new(Fault::None));
    let report = run(&w, &db, &writer, None, &AutoOptions::default()).unwrap();

    assert!(report.stopped.unwrap().contains("mem_a"));
    assert_eq!(
        (report.pages_written.len(), report.sources_integrated),
        (0, 0)
    );
    assert!(w.list_pages(&db.store()).unwrap().is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_row_naming_two_captures_is_held_by_either_and_holds_both() {
    for flagged in ["own", "drawn"] {
        let db = Database::open_in_memory().unwrap();
        let store = db.store();
        let (w, root) = wiki(&format!("two-captures-{flagged}"));
        remember_captured(
            &store,
            &[
                ("d_own", "dialog", Some("own"), "cli", "open"),
                ("d_drawn", "dialog", Some("drawn"), "cli", "open"),
            ],
        );
        let mut both = NewMemory::new("both", "text", "2026-11-05T13:00:30+00:00");
        both.capture_id = Some("own".to_string());
        both.source_capture_id = Some("drawn".to_string());
        Memories::new(&store).insert(&both).unwrap();
        let mut secret = NewMemory::new("secret", "text", "2026-11-05T13:00:40+00:00");
        secret.capture_id = Some(flagged.to_string());
        secret.sensitive = true;
        Memories::new(&store).insert(&secret).unwrap();

        let other = if flagged == "own" { "d_drawn" } else { "d_own" };
        assert_eq!(compile_ids(&w, &store), [other]);
        let _ = std::fs::remove_dir_all(&root);
    }

    // Removing a flagged row that names two captures holds both.
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (w, root) = wiki("two-captures-removed");
    remember_captured(
        &store,
        &[
            ("d_own", "dialog", Some("own"), "cli", "open"),
            ("d_drawn", "dialog", Some("drawn"), "cli", "open"),
        ],
    );
    let mut both = NewMemory::new("both", "text", "2026-11-05T13:00:30+00:00");
    both.capture_id = Some("own".to_string());
    both.source_capture_id = Some("drawn".to_string());
    both.metadata = serde_json::json!({"quarantined": true});
    Memories::new(&store).insert(&both).unwrap();
    assert!(queries::delete_memory(&store, "both").unwrap());
    assert!(compile_ids(&w, &store).is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

/// One memory per `(id, day)`, created at noon.
fn remember_on(store: &Store<'_>, memories: &[(&str, &str)]) {
    for (id, day) in memories {
        let at = format!("{day}T12:00:00+00:00");
        Memories::new(store)
            .insert(&NewMemory::new(*id, format!("note {id}"), &at))
            .unwrap();
    }
}

fn mark(w: &Wiki, store: &Store<'_>, through: &str) -> WikiCompile {
    w.compile(store, 10, true, Some(through)).unwrap()
}

fn through_of(w: &Wiki, store: &Store<'_>) -> String {
    match w.compile(store, 10, false, None).unwrap() {
        WikiCompile::Brief { through, .. } => through,
        other => panic!("expected a brief, got {other:?}"),
    }
}

const OLD_AND_NEW: &[(&str, &str)] = &[
    ("old1", "2026-02-01"),
    ("old2", "2026-03-01"),
    ("new1", "2026-11-02"),
    ("new2", "2026-11-03"),
];

#[test]
fn a_recent_lane_compiles_first_and_leaves_the_backlog_waiting() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (w, _root) = wiki("lane_first");
    remember_on(&store, OLD_AND_NEW);

    let queue = set_since(&store, "2026-11-01", false).unwrap();
    assert_eq!((queue.recent, queue.backlog), (2, 2));
    let batch = w.pending_batch(&store, 20).unwrap().unwrap();
    let ids: Vec<&str> = batch.sources.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids, ["new1", "new2"]);
    let through = through_of(&w, &store);
    assert!(matches!(
        mark(&w, &store, &through),
        WikiCompile::Integrated {
            sources_marked: 2,
            ..
        }
    ));
    let queue = queue_of(&store).unwrap();
    assert_eq!((queue.recent, queue.backlog), (0, 2));
    assert_eq!(pending_compile_count(&store).unwrap(), 2);
    assert!(matches!(
        mark(&w, &store, &through),
        WikiCompile::Noop { .. }
    ));
}

#[test]
fn dry_run_counts_without_starting_a_lane() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    remember_on(&store, OLD_AND_NEW);

    let queue = set_since(&store, "2026-11-01", true).unwrap();
    assert_eq!((queue.recent, queue.backlog), (2, 2));
    assert_eq!(queue_of(&store).unwrap().since, None);
}

#[test]
fn a_bad_future_reached_or_second_date_is_refused() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (w, _root) = wiki("lane_refused");
    remember_on(&store, OLD_AND_NEW);
    for bad in ["soon", "2026-1-5", "2999-01-01"] {
        assert!(set_since(&store, bad, false).is_err(), "{bad}");
    }
    let through = through_of(&w, &store);
    // A brief not yet marked already reaches November.
    assert!(set_since(&store, "2026-03-01", false).is_err());
    mark(&w, &store, &through);
    assert!(set_since(&store, "2026-03-01", false).is_err());

    remember_on(&store, &[("new3", "2026-12-01")]);
    set_since(&store, "2026-12-01", false).unwrap();
    assert!(set_since(&store, "2026-12-01", false).is_ok());
    assert!(set_since(&store, "2026-12-02", false).is_err());
}

#[test]
fn marking_without_through_is_refused_while_a_lane_exists() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (w, _root) = wiki("lane_through");
    remember_on(&store, OLD_AND_NEW);
    set_since(&store, "2026-11-01", false).unwrap();
    assert!(w.compile(&store, 10, true, None).is_err());
}

#[test]
fn a_recent_brief_does_not_authorise_a_backlog_mark() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (w, _root) = wiki("lane_issued");
    remember_on(&store, OLD_AND_NEW);
    set_since(&store, "2026-11-01", false).unwrap();
    through_of(&w, &store);
    let unseen = r#"["2026-03-01T12:00:00+00:00","old2"]"#;
    assert!(w.compile(&store, 10, true, Some(unseen)).is_err());
    assert_eq!(queue_of(&store).unwrap().backlog, 2);
}

#[test]
fn dropping_the_lane_returns_its_sources_to_the_backlog() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (w, _root) = wiki("lane_drop");
    remember_on(&store, OLD_AND_NEW);
    set_since(&store, "2026-11-01", false).unwrap();
    let through = through_of(&w, &store);
    mark(&w, &store, &through);

    let queue = set_since(&store, "none", false).unwrap();
    assert_eq!((queue.since, queue.recent, queue.backlog), (None, 0, 4));
    assert_eq!(compile_ids(&w, &store), ["old1", "old2", "new1", "new2"]);
}

#[test]
fn a_brief_from_a_replaced_lane_marks_nothing() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (w, _root) = wiki("lane_replaced");
    remember_on(
        &store,
        &[
            ("o", "2026-10-05"),
            ("n1", "2026-11-02"),
            ("n2", "2026-11-03"),
        ],
    );
    set_since(&store, "2026-11-01", false).unwrap();
    let stale = through_of(&w, &store);

    set_since(&store, "none", false).unwrap();
    set_since(&store, "2026-10-01", false).unwrap();
    let fresh = through_of(&w, &store);

    assert!(w.compile(&store, 10, true, Some(&stale)).is_err());
    assert_eq!(queue_of(&store).unwrap().recent, 3, "nothing was marked");
    assert!(matches!(
        mark(&w, &store, &fresh),
        WikiCompile::Integrated {
            sources_marked: 3,
            ..
        }
    ));
}

#[test]
fn a_brief_from_a_dropped_lane_is_refused_even_at_the_same_date() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (w, _root) = wiki("lane_same_date");
    remember_on(&store, OLD_AND_NEW);
    set_since(&store, "2026-11-01", false).unwrap();
    let stale = through_of(&w, &store);

    set_since(&store, "none", false).unwrap();
    assert!(w.compile(&store, 10, true, Some(&stale)).is_err());
    set_since(&store, "2026-11-01", false).unwrap();
    through_of(&w, &store);
    assert!(w.compile(&store, 10, true, Some(&stale)).is_err());
    let queue = queue_of(&store).unwrap();
    assert_eq!((queue.recent, queue.backlog), (2, 2));
    assert!(w
        .compile(&store, 10, true, Some(r#"["a","b","c","d"]"#))
        .is_err());
}

#[test]
fn a_backlog_brief_issued_before_a_lane_still_marks_the_backlog() {
    let db = Database::open_in_memory().unwrap();
    let store = db.store();
    let (w, _root) = wiki("lane_legacy");
    remember_on(&store, &[("old1", "2026-02-01")]);
    let backlog = through_of(&w, &store);
    remember_on(&store, &[("new1", "2026-11-02")]);
    set_since(&store, "2026-11-01", false).unwrap();
    assert!(matches!(
        mark(&w, &store, &backlog),
        WikiCompile::Integrated {
            sources_marked: 1,
            ..
        }
    ));
    let queue = queue_of(&store).unwrap();
    assert_eq!((queue.recent, queue.backlog), (1, 0));
}

#[test]
fn a_run_logs_its_steps_and_why_it_stopped() {
    let db = Database::open_in_memory().unwrap();
    remember(&db.store(), &[("m1", "rust note")]);
    let (w, _root) = wiki("run_log");
    assert!(w.compile_log(10).unwrap().is_empty());

    let options = AutoOptions::default();
    run(&w, &db, &Scribe::new(Fault::Fails), None, &options).unwrap();
    let log = w.compile_log(10).unwrap();
    assert!(log[0].contains("run started, up to 5 batch(es)"), "{log:?}");
    assert!(log[1].contains("batch 1 of 5: 1 source(s)"), "{log:?}");
    assert!(log.last().unwrap().contains("run stopped: "), "{log:?}");

    run(&w, &db, &Scribe::new(Fault::None), None, &options).unwrap();
    let log = w.compile_log(2).unwrap();
    assert!(log[0].contains("wrote [["), "{log:?}");
    assert!(
        log[1].contains("run finished: 1 batch(es), 1 source(s) marked"),
        "{log:?}"
    );
}

/// A writer whose error quotes a model server's reply body.
struct Echo(&'static str);

impl WikiWriter for Echo {
    fn write_page(&self, _: &PageRequest<'_>) -> Result<PageDraft, String> {
        Err(self.0.to_string())
    }
}

#[test]
fn the_log_names_the_failure_without_quoting_the_model_server() {
    let db = Database::open_in_memory().unwrap();
    remember(&db.store(), &[("m1", "rust note")]);
    let (w, _root) = wiki("log_no_body");
    let reply = "wiki model returned 500: {\"echo\":\"SENTINEL\"}\nsecond SENTINEL line";

    let report = run(&w, &db, &Echo(reply), None, &AutoOptions::default()).unwrap();

    assert!(
        report.stopped.unwrap().contains("SENTINEL"),
        "the caller still sees it"
    );
    let log = w.compile_log(10).unwrap().join("\n");
    assert!(log.contains("returned HTTP 500"), "{log}");
    assert!(!log.contains("SENTINEL"), "{log}");
}

#[test]
fn the_log_does_not_quote_what_a_rewrite_dropped() {
    let db = Database::open_in_memory().unwrap();
    remember(&db.store(), &[("mem_a", "rust note")]);
    let (w, _root) = wiki("log_no_span");
    let text = "# Rust\n\nRust keeps `SENTINEL` here.\n";
    w.write_page(&db.store(), "Rust", text, None)
        .unwrap()
        .unwrap();
    let writer = Drops;

    let report = run(&w, &db, &writer, None, &AutoOptions::default()).unwrap();

    assert!(report.stopped.unwrap().contains("SENTINEL"));
    let log = w.compile_log(10).unwrap().join("\n");
    assert!(
        log.contains("a rewrite dropped a backticked detail"),
        "{log}"
    );
    assert!(!log.contains("SENTINEL"), "{log}");
}

/// Names the page `Rust` and leaves its backticked span out.
struct Drops;

impl WikiWriter for Drops {
    fn write_page(&self, request: &PageRequest<'_>) -> Result<PageDraft, String> {
        let ids: String = request
            .sources
            .iter()
            .map(|s| format!("(`{}`)", s.id))
            .collect();
        Ok(PageDraft {
            title: "Rust".into(),
            content: format!("# Rust\n\nA rewrite that is long enough to pass. {ids}\n"),
        })
    }
}

#[test]
fn a_log_entry_is_one_line_and_only_the_logs_end_is_read() {
    let (w, root) = wiki("log_bounds");
    w.append_log("note\n- 2026-01-01T00:00:00Z compile: forged")
        .unwrap();
    assert!(w.compile_log(10).unwrap().is_empty());

    w.append_log("compile: old").unwrap();
    w.append_log(&"x".repeat(70_000)).unwrap();
    w.append_log("compile: new").unwrap();
    let log = w.compile_log(10).unwrap();
    assert_eq!(log.len(), 1, "{root:?}");
    assert!(log[0].ends_with("new"), "{log:?}");
}

#[test]
fn a_half_written_or_stray_line_is_not_a_log_entry() {
    let (w, root) = wiki("log_partial");
    w.append_log("compile: whole").unwrap();
    let path = root.join("log.md");
    let mut log = std::fs::read_to_string(&path).unwrap();
    log.push_str("- not-a-time compile: stray\n- 2026-01-01T00:00:00Z compile: half");
    std::fs::write(&path, log).unwrap();

    let entries = w.compile_log(10).unwrap();

    assert_eq!(entries.len(), 1, "{entries:?}");
    assert!(entries[0].ends_with("whole"), "{entries:?}");
}
