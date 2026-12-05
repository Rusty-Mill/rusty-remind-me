//! Reads of a body-less stub (#1655, S2a, D219, D231): in primary every
//! reader that shows or exports a dialog's text takes it from the dialog
//! store, and the checks never treat a stub's empty text as real. The stub
//! here is hand-made; the strip that writes stubs comes in its own PR.

#[path = "../src/test_env.rs"]
mod test_env;

use remind_me_core::blobs::BlobStore;
use remind_me_core::db::dialogs::{DialogLog, NewDialog};
use remind_me_core::db::memories::{Memories, NewMemory};
use remind_me_core::db::queries;
use remind_me_core::db::sqlite::SqliteDialogs;
use remind_me_core::dialog_reconcile::{check, Depth};
use remind_me_core::dialog_shadow::{ENV, MODE_ENV};
use remind_me_core::models::{
    DecomposeBatchInput, ExportInput, MemoryListInput, MemorySearchInput,
};
use remind_me_core::{Database, DIALOG_CATEGORY};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The mode settings are process-global.
static ENV_LOCK: Mutex<()> = Mutex::new(());

const BODY: &str = "user: where is the pelican report\nassistant: in the shared folder";

fn fresh(name: &str) -> (PathBuf, Database) {
    let dir = std::env::temp_dir().join(format!("rrm_stub_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    test_env::remove_var(ENV);
    test_env::set_var(MODE_ENV, "primary");
    let db = Database::open(dir.join("remind_me.db")).unwrap();
    (dir, db)
}

fn done(dir: &Path) {
    test_env::remove_var(MODE_ENV);
    let _ = std::fs::remove_dir_all(dir);
}

fn store_dir(dir: &Path) -> PathBuf {
    dir.join("remind_me.db.dialogs")
}

/// A stub as the strip leaves it: the `memories` row with no text and the
/// stub flag, its text in the store. `in_store` false leaves the store
/// without it.
fn stub(db: &Database, dir: &Path, in_store: bool) {
    Memories::new(&db.store())
        .insert(&NewMemory {
            category: DIALOG_CATEGORY.into(),
            capture_id: Some("cap_stub".into()),
            session_id: Some("sess_stub".into()),
            metadata: serde_json::json!({
                "type": "dialog",
                "capture_id": "cap_stub",
                "dialog_store": true,
            }),
            ..NewMemory::new("mem_stub", "", "2026-12-01T00:00:00Z")
        })
        .unwrap();
    let mut log = DialogLog::new(
        SqliteDialogs::open(&store_dir(dir)).unwrap(),
        BlobStore::new(store_dir(dir).join("blobs")),
    );
    if in_store {
        log.record(&NewDialog {
            id: "mem_stub",
            capture_id: "cap_stub",
            session_id: Some("sess_stub"),
            project: None,
            created_at: "2026-12-01T00:00:00Z",
            body: BODY,
        })
        .unwrap();
    }
}

#[test]
fn get_and_list_show_the_store_text_of_a_stub() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("get");
    stub(&db, &dir, true);

    let got = queries::read_memory_by_id(&db.store(), "mem_stub")
        .unwrap()
        .unwrap();
    assert_eq!(got.content, BODY);
    let raw = queries::get_memory_by_id(&db.store(), "mem_stub")
        .unwrap()
        .unwrap();
    assert_eq!(raw.content, "", "the write path still sees the stub");

    let listed = queries::list_memories(
        &db.store(),
        &MemoryListInput {
            category: Some(DIALOG_CATEGORY.into()),
            ..MemoryListInput::default()
        },
    )
    .unwrap();
    assert_eq!(listed.memories[0].content, BODY);
    done(&dir);
}

#[test]
fn search_finds_and_shows_a_stub_through_the_store_index() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("search");
    stub(&db, &dir, true);
    remind_me_core::dialog_index::reindex(&db.store(), true).unwrap();

    let input = MemorySearchInput {
        query: "pelican".into(),
        include_raw: true,
        limit: 5,
        token_budget: 100_000,
        ..MemorySearchInput::default()
    };
    let hits = queries::search_memories(&db.store(), &input).unwrap();

    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0].memory.content, BODY);
    done(&dir);
}

#[test]
fn browse_export_and_decompose_carry_the_store_text() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("readers");
    stub(&db, &dir, true);
    let store = db.store();

    let read = remind_me_core::dialog_browse::read(&store, "cap_stub", false)
        .unwrap()
        .unwrap();
    assert_eq!(read.parts[0].content, BODY);

    let records =
        remind_me_core::export::collect_export_records(&store, &ExportInput::default()).unwrap();
    let exported = records
        .iter()
        .find(|r| r["id"] == "mem_stub")
        .expect("the stub is exported");
    assert_eq!(exported["content"], BODY);

    let batch = remind_me_core::capture::undecomposed_batch(
        &store,
        &DecomposeBatchInput {
            batch_size: 10,
            idle_minutes: 0,
        },
    )
    .unwrap();
    let row = batch.memories.iter().find(|m| m.id == "mem_stub").unwrap();
    assert_eq!(row.content_snippet, BODY);
    done(&dir);
}

#[test]
fn a_stub_whose_blob_is_gone_is_an_error_never_empty_text() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("blob");
    stub(&db, &dir, true);
    std::fs::remove_dir_all(store_dir(&dir).join("blobs")).unwrap();

    assert!(queries::read_memory_by_id(&db.store(), "mem_stub").is_err());
    done(&dir);
}

#[test]
fn the_check_takes_a_stub_as_matching_its_store_row() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("check");
    stub(&db, &dir, true);

    let report = check(&db.store(), Depth::Full).unwrap().unwrap();

    assert_eq!(report.findings(), 0, "{report:?}");
    done(&dir);
}

#[test]
fn a_stub_the_store_lacks_is_a_backfill_finding_and_never_appended() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("backfill");
    stub(&db, &dir, false);

    let report = remind_me_core::dialog_backfill::plan(&db.store()).unwrap();

    assert_eq!(report.stub_missing, ["mem_stub"]);
    assert_eq!(report.would_append, 0, "{report:?}");
    assert!(report.findings() > 0);
    done(&dir);
}

#[test]
fn the_cli_get_and_the_wiki_batch_show_the_store_text() {
    use remind_me_core::daemon::ops::{execute, Op};
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("cli_wiki");
    stub(&db, &dir, true);
    let store = db.store();

    let got: Option<remind_me_core::models::Memory> = execute(
        &store,
        &Op::Get {
            id: "mem_stub".into(),
        },
    )
    .into_result()
    .unwrap();
    assert_eq!(got.unwrap().content, BODY);

    let wiki = remind_me_core::wiki_fs::Wiki::new(dir.join("wiki"));
    let batch = wiki.pending_batch(&store, 10).unwrap().unwrap();
    let source = batch.sources.iter().find(|s| s.id == "mem_stub").unwrap();
    assert_eq!(source.content, BODY);
    done(&dir);
}

#[test]
fn a_stub_the_store_lacks_is_an_error_for_the_decompose_and_wiki_readers() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("absent");
    stub(&db, &dir, false);
    let store = db.store();

    let batch = remind_me_core::capture::undecomposed_batch(
        &store,
        &DecomposeBatchInput {
            batch_size: 10,
            idle_minutes: 0,
        },
    );
    assert!(batch.is_err(), "{batch:?}");
    let wiki = remind_me_core::wiki_fs::Wiki::new(dir.join("wiki"));
    assert!(wiki.pending_batch(&store, 10).is_err());
    done(&dir);
}

#[test]
fn the_explore_graph_labels_a_stub_with_its_store_text() {
    use remind_me_core::graph_view::{focus_graph, Focus, MemberFilter};
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("graph");
    stub(&db, &dir, true);

    let graph = focus_graph(
        &db.store(),
        &Focus::Memory("mem_stub".into()),
        1,
        10,
        &MemberFilter::default(),
    )
    .unwrap();

    let node = graph.nodes.iter().find(|n| n.id == "mem_stub").unwrap();
    assert!(
        node.label.starts_with("user: where is the pelican"),
        "{}",
        node.label
    );
    done(&dir);
}

#[test]
fn a_capped_graph_never_reads_a_dialog_it_leaves_out() {
    use remind_me_core::entity::{link_memory_entity, upsert_entity};
    use remind_me_core::graph_view::{focus_graph, Focus, MemberFilter};
    use remind_me_core::models::EntityInput;
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("graph_cap");
    stub(&db, &dir, false); // its text is in no store: reading it fails
    let store = db.store();
    let tool = upsert_entity(
        &store,
        &EntityInput {
            name: "pelican".into(),
            kind: Some("tool".into()),
            aliases: Vec::new(),
        },
    )
    .unwrap()
    .id;
    link_memory_entity(&store, "mem_stub", &tool).unwrap();
    let graph = |cap| {
        focus_graph(
            &store,
            &Focus::Entity("pelican".into()),
            1,
            cap,
            &MemberFilter::default(),
        )
    };

    let capped = graph(1).unwrap();
    assert!(capped.truncated, "{capped:?}");
    assert!(
        graph(10).is_err(),
        "a dialog that is shown and unreadable fails"
    );
    done(&dir);
}
