//! The S2 strip and its rollback (#1655, D219, D225, D229, D231), on
//! synthetic vaults only.

#[path = "../src/test_env.rs"]
mod test_env;

use remind_me_core::capture::auto_capture;
use remind_me_core::db::queries;
use remind_me_core::dialog_shadow::{ENV, MODE_ENV};
use remind_me_core::dialog_strip::{
    apply, plan, restore, ApplyError, Refused, RevisionText, MARKER,
};
use remind_me_core::{AutoCaptureInput, Database};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The mode settings are process-global.
static ENV_LOCK: Mutex<()> = Mutex::new(());

fn set_mode(mode: &str) {
    test_env::remove_var(ENV);
    test_env::set_var(MODE_ENV, mode);
}

fn fresh(name: &str) -> (PathBuf, Database) {
    let dir = std::env::temp_dir().join(format!("rrm_strip_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    set_mode("primary");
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

/// A capture; its dialog row's id.
fn capture(db: &Database, conversation: &str) -> String {
    auto_capture(
        &db.store(),
        &AutoCaptureInput {
            conversation: conversation.into(),
            summary: "A talk.".into(),
            title: String::new(),
            tags: vec![],
            category: "conversation".into(),
            metadata: serde_json::json!({}),
            project: None,
        },
    )
    .unwrap()
    .dialog_id
}

/// The `memories` text of `id`, as stored.
fn stored_text(db: &Database, id: &str) -> String {
    queries::get_memory_by_id(&db.store(), id)
        .unwrap()
        .unwrap()
        .content
}

/// The path of the blob behind the store row `id`.
fn blob_of(db: &Database, dir: &Path, id: &str) -> PathBuf {
    use remind_me_core::db::dialogs::DialogStore;
    let dialogs = remind_me_core::db::sqlite::SqliteDialogs::open_read_only(
        &store_dir(dir).join("dialogs.sqlite3"),
    )
    .unwrap();
    let _ = db;
    let hash = dialogs.get(id).unwrap().unwrap().body_hash;
    remind_me_core::blobs::BlobStore::new(store_dir(dir).join("blobs")).path(&hash)
}

/// The ids a paged HTTP search for `query` returns, and its `total`.
#[cfg(unix)]
fn paged(
    db: &Database,
    query: &str,
    category: Option<&str>,
    tags: &[&str],
) -> (usize, Vec<String>) {
    let page = queries::search_paginated(
        &db.store(),
        &remind_me_core::SearchPageInput {
            query: query.into(),
            category: category.map(Into::into),
            tags: Some(tags.iter().map(|t| t.to_string()).collect()),
            entity: None,
            chips: Default::default(),
            limit: 10,
            offset: 0,
        },
    )
    .unwrap();
    (
        page.total,
        page.memories.into_iter().map(|m| m.id).collect(),
    )
}

#[cfg(unix)]
#[test]
fn strip_then_restore_round_trips_and_reads_never_change() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("round");
    let a = capture(&db, "user: the heron plan\nassistant: noted");
    let b = capture(&db, "user: the kestrel plan\nassistant: also noted");
    let before = queries::read_memory_by_id(&db.store(), &a)
        .unwrap()
        .unwrap()
        .content;

    let dry = plan(&db.store()).unwrap();
    assert_eq!(dry.findings(), 0, "{dry:?}");
    assert_eq!((dry.would_strip, dry.already_stubbed), (2, 0));
    let applied = apply(&db, &dry.strip_digest).unwrap();

    assert_eq!((applied.stripped, applied.verified), (2, 2));
    assert!(Path::new(&applied.backup).exists(), "a pre-strip backup");
    assert!(store_dir(&dir).join(MARKER).is_file());
    assert_eq!(stored_text(&db, &a), "");
    assert_eq!(stored_text(&db, &b), "");
    let read = queries::read_memory_by_id(&db.store(), &a)
        .unwrap()
        .unwrap();
    assert_eq!(read.content, before, "reads come from the store");
    // A paged search still finds a stripped dialog by its body, through the
    // store's index, and its filters still apply.
    assert_eq!(paged(&db, "heron", None, &[]), (1, vec![a.clone()]));
    assert_eq!(paged(&db, "heron", Some("dialog"), &[]).0, 1);
    assert_eq!(paged(&db, "heron", Some("fact"), &[]).0, 0);
    assert_eq!(paged(&db, "heron", None, &["absent-tag"]).0, 0);
    let again = plan(&db.store()).unwrap();
    assert_eq!((again.would_strip, again.already_stubbed), (0, 2));
    let checked = remind_me_core::dialog_reconcile::check(
        &db.store(),
        remind_me_core::dialog_reconcile::Depth::Full,
    )
    .unwrap()
    .unwrap();
    assert_eq!(checked.findings(), 0, "{checked:?}");
    // The rebuild check's owner-only scratch is Unix only, as the strip is.
    let rebuilt = remind_me_core::dialog_rebuild::check(&db.store(), None, false).unwrap();
    assert_eq!(rebuilt.findings(), 0, "{rebuilt:?}");

    let counted = restore(&db, false).unwrap();
    assert_eq!((counted.stubs, counted.restored), (2, 2));
    assert_eq!(stored_text(&db, &a), "", "a dry run writes nothing");
    let restored = restore(&db, true).unwrap();
    assert_eq!(restored.findings(), 0);
    assert!(restored.marker_removed);
    assert_eq!(stored_text(&db, &a), before);
    let row = queries::get_memory_by_id(&db.store(), &a).unwrap().unwrap();
    assert!(
        row.metadata.get("dialog_store").is_none(),
        "{:?}",
        row.metadata
    );
    assert!(!store_dir(&dir).join(MARKER).exists());
    done(&dir);
}

#[test]
fn a_wrong_digest_or_another_mode_is_refused_before_anything_is_written() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("refused");
    let a = capture(&db, "user: hello\nassistant: hi");
    let dry = plan(&db.store()).unwrap();

    let wrong = apply(&db, &"00".repeat(32)).unwrap_err();
    assert!(
        matches!(wrong, ApplyError::Refused(Refused::Digest { .. })),
        "{wrong}"
    );
    set_mode("shadow");
    let shadow = apply(&db, &dry.strip_digest).unwrap_err();
    assert!(
        matches!(shadow, ApplyError::Refused(Refused::NotPrimary)),
        "{shadow}"
    );
    set_mode("primary");

    assert_eq!(stored_text(&db, &a), "user: hello\nassistant: hi");
    assert!(!store_dir(&dir).join(MARKER).exists());
    assert!(!dir.join("backups").exists(), "no backup either");
    done(&dir);
}

#[test]
fn a_missing_or_corrupt_blob_is_refused_and_its_text_kept() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("blobs");
    let gone = capture(&db, "user: first\nassistant: one");
    let bent = capture(&db, "user: second\nassistant: two");
    std::fs::remove_file(blob_of(&db, &dir, &gone)).unwrap();
    std::fs::write(blob_of(&db, &dir, &bent), "not what was said").unwrap();

    let dry = plan(&db.store()).unwrap();
    assert_eq!(dry.blob_missing, std::slice::from_ref(&gone));
    assert_eq!(dry.blob_mismatch, std::slice::from_ref(&bent));
    let refused = apply(&db, &dry.strip_digest).unwrap_err();
    assert!(
        matches!(refused, ApplyError::Refused(Refused::Findings(2))),
        "{refused}"
    );

    assert_eq!(stored_text(&db, &gone), "user: first\nassistant: one");
    assert_eq!(stored_text(&db, &bent), "user: second\nassistant: two");
    done(&dir);
}

#[test]
fn the_dry_run_counts_dialog_revisions_that_hold_text_and_apply_does_not() {
    use remind_me_core::db::history::{Revisions, Tracked};
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("revisions");
    let dialog = capture(&db, "user: the heron plan\nassistant: noted");
    let other = queries::add_memory(
        &db.store(),
        remind_me_core::MemoryAddInput {
            content: "a plain fact".into(),
            category: "fact".into(),
            source: "manual".into(),
            metadata: serde_json::json!({}),
            ..Default::default()
        },
    )
    .unwrap()
    .id;
    let before = plan(&db.store()).unwrap();
    assert_eq!(
        before.revision_text,
        Some(RevisionText::default()),
        "a measured zero"
    );

    let snapshot = |content: &str| Tracked {
        content: content.into(),
        category: "dialog".into(),
        tags: "[]".into(),
        metadata: "{}".into(),
        sensitive: Some(false),
        project: None,
    };
    let store = db.store();
    let revisions = Revisions::new(&store);
    let at = "2026-12-01T00:00:00+00:00";
    revisions
        .insert(&dialog, &snapshot("user: older"), at, Some("recapture"))
        .unwrap();
    revisions
        .insert(&dialog, &snapshot(""), at, Some("recapture"))
        .unwrap();
    revisions
        .insert(&other, &snapshot("not a dialog"), at, None)
        .unwrap();

    let dry = plan(&store).unwrap();
    let counted = RevisionText {
        revisions: 1,
        bytes: 11,
    };
    assert_eq!(dry.revision_text, Some(counted));
    assert_eq!(dry.findings(), 0, "counting is not a refusal: {dry:?}");
    assert_eq!(
        dry.strip_digest, before.strip_digest,
        "the digest ignores revisions"
    );
    drop(store);
    // The apply plans without the census (dry run only, D1046), strips as
    // before and leaves the revision as it was.
    #[cfg(unix)]
    {
        let applied = apply(&db, &dry.strip_digest).unwrap();
        assert_eq!(
            applied.plan.revision_text, None,
            "apply never counts revisions"
        );
        assert_eq!((applied.stripped, applied.verified), (1, 1));
        assert_eq!(plan(&db.store()).unwrap().revision_text, Some(counted));
    }
    done(&dir);
}

#[cfg(unix)]
#[test]
fn after_a_strip_the_database_opens_in_primary_only_and_new_captures_are_stubs() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("after");
    capture(&db, "user: before the strip\nassistant: ok");
    let dry = plan(&db.store()).unwrap();
    apply(&db, &dry.strip_digest).unwrap();

    let new = capture(&db, "user: the osprey notes\nassistant: kept");
    assert_eq!(stored_text(&db, &new), "", "no text grows back in memories");
    let read = queries::read_memory_by_id(&db.store(), &new)
        .unwrap()
        .unwrap();
    assert_eq!(read.content, "user: the osprey notes\nassistant: kept");
    drop(db);

    set_mode("shadow");
    let err = Database::open(dir.join("remind_me.db"))
        .err()
        .expect("refused");
    assert!(err.to_string().contains("restore-bodies"), "{err}");
    set_mode("off");
    assert!(Database::open(dir.join("remind_me.db")).is_err());
    set_mode("primary");
    let db = Database::open(dir.join("remind_me.db")).unwrap();
    restore(&db, true).unwrap();
    drop(db);
    set_mode("shadow");
    assert!(
        Database::open(dir.join("remind_me.db")).is_ok(),
        "restored: shadow opens"
    );
    done(&dir);
}

#[test]
fn a_marker_that_cannot_be_published_strips_nothing() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("marker");
    let id = capture(&db, "user: the osprey plan\nassistant: noted");
    let dry = plan(&db.store()).unwrap();
    // A directory where the marker file goes: publishing it fails.
    std::fs::create_dir_all(store_dir(&dir).join(MARKER).join("blocked")).unwrap();

    assert!(apply(&db, &dry.strip_digest).is_err());

    assert_eq!(
        stored_text(&db, &id),
        "user: the osprey plan\nassistant: noted"
    );
    done(&dir);
}

#[cfg(not(unix))]
#[test]
fn off_unix_a_clean_plan_is_refused_before_anything_is_written() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (dir, db) = fresh("notunix");
    let id = capture(&db, "user: the egret plan\nassistant: noted");
    let dry = plan(&db.store()).unwrap();

    let refused = apply(&db, &dry.strip_digest).unwrap_err();

    assert!(
        matches!(refused, ApplyError::Refused(Refused::NotUnix)),
        "{refused}"
    );
    assert!(!store_dir(&dir).join(MARKER).exists());
    assert_eq!(
        restore(&db, false).unwrap().stubs,
        0,
        "nothing was stripped"
    );
    assert_eq!(
        stored_text(&db, &id),
        "user: the egret plan\nassistant: noted"
    );
    done(&dir);
}

#[test]
fn a_report_without_the_count_reads_as_not_counted_not_as_zero() {
    let legacy = serde_json::json!({
        "store_dialogs": 1, "already_stubbed": 0, "would_strip": 1, "would_free_bytes": 4,
        "no_store_row": [], "blob_missing": [], "blob_mismatch": [], "body_differs": [],
        "strip_digest": "d"
    });
    let read = |extra: Option<serde_json::Value>| {
        let mut v = legacy.clone();
        if let Some(e) = extra {
            v["revision_text"] = e;
        }
        serde_json::from_value::<remind_me_core::dialog_strip::Report>(v)
            .unwrap()
            .revision_text
    };
    assert_eq!(read(None), None, "an older daemon's report");
    assert_eq!(
        read(Some(serde_json::json!({"revisions": 0, "bytes": 0}))),
        Some(RevisionText::default())
    );
    assert_eq!(
        read(Some(serde_json::json!({"revisions": 2, "bytes": 30}))),
        Some(RevisionText {
            revisions: 2,
            bytes: 30
        })
    );
    let printed = serde_json::to_value(remind_me_core::dialog_strip::Report::default()).unwrap();
    assert!(
        printed["revision_text"].is_null(),
        "not counted prints as null"
    );
}
