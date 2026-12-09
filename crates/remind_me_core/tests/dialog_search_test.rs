//! Ranked search over dialogs in primary mode (#1655, D81, D212): dialogs come
//! from the dialog store's keyword index, `memories` decides what is visible
//! (D175), and the results match shadow mode's on the same vault.

#[path = "../src/test_env.rs"]
mod test_env;

use remind_me_core::capture::auto_capture;
use remind_me_core::db::memories::{Memories, NewMemory};
use remind_me_core::db::queries;
use remind_me_core::dialog_shadow::{record_memory, ENV, MODE_ENV};
use remind_me_core::models::MemorySearchInput;
use remind_me_core::{AutoCaptureInput, Database, DIALOG_CATEGORY};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Mutex;

/// The mode settings are process-global.
static ENV_LOCK: Mutex<()> = Mutex::new(());

fn fresh(name: &str) -> (PathBuf, Database) {
    let dir = std::env::temp_dir().join(format!("rrm_dsearch_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = Database::open(dir.join("remind_me.db")).unwrap();
    (dir, db)
}

fn in_mode<T>(mode: &str, f: impl FnOnce() -> T) -> T {
    test_env::remove_var(ENV);
    test_env::set_var(MODE_ENV, mode);
    let out = f();
    test_env::remove_var(MODE_ENV);
    out
}

fn capture(db: &Database, conversation: &str) -> String {
    capture_tagged(db, conversation, &[])
}

fn capture_tagged(db: &Database, conversation: &str, tags: &[&str]) -> String {
    auto_capture(
        &db.store(),
        &AutoCaptureInput {
            conversation: conversation.into(),
            summary: "A talk.".into(),
            title: String::new(),
            tags: tags.iter().map(|t| t.to_string()).collect(),
            category: "conversation".into(),
            metadata: serde_json::json!({}),
            project: None,
        },
    )
    .unwrap()
    .dialog_id
}

fn input(query: &str, include_raw: bool, include_sensitive: bool) -> MemorySearchInput {
    MemorySearchInput {
        scope: Default::default(),
        strategy: Default::default(),
        include_sensitive,
        include_quarantined: false,
        query: query.into(),
        category: None,
        tags: None,
        limit: 20,
        token_budget: 100_000,
        response_format: Default::default(),
        include_dormant: true,
        min_vitality: 0.0,
        detail: Default::default(),
        verbose: false,
        expand_entities: false,
        include_neighbors: false,
        expand_co_retrieval: false,
        bootstrap: false,
        include_expired: true,
        min_confidence: 0.0,
        include_raw,
        filters: Default::default(),
        window: Default::default(),
        as_of: None,
        valid_at: None,
    }
}

fn ids(db: &Database, input: &MemorySearchInput) -> BTreeSet<String> {
    queries::search_memories(&db.store(), input)
        .unwrap()
        .into_iter()
        .map(|r| r.memory.id)
        .collect()
}

/// A vault with three dialogs and a fact, written in shadow mode.
fn vault(name: &str) -> (PathBuf, Database, Vec<String>, String) {
    let (dir, db) = fresh(name);
    let dialogs = in_mode("shadow", || {
        vec![
            capture(&db, "user: the kestrel nests\nassistant: on the cliff"),
            capture(&db, "user: kestrel and falcon\nassistant: both hunt"),
            capture(&db, "user: lunch plans\nassistant: soup"),
        ]
    });
    let fact = "mem_fact_kestrel".to_string();
    Memories::new(&db.store())
        .insert(&NewMemory {
            category: "fact".into(),
            ..NewMemory::new(&fact, "a kestrel is a small falcon", "2026-12-01T00:00:00Z")
        })
        .unwrap();
    (dir, db, dialogs, fact)
}

#[test]
fn primary_finds_the_same_dialogs_and_facts_as_shadow() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, db, dialogs, fact) = vault("parity");
    for query in [
        "kestrel",
        "falcon",
        "soup",
        "kestrel lunch",
        "nothing-matches",
    ] {
        let shadow = in_mode("shadow", || ids(&db, &input(query, true, false)));
        let primary = in_mode("primary", || ids(&db, &input(query, true, false)));
        let dialog_ids = |set: &BTreeSet<String>| -> BTreeSet<String> {
            set.iter()
                .filter(|id| dialogs.contains(id))
                .cloned()
                .collect()
        };
        assert_eq!(dialog_ids(&primary), dialog_ids(&shadow), "{query}");
        assert_eq!(primary.contains(&fact), shadow.contains(&fact), "{query}");
    }
    let kestrel = in_mode("primary", || ids(&db, &input("kestrel", true, false)));
    assert!(kestrel.contains(&dialogs[0]) && kestrel.contains(&dialogs[1]));
    assert!(kestrel.contains(&fact));
}

#[test]
fn dialogs_stay_out_unless_asked_in_primary() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, db, dialogs, fact) = vault("raw_off");
    let found = in_mode("primary", || ids(&db, &input("kestrel", false, false)));
    assert!(found.contains(&fact));
    assert!(dialogs.iter().all(|d| !found.contains(d)), "{found:?}");
}

#[test]
fn a_sensitive_dialog_stays_hidden_unless_asked() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, db) = fresh("sensitive");
    {
        // The store guard is held only here: a search takes its own.
        let store = db.store();
        let memories = Memories::new(&store);
        memories
            .insert(&NewMemory {
                category: DIALOG_CATEGORY.into(),
                capture_id: Some("cap_secret".into()),
                sensitive: true,
                ..NewMemory::new(
                    "mem_secret",
                    "user: the osprey plan",
                    "2026-12-01T00:00:00Z",
                )
            })
            .unwrap();
        in_mode("shadow", || {
            record_memory(&store, &memories.get_live("mem_secret").unwrap().unwrap())
        });
    }
    let hidden = in_mode("primary", || ids(&db, &input("osprey", true, false)));
    assert!(hidden.is_empty(), "{hidden:?}");
    let shown = in_mode("primary", || ids(&db, &input("osprey", true, true)));
    assert!(shown.contains("mem_secret"));
}

#[test]
fn a_store_only_dialog_is_never_shown() {
    use remind_me_core::blobs::BlobStore;
    use remind_me_core::db::dialogs::{DialogLog, NewDialog};
    use remind_me_core::db::sqlite::SqliteDialogs;
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db, _dialogs, _fact) = vault("store_only");
    let store_dir = dir.join("remind_me.db.dialogs");
    let mut log = DialogLog::new(
        SqliteDialogs::open(&store_dir).unwrap(),
        BlobStore::new(store_dir.join("blobs")),
    );
    log.record(&NewDialog {
        id: "mem_orphan",
        capture_id: "cap_orphan",
        session_id: None,
        project: None,
        created_at: "2026-12-01T00:00:00Z",
        body: "user: the merlin",
    })
    .unwrap();
    remind_me_core::dialog_index::after_append(&store_dir, "mem_orphan", "user: the merlin");
    let found = in_mode("primary", || ids(&db, &input("merlin", true, true)));
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_missing_index_is_an_error_not_a_fallback() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db, _dialogs, _fact) = vault("no_index");
    std::fs::remove_file(remind_me_core::dialog_index::index_file(
        &dir.join("remind_me.db.dialogs"),
    ))
    .unwrap();
    let result = in_mode("primary", || {
        queries::search_memories(&db.store(), &input("kestrel", true, false))
    });
    let error = result.unwrap_err().to_string();
    assert!(error.contains("dialogs reindex"), "{error}");
    // Shadow does not read the index.
    let shadow = in_mode("shadow", || ids(&db, &input("kestrel", true, false)));
    assert!(!shadow.is_empty());
}

/// Insert a dialog row as given and record it in the dialog store and index.
fn insert_dialog(db: &Database, row: NewMemory) {
    let store = db.store();
    let memories = Memories::new(&store);
    let id = row.id.clone();
    memories.insert(&row).unwrap();
    in_mode("shadow", || {
        record_memory(&store, &memories.get_live(&id).unwrap().unwrap())
    });
}

fn dialog_row(id: &str, body: &str) -> NewMemory {
    NewMemory {
        category: DIALOG_CATEGORY.into(),
        capture_id: Some(format!("cap_{id}")),
        ..NewMemory::new(id, body, "2026-12-01T00:00:00Z")
    }
}

#[test]
fn hidden_dialogs_ranked_first_never_crowd_out_a_visible_one() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, db) = fresh("crowd");
    for n in 0..12 {
        insert_dialog(
            &db,
            NewMemory {
                sensitive: true,
                ..dialog_row(&format!("mem_hidden{n:02}"), "user: heron heron heron")
            },
        );
    }
    insert_dialog(
        &db,
        dialog_row(
            "mem_seen",
            "user: a heron by the long quiet river bank today",
        ),
    );
    let mut one = input("heron", true, false);
    one.limit = 1;
    let found = in_mode("primary", || ids(&db, &one));
    assert_eq!(found, BTreeSet::from(["mem_seen".to_string()]));
}

#[test]
fn a_superseded_dialog_is_not_shown() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, db) = fresh("superseded");
    insert_dialog(
        &db,
        NewMemory {
            superseded_by: Some("mem_newer".into()),
            ..dialog_row("mem_old", "user: the plover")
        },
    );
    let shadow = in_mode("shadow", || ids(&db, &input("plover", true, false)));
    let primary = in_mode("primary", || ids(&db, &input("plover", true, false)));
    assert!(!primary.contains("mem_old"), "{primary:?}");
    assert_eq!(primary, shadow);
}

#[test]
fn a_search_that_cannot_return_dialogs_needs_no_index() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db, _dialogs, fact) = vault("fact_only");
    std::fs::remove_file(remind_me_core::dialog_index::index_file(
        &dir.join("remind_me.db.dialogs"),
    ))
    .unwrap();
    let mut facts = input("kestrel", true, false);
    facts.category = Some("fact".into());
    let found = in_mode("primary", || ids(&db, &facts));
    assert_eq!(found, BTreeSet::from([fact]));
}

#[test]
fn dialogs_compete_by_rank_not_by_the_other_index_bm25() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, db) = fresh("calibrate");
    let heavy = "kestrel ".repeat(20);
    insert_dialog(&db, dialog_row("mem_d1", &format!("user: {heavy}")));
    insert_dialog(&db, dialog_row("mem_d2", &format!("assistant: {heavy}")));
    {
        // The store guard is held only here: a search takes its own.
        let store = db.store();
        let memories = Memories::new(&store);
        for n in 0..6 {
            memories
                .insert(&NewMemory {
                    category: "fact".into(),
                    ..NewMemory::new(
                        format!("mem_f{n}"),
                        "a kestrel once flew past",
                        "2026-12-01T00:00:00Z",
                    )
                })
                .unwrap();
        }
        for n in 0..100 {
            memories
                .insert(&NewMemory {
                    category: "fact".into(),
                    ..NewMemory::new(
                        format!("mem_other{n}"),
                        "lunch plans",
                        "2026-12-01T00:00:00Z",
                    )
                })
                .unwrap();
        }
    }
    let mut two = input("kestrel", true, false);
    two.limit = 2;
    let found = in_mode("primary", || ids(&db, &two));
    assert!(
        found.iter().any(|id| id.starts_with("mem_d")),
        "a dialog makes the cut: {found:?}"
    );
}

#[test]
fn a_summary_filed_as_a_dialog_is_still_found_in_primary() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, db) = fresh("summary_dialog");
    let made = in_mode("shadow", || {
        auto_capture(
            &db.store(),
            &AutoCaptureInput {
                conversation: "user: hi\nassistant: hello".into(),
                summary: "The bittern booms at dusk.".into(),
                title: String::new(),
                tags: vec![],
                category: DIALOG_CATEGORY.into(),
                metadata: serde_json::json!({}),
                project: None,
            },
        )
        .unwrap()
    });
    let shadow = in_mode("shadow", || ids(&db, &input("bittern", true, false)));
    let primary = in_mode("primary", || ids(&db, &input("bittern", true, false)));
    assert!(shadow.contains(&made.summary_id), "{shadow:?}");
    assert_eq!(primary, shadow);
}

#[test]
fn an_indexed_summary_filed_as_a_dialog_never_takes_a_dialog_hit() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, db) = fresh("indexed_summary");
    // A backfill indexes every live dialog-category row, summaries included.
    insert_dialog(
        &db,
        NewMemory {
            metadata: serde_json::json!({"type": "summary"}),
            ..dialog_row("mem_summary", &"egret ".repeat(20))
        },
    );
    insert_dialog(
        &db,
        dialog_row("mem_talk", "user: an egret in the reeds today"),
    );
    let hits = in_mode("primary", || {
        let store = db.store();
        remind_me_core::dialog_index::ranked_hits(&store, "egret", 1, &|_| true).unwrap()
    });
    let ids: Vec<&str> = hits.iter().map(|(m, _)| m.id.as_str()).collect();
    assert_eq!(ids, ["mem_talk"]);
}

#[test]
fn a_dialog_found_by_its_tags_is_found_in_primary() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, db, _, _) = vault("tags_any");
    let tagged = in_mode("shadow", || {
        capture_tagged(&db, "user: the totals\nassistant: summed", &["ledger"])
    });
    let found = in_mode("primary", || ids(&db, &input("ledger", true, false)));
    assert!(found.contains(&tagged));
}

/// The strip runs on Unix only.
#[cfg(unix)]
#[test]
fn a_dialog_found_by_its_tags_is_still_found_in_primary_after_the_strip() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_dir, db, dialogs, _) = vault("tags");
    let tagged = in_mode("shadow", || {
        capture_tagged(&db, "user: the totals\nassistant: summed", &["ledger"])
    });
    let paged = |query: &str| -> BTreeSet<String> {
        let page = queries::search_paginated(
            &db.store(),
            &remind_me_core::models::SearchPageInput {
                query: query.into(),
                limit: 50,
                ..Default::default()
            },
        )
        .unwrap();
        page.memories.into_iter().map(|m| m.id).collect()
    };
    let shadow = in_mode("shadow", || ids(&db, &input("ledger", true, false)));
    assert!(shadow.contains(&tagged), "shadow finds it by its tags");

    in_mode("primary", || {
        let dry = remind_me_core::dialog_strip::plan(&db.store()).unwrap();
        assert_eq!(dry.findings(), 0, "{dry:?}");
        remind_me_core::dialog_strip::apply(&db, &dry.strip_digest).unwrap();
        // By its tags, from `memories` (D239); by its text, from the store.
        for (query, want) in [
            ("ledger", &tagged),
            ("totals", &tagged),
            ("soup", &dialogs[2]),
        ] {
            assert!(
                ids(&db, &input(query, true, false)).contains(want),
                "{query}"
            );
            assert!(paged(query).contains(want), "paged {query}");
        }
        // Each dialog once, though both paths find it.
        let both =
            queries::search_memories(&db.store(), &input("ledger totals", true, false)).unwrap();
        let hits = both.iter().filter(|r| r.memory.id == tagged).count();
        assert_eq!(hits, 1);
    });
}
