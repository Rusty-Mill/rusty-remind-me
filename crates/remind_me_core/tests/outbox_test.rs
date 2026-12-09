//! Coverage for outbox growth and its pruning.
//!
//! The repositories queue an outbox row for every local write in a store
//! that synced (`#76`'s `sync_flags` gate; every test here marks its store
//! that way via [`syncing_db`], since this file is entirely about what
//! accumulates in one). Nothing drains the outbox since multi-node sync was
//! removed (card #746), so without a retention rule
//! the table grows without bound — carrying a full JSON copy of the memory
//! each time.
//!
//! Since issue #100 "every write" excludes access tracking: an update is
//! queued only when `updated_at` moved, so a read no longer queues a row.
//! Two tests here previously asserted the opposite and now pin the new
//! behavior from both sides — a read queues nothing, a real edit still queues
//! exactly one.

use chrono::{Duration, Utc};
use remind_me_core::db::queries;
use remind_me_core::db::sync_state::SyncState;
use remind_me_core::db::Store;
use remind_me_core::sync::{prune_outbox, DEFAULT_OUTBOX_RETENTION_DAYS, HUB_REMOTE_ID};
use remind_me_core::testing::{self, Table};
use remind_me_core::{
    Database, MemoryAddInput, MemorySearchInput, MemoryUpdateInput, UpdateOutcome,
};

/// An in-memory store marked as one that synced.
fn syncing_db() -> Database {
    let db = Database::open_in_memory().unwrap();
    testing::mark_store_syncing(&db.store()).unwrap();
    db
}

/// Open the store at `path`, marked as one that synced.
fn open_syncing(path: &std::path::Path) -> Database {
    let db = Database::open(path).unwrap();
    testing::mark_store_syncing(&db.store()).unwrap();
    db
}

fn add(store: &Store<'_>, content: &str) -> String {
    queries::add_memory(
        store,
        MemoryAddInput {
            sensitive: false,
            content: content.to_string(),
            category: "general".into(),
            tags: vec![],
            source: "manual".into(),
            metadata: serde_json::json!({}),
            subject: None,
            predicate: None,
            object: None,
            entities: vec![],
            ..Default::default()
        },
    )
    .unwrap()
    .id
}

fn search(store: &Store<'_>, query: &str) {
    queries::search_with_expansions(
        store,
        &MemorySearchInput {
            scope: Default::default(),
            strategy: Default::default(),
            include_sensitive: false,
            include_quarantined: false,
            query: query.to_string(),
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
            include_raw: false,
            filters: Default::default(),
            window: Default::default(),
            as_of: None,
            valid_at: None,
        },
    )
    .unwrap();
}

fn outbox_rows(store: &Store<'_>) -> i64 {
    testing::count(store, Table::SyncOutbox).unwrap()
}

fn backdate_outbox(store: &Store<'_>, days: i64) {
    let when = (Utc::now() - Duration::days(days)).to_rfc3339();
    for row in testing::outbox_rows(store).unwrap() {
        testing::set_outbox_column(store, row.id, "created_at", &when).unwrap();
    }
}

#[test]
fn writes_still_reach_the_outbox() {
    let db = syncing_db();
    let store = db.store();
    for i in 0..5 {
        add(&store, &format!("memory {}", i));
    }

    // Pruning must not amount to disabling the outbox: an unsent, in-window row
    // is exactly what a sync engine would push.
    assert_eq!(outbox_rows(&store), 5);
}

#[test]
fn reads_no_longer_grow_the_outbox() {
    let db = syncing_db();
    let store = db.store();
    add(&store, "quokka sighting");
    let after_write = outbox_rows(&store);

    search(&store, "quokka");

    // Recording access is an UPDATE, so before issue #100 the update trigger
    // fired on it and every read enqueued a full-payload row. The trigger now
    // requires `updated_at` to actually have moved, and access tracking does
    // not touch it — so a read is invisible to sync, which is what it should
    // always have been: a row whose `updated_at` did not advance loses LWW
    // against the peer's own copy on arrival anyway.
    assert_eq!(
        outbox_rows(&store),
        after_write,
        "recording access on read must not enqueue an outbox row"
    );
}

#[test]
fn a_real_content_change_still_reaches_the_outbox() {
    let db = syncing_db();
    let store = db.store();
    let id = add(&store, "quokka sighting");
    let after_write = outbox_rows(&store);

    let outcome = queries::update_memory(
        &store,
        &MemoryUpdateInput {
            project: None,
            sensitive: None,
            memory_id: id,
            if_version: None,
            content: Some("quokka sighting, confirmed".into()),
            category: None,
            tags: None,
            metadata: None,
            clear_superseded: false,
        },
    )
    .unwrap();
    assert!(matches!(outcome, UpdateOutcome::Updated(_)));

    // The other half of the guard: scoping reads out must not scope genuine
    // edits out with them. Exactly one row, not zero and not two.
    assert_eq!(
        outbox_rows(&store),
        after_write + 1,
        "a content edit must still enqueue exactly one outbox row"
    );
    let operation = testing::outbox_rows(&store)
        .unwrap()
        .pop()
        .unwrap()
        .operation;
    assert_eq!(operation, "update");
}

#[test]
fn a_project_edit_reaches_the_outbox_with_the_project() {
    // #592 backfill: setting a project must sync like any other edit.
    let db = syncing_db();
    let store = db.store();
    let id = add(&store, "quokka sighting");
    let after_write = outbox_rows(&store);

    let outcome = queries::update_memory(
        &store,
        &MemoryUpdateInput {
            project: Some(" let-em-loose ".into()),
            sensitive: None,
            memory_id: id,
            if_version: None,
            content: None,
            category: None,
            tags: None,
            metadata: None,
            clear_superseded: false,
        },
    )
    .unwrap();
    let UpdateOutcome::Updated(memory) = outcome else {
        panic!("expected an update, got {outcome:?}");
    };
    assert_eq!(memory.project.as_deref(), Some("let-em-loose"));

    assert_eq!(outbox_rows(&store), after_write + 1);
    let row = testing::outbox_rows(&store).unwrap().pop().unwrap();
    assert_eq!(row.operation, "update");
    let payload: serde_json::Value = serde_json::from_str(&row.payload).unwrap();
    assert_eq!(payload["project"], "let-em-loose");
}

#[test]
fn already_sent_rows_are_pruned_immediately() {
    let db = syncing_db();
    let store = db.store();
    add(&store, "memory one");
    add(&store, "memory two");
    let oldest = testing::outbox_rows(&store).unwrap()[0].id;
    testing::set_outbox_column(&store, oldest, "sent_at", &Utc::now().to_rfc3339()).unwrap();

    let removed = prune_outbox(&store).unwrap();

    // A sent row is echo-suppressed and never pushed again, so it needs no
    // retention window.
    assert_eq!(removed, 1);
    assert_eq!(outbox_rows(&store), 1);
}

#[test]
fn rows_the_hub_has_taken_are_pruned_immediately() {
    // Every node pulls them from the hub, and a peer can pull them from
    // this node's feed, so keeping them only held a second copy of every
    // change, deleted memories' text included (ADR-0024).
    let db = syncing_db();
    let store = db.store();
    add(&store, "taken by the hub");
    add(&store, "not yet pushed");
    let taken = testing::outbox_rows(&store).unwrap()[0].id;
    SyncState::new(&store)
        .record_sends(HUB_REMOTE_ID, &[taken], &Utc::now().to_rfc3339())
        .unwrap();

    assert_eq!(prune_outbox(&store).unwrap(), 1);
    let left = testing::outbox_rows(&store).unwrap();
    assert_eq!(left.len(), 1);
    assert_ne!(left[0].id, taken);
    assert_eq!(
        testing::count(&store, Table::SyncSends).unwrap(),
        0,
        "its send marker goes with it"
    );
}

#[test]
fn a_row_only_a_peer_has_taken_waits_for_the_window() {
    // Without the hub's marker, a row is still owed to the hub.
    let db = syncing_db();
    let store = db.store();
    add(&store, "taken by a peer only");
    let row = testing::outbox_rows(&store).unwrap()[0].id;
    SyncState::new(&store)
        .record_sends("peer_1", &[row], &Utc::now().to_rfc3339())
        .unwrap();

    assert_eq!(prune_outbox(&store).unwrap(), 0);
    assert_eq!(outbox_rows(&store), 1);
}

#[test]
fn rows_inside_the_retention_window_survive() {
    let db = syncing_db();
    let store = db.store();
    add(&store, "recent memory");
    backdate_outbox(&store, DEFAULT_OUTBOX_RETENTION_DAYS - 1);

    assert_eq!(prune_outbox(&store).unwrap(), 0);
    assert_eq!(
        outbox_rows(&store),
        1,
        "an intermittently-reachable remote must still be able to catch up"
    );
}

#[test]
fn rows_past_the_retention_window_are_pruned() {
    let db = syncing_db();
    let store = db.store();
    add(&store, "stale memory");
    backdate_outbox(&store, DEFAULT_OUTBOX_RETENTION_DAYS + 1);

    assert_eq!(prune_outbox(&store).unwrap(), 1);
    assert_eq!(outbox_rows(&store), 0);
}

#[test]
fn pruning_drops_orphaned_send_markers() {
    let db = syncing_db();
    let store = db.store();
    add(&store, "memory one");
    let outbox_id = testing::outbox_rows(&store).unwrap()[0].id;
    SyncState::new(&store)
        .record_sends("peer_1", &[outbox_id], &Utc::now().to_rfc3339())
        .unwrap();
    backdate_outbox(&store, DEFAULT_OUTBOX_RETENTION_DAYS + 1);

    prune_outbox(&store).unwrap();

    let sends = testing::count(&store, Table::SyncSends).unwrap();
    assert_eq!(
        sends, 0,
        "a send marker for a pruned row has nothing to mark"
    );
}

#[test]
fn pruning_is_idempotent() {
    let db = syncing_db();
    let store = db.store();
    add(&store, "memory one");

    assert_eq!(prune_outbox(&store).unwrap(), 0);
    assert_eq!(prune_outbox(&store).unwrap(), 0);
    assert_eq!(outbox_rows(&store), 1);
}

#[test]
fn opening_a_database_prunes_it() {
    let dir = std::env::temp_dir().join(format!("rrm_outbox_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("memories.db");
    let _ = std::fs::remove_file(&path);

    {
        let db = open_syncing(&path);
        let store = db.store();
        add(&store, "old memory");
        backdate_outbox(&store, DEFAULT_OUTBOX_RETENTION_DAYS + 1);
        assert_eq!(outbox_rows(&store), 1);
    }

    // Open is the only cycle this crate has, so it is where the rule runs.
    let db = Database::open(&path).unwrap();
    assert_eq!(outbox_rows(&db.store()), 0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_realistic_mix_of_traffic_stays_bounded() {
    let dir = std::env::temp_dir().join(format!("rrm_outbox_mix_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("memories.db");
    let _ = std::fs::remove_file(&path);

    {
        let db = open_syncing(&path);
        let store = db.store();
        for i in 0..10 {
            add(&store, &format!("quokka memory {}", i));
        }
        let after_writes = outbox_rows(&store);
        for _ in 0..20 {
            search(&store, "quokka");
        }
        // Everything so far is older than the window by the time we reopen.
        backdate_outbox(&store, DEFAULT_OUTBOX_RETENTION_DAYS + 1);
        assert!(after_writes > 0, "10 writes should have produced rows");
        assert_eq!(
            outbox_rows(&store),
            after_writes,
            "20 searches over 10 memories must add nothing (issue #100)"
        );
    }

    let db = Database::open(&path).unwrap();
    assert_eq!(
        outbox_rows(&db.store()),
        0,
        "read and write traffic past the window must not accumulate"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// The keys of every unsent outbox row, oldest first.
fn outbox_keys(store: &Store<'_>) -> Vec<String> {
    remind_me_core::db::outbox::Outbox::new(store)
        .unsent_to(HUB_REMOTE_ID, 0, 1000)
        .unwrap()
        .into_iter()
        .map(|row| row.key)
        .collect()
}

fn add_superseding(
    store: &Store<'_>,
    content: &str,
    supersedes: Vec<String>,
) -> Result<String, String> {
    queries::add_memory(
        store,
        MemoryAddInput {
            content: content.to_string(),
            supersedes,
            ..Default::default()
        },
    )
    .map(|m| m.id)
    .map_err(|e| e.to_string())
}

#[test]
fn a_retirement_by_supersedes_reaches_the_outbox_and_a_refused_one_queues_nothing() {
    let db = syncing_db();
    let store = db.store();
    let old = add(&store, "old answer");
    let before = outbox_keys(&store);

    // Refused on its second target: neither the new memory nor the first
    // retirement may reach a peer.
    add_superseding(&store, "doubled", vec![old.clone(), old.clone()]).unwrap_err();
    assert_eq!(outbox_keys(&store), before);

    let new = add_superseding(&store, "new answer", vec![old.clone()]).unwrap();
    let queued = outbox_keys(&store);
    let added = &queued[before.len()..];
    assert!(added.contains(&new), "{added:?}");
    assert!(added.contains(&old), "the retirement must sync: {added:?}");
}

#[test]
fn a_long_lived_process_prunes_expired_rows_without_a_reopen() {
    // With the sync worker gone (ADR-0032), the retention thread is what
    // keeps a long-running process's outbox inside the window, whether or
    // not compaction runs: the same open store, never reopened, loses the
    // expired row and keeps the recent one.
    let dir = std::env::temp_dir().join(format!("rrm_outbox_retention_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db = open_syncing(&dir.join("memory.db"));
    let (rows, source) = {
        let store = db.store();
        add(&store, "expired change");
        add(&store, "recent change");
        let rows = testing::outbox_rows(&store).unwrap();
        assert_eq!(rows.len(), 2);
        let expired = (Utc::now() - Duration::days(DEFAULT_OUTBOX_RETENTION_DAYS + 1)).to_rfc3339();
        testing::set_outbox_column(&store, rows[0].id, "created_at", &expired).unwrap();
        (rows, store.secondary_source().unwrap())
    };

    let pruner =
        remind_me_core::sync::retention::start_pruner(source, std::time::Duration::from_millis(20))
            .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while outbox_rows(&db.store()) > 1 && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    pruner.stop();

    let left = testing::outbox_rows(&db.store()).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].id, rows[1].id);
    drop(db);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn only_a_store_that_synced_gets_a_retention_thread() {
    let dir = std::env::temp_dir().join(format!("rrm_outbox_no_retention_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let plain = Database::open(dir.join("memory.db")).unwrap();
    assert!(remind_me_core::sync::retention::start_pruner_for(&plain.store()).is_none());
    drop(plain);
    let syncing = open_syncing(&dir.join("memory.db"));
    let pruner = remind_me_core::sync::retention::start_pruner_for(&syncing.store());
    assert!(pruner.is_some());
    drop(pruner);
    drop(syncing);
    let _ = std::fs::remove_dir_all(&dir);
}
