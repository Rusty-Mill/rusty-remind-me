use super::*;
use crate::db::dialogs::{DialogLog, NewDialog};
use crate::db::memories::NewMemory;
use crate::dialog_strip::{dir_beside, Memories, DIALOG_CATEGORY};
use crate::Database;
use std::fs;
use std::path::PathBuf;

pub(super) struct Fixture(pub(super) PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) fn fixture() -> (Fixture, Database) {
    let dir = std::env::temp_dir().join(format!("revstrip-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&dir).unwrap();
    let db = Database::create_sqlite(&dir.join("fixture.db")).unwrap();
    (Fixture(dir), db)
}

pub(super) fn seed(store: &Store<'_>, id: &str, body: &str) -> PathBuf {
    let mut memory = NewMemory::new(id, "", "now");
    memory.category = DIALOG_CATEGORY.into();
    memory.metadata = serde_json::json!({"dialog_store":true});
    Memories::new(store).insert(&memory).unwrap();
    let dir = dir_beside(store.path().unwrap()).unwrap();
    let blobs = BlobStore::new(dir.join("blobs"));
    let path = blobs.path(&content_key(body.as_bytes()));
    DialogLog::new(SqliteDialogs::open(&dir).unwrap(), blobs)
        .record(&NewDialog {
            id,
            capture_id: id,
            session_id: None,
            project: None,
            created_at: "now",
            body,
        })
        .unwrap();
    path
}

pub(super) fn add(store: &Store<'_>, id: &str, body: &str, metadata: &str) -> i64 {
    let history = Revisions::new(store);
    let mut row = history.current(id).unwrap().unwrap();
    row.content = body.into();
    row.metadata = metadata.into();
    history.insert(id, &row, "now", Some("recapture")).unwrap();
    history.list(id, 1).unwrap()[0].id
}

#[test]
fn closed_dialog_copy_remains_sidecar_free_and_existing_sidecars_block_reads() {
    let (_dir, db) = fixture();
    let store = db.store();
    seed(&store, "d", "full");
    add(&store, "d", "full", "{}");
    let dir = store_dir(&store).unwrap();
    let sidecars =
        ["-wal", "-shm", "-journal"].map(|suffix| dir.join(format!("{DIALOGS_FILE}{suffix}")));
    let clean = || assert!(sidecars.iter().all(|p| !p.exists()));
    clean();
    let report = plan(&store).unwrap();
    clean();
    let resume = || reconcile(&store, &report.inventory, &report.inventory_digest, "op");
    resume().unwrap();
    clean();
    for path in &sidecars {
        fs::write(path, b"not checkpointed").unwrap();
        assert!(plan(&store).is_err());
        assert!(resume().is_err());
        assert_eq!(fs::read(path).unwrap(), b"not checkpointed");
        fs::remove_file(path).unwrap();
        clean();
    }
}

#[test]
fn read_only_sorted_inventory_binds_ids_hashes_byte_lengths_and_class() {
    let (_dir, db) = fixture();
    let store = db.store();
    let id = "a\tquote";
    let body = "café";
    seed(&store, id, body);
    let a = add(&store, id, body, "{}");
    let b = add(&store, id, body, "{}");
    add(&store, id, "", "null");
    Memories::new(&store)
        .insert(&NewMemory::new("note", "note", "now"))
        .unwrap();
    add(&store, "note", "private", "{}");
    let before = Revisions::new(&store).list(id, usize::MAX).unwrap();
    let report = plan(&store).unwrap();
    assert_eq!(
        report.equal,
        Total {
            revisions: 2,
            bytes: 10
        }
    );
    assert_eq!(report.would_free_bytes, 10);
    let hash = content_key(body.as_bytes());
    let metadata_hash = content_key(b"{}");
    let expected: String = [a, b]
        .iter()
        .map(|rid| {
            format!("[{rid},\"a\\tquote\",\"{hash}\",5,\"{hash}\",\"equal\",\"{metadata_hash}\"]\n")
        })
        .collect();
    assert_eq!(report.inventory, expected);
    assert_eq!(report.inventory_digest, content_key(expected.as_bytes()));
    assert_eq!(plan(&store).unwrap(), report);
    assert_eq!(Revisions::new(&store).list(id, usize::MAX).unwrap(), before);
}
#[test]
fn verified_prefix_is_covered_but_other_blocks_the_whole_plan() {
    let (_dir, db) = fixture();
    let store = db.store();
    seed(&store, "d", "éclair");
    add(&store, "d", "éclair", "{}");
    let prefix = add(&store, "d", "é", "{}");
    let covered = plan(&store).unwrap();
    assert!(covered.refusals.is_empty());
    assert_eq!(covered.would_free_bytes, 9);
    assert!(covered.inventory.contains("\"prefix\""));
    let entry: Entry = serde_json::from_str(covered.inventory.lines().last().unwrap()).unwrap();
    let row = Revisions::new(&store)
        .revision("d", prefix)
        .unwrap()
        .unwrap();
    let mut blank = row.clone();
    blank.metadata = entry.stamped_metadata(&row, "op", "now").unwrap();
    blank.content.clear();
    assert_eq!(entry.restored(&blank, "op", "éclair").unwrap(), row);
    assert!(entry.restored(&blank, "op", "éclaiX").is_err());
    assert!(entry.restored(&blank, "op", "é").is_err());
    assert_eq!(
        reconcile(&store, &covered.inventory, &covered.inventory_digest, "op")
            .unwrap()
            .original
            .len(),
        2
    );
    let (_partial_dir, partial) = fixture();
    seed(&partial.store(), "d", "éclair");
    add(&partial.store(), "d", "éclair", "{}");
    add(&partial.store(), "d", "", &blank.metadata);
    assert_eq!(
        reconcile(
            &partial.store(),
            &covered.inventory,
            &covered.inventory_digest,
            "op"
        )
        .unwrap()
        .blanked,
        [prefix]
    );
    let other = add(&store, "d", "clair", "{}");
    let report = plan(&store).unwrap();
    assert_eq!(
        report.prefix,
        Total {
            revisions: 1,
            bytes: 2
        }
    );
    assert_eq!(
        report.other,
        Total {
            revisions: 1,
            bytes: 5
        }
    );
    assert!(!report.refusals.contains_key(&prefix));
    assert_eq!(report.refusals[&other], Reason::Other);
    assert_eq!(report.would_free_bytes, 0);
    assert!(report.inventory.is_empty());
    assert!(report.inventory_digest.is_empty());
}
#[test]
fn integrity_failures_name_every_affected_revision_and_never_repair_blobs() {
    let (_dir, db) = fixture();
    let store = db.store();
    let mut orphan = NewMemory::new("orphan", "", "now");
    orphan.category = DIALOG_CATEGORY.into();
    Memories::new(&store).insert(&orphan).unwrap();
    let orphan_id = add(&store, "orphan", "missing", "{}");
    let missing = seed(&store, "lost", "gone");
    fs::remove_file(&missing).unwrap();
    let lost = add(&store, "lost", "gone", "{}");
    let also_lost = add(&store, "lost", "go", "{}");
    let damaged = seed(&store, "corrupt", "real");
    fs::write(&damaged, b"fake").unwrap();
    let corrupt = add(&store, "corrupt", "fake", "{}");
    let truncated = seed(&store, "short", "before");
    fs::write(&truncated, b"b").unwrap();
    let short = add(&store, "short", "b", "{}");
    let report = plan(&store).unwrap();
    assert_eq!(
        report.refusals,
        BTreeMap::from([
            (orphan_id, Reason::NoStoreRow),
            (lost, Reason::BlobMissing),
            (also_lost, Reason::BlobMissing),
            (corrupt, Reason::BlobMismatch),
            (short, Reason::BlobMismatch)
        ])
    );
    assert!(report.inventory_digest.is_empty());
    assert!(!missing.exists());
    assert_eq!(fs::read(damaged).unwrap(), b"fake");
}
#[test]
fn malformed_or_pre_stamped_metadata_refuses_before_any_change() {
    let (_dir, db) = fixture();
    let store = db.store();
    seed(&store, "d", "full");
    let mut ids = Vec::new();
    for metadata in [
        "{",
        "[]",
        "null",
        r#"{"revstrip_op":null}"#,
        r#"{"text_hash":""}"#,
        r#"{"text_bytes":0}"#,
        r#"{"dialog_store":false}"#,
        r#"{"stripped_at":null}"#,
    ] {
        ids.push(add(&store, "d", "full", metadata));
    }
    add(&store, "d", "full", r#"{"original":{"text_hash":"ok"}}"#);
    let before = Revisions::new(&store).list("d", usize::MAX).unwrap();
    let report = plan(&store).unwrap();
    assert_eq!(report.refusals.keys().copied().collect::<Vec<_>>(), ids);
    assert_eq!(report.equal.revisions, 9);
    assert!(report.inventory.is_empty());
    assert_eq!(
        Revisions::new(&store).list("d", usize::MAX).unwrap(),
        before
    );
}
#[test]
fn preflight_rejects_stale_approval_non_primary_and_unknown_or_low_space() {
    let (_dir, db) = fixture();
    let store = db.store();
    seed(&store, "d", "full");
    add(&store, "d", "full", "{}");
    let approved = plan(&store).unwrap().inventory_digest;
    let space = Space {
        available: 200,
        database: 100,
        backup: 100,
    };
    assert!(before_backup(&store, Mode::Primary, &approved, Some(space)).is_ok());
    assert!(before_backup(&store, Mode::Shadow, &approved, Some(space)).is_err());
    assert!(before_backup(&store, Mode::Primary, &approved, None).is_err());
    for available in [0, 199] {
        assert!(before_backup(
            &store,
            Mode::Primary,
            &approved,
            Some(Space { available, ..space })
        )
        .is_err());
    }
    assert!(before_backup(
        &store,
        Mode::Primary,
        &approved,
        Some(Space {
            database: u64::MAX,
            ..space
        })
    )
    .is_err());
    add(&store, "d", "full", "{}");
    assert!(before_backup(&store, Mode::Primary, &approved, Some(space)).is_err());
    add(&store, "d", "different", "{}");
    assert!(before_backup(&store, Mode::Primary, "", Some(space)).is_err());
}
#[test]
#[cfg(unix)]
fn backup_is_bound_to_inventory_even_if_a_later_source_read_matches_the_copy() {
    let (_dir, db) = fixture();
    let store = db.store();
    seed(&store, "d", "full");
    add(&store, "d", "fu", "{}");
    let approved = plan(&store).unwrap();
    // Both a late source read and the backup could now show the same
    // changed row. Only the original approval is authoritative.
    for (id, text, metadata, shift) in [
        ("d", "fu", "{}", false),
        ("d", "fx", "{}", false),
        ("d", "full", "{}", false),
        ("d", "fu", "{ }", false),
        ("other", "fu", "{}", false),
        ("d", "fu", "{}", true),
    ] {
        let (_copy_dir, copy) = fixture();
        let copy = copy.store();
        seed(&copy, id, "full");
        if shift {
            add(&copy, id, "", "{}");
        }
        add(&copy, id, text, metadata);
        let matches = id == "d" && text == "fu" && metadata == "{}" && !shift;
        assert_eq!(
            verify_inventory_rows(&copy, &approved.inventory).is_ok(),
            matches
        );
    }
}

#[test]
#[cfg(unix)]
fn backup_must_reopen_and_match_even_when_revision_counts_agree() {
    use crate::db::{sqlite, store_kind::sqlite_dir};
    let (dir, db) = fixture();
    let path = dir.0.join("fixture.db");
    let source = sqlite_dir(&path);
    {
        let store = db.store();
        seed(&store, "d", "full");
        add(&store, "d", "full", "{}");
    }
    drop(db);
    // Closed synthetic files only. The runtime backup command is not used.
    let copy = dir.0.join("backup");
    fs::create_dir(&copy).unwrap();
    let db = Database::open_backend(
        Box::new(sqlite::SqliteTables::open_existing_read_only(&source).unwrap()),
        Some(path),
    )
    .unwrap();
    let store = db.store();
    let approved = plan(&store).unwrap().inventory_digest;
    assert!(check_backup_revisions(&store, &source, &approved).is_err());
    assert!(check_backup_revisions(&store, &copy, &approved).is_err());
    fs::hard_link(source.join(sqlite::FILE), copy.join(sqlite::FILE)).unwrap();
    assert!(check_backup_revisions(&store, &copy, &approved).is_err());
    fs::remove_file(copy.join(sqlite::FILE)).unwrap();
    fs::copy(source.join(sqlite::FILE), copy.join(sqlite::FILE)).unwrap();
    assert!(check_backup_revisions(&store, &copy, &approved).is_ok());
    assert!(check_backup_revisions(&store, &copy, "stale").is_err());
    #[cfg(unix)]
    for suffix in ["-wal", "-shm", "-journal"] {
        let sidecar = copy.join(format!("{}{suffix}", sqlite::FILE));
        std::os::unix::fs::symlink("missing-target", &sidecar).unwrap();
        assert!(check_backup_revisions(&store, &copy, &approved).is_err());
        fs::remove_file(sidecar).unwrap();
    }
    let (other_dir, other) = fixture();
    seed(&other.store(), "d", "fake");
    add(&other.store(), "d", "fake", "{}");
    drop(other);
    let different = sqlite_dir(&other_dir.0.join("fixture.db"));
    assert!(check_backup_revisions(&store, &different, &approved).is_err());
}
#[test]
fn proposed_stamp_and_inverse_round_trip_raw_metadata_and_refuse_foreign_or_damaged_rows() {
    let (_dir, db) = fixture();
    let store = db.store();
    seed(&store, "d", "café");
    for metadata in ["{}", "  {  }  ", r#" { "z":1.00, "nested":{ "x":true } } "#] {
        let rid = add(&store, "d", "café", metadata);
        let row = Revisions::new(&store).revision("d", rid).unwrap().unwrap();
        let hash = content_key(row.content.as_bytes());
        let entry = Entry(
            rid,
            "d".into(),
            hash.clone(),
            5,
            hash,
            Coverage::Equal,
            content_key(metadata.as_bytes()),
        );
        let mut escaped = row.clone();
        escaped.metadata = entry.stamped_metadata(&row, "quoted\"op", "now").unwrap();
        escaped.content.clear();
        assert_eq!(entry.restored(&escaped, "quoted\"op", "café").unwrap(), row);
        let stamp = entry.stamped_metadata(&row, "op", "now").unwrap();
        let mut blank = row.clone();
        blank.content.clear();
        blank.metadata = stamp;
        assert_eq!(entry.restored(&blank, "op", "café").unwrap(), row);
        assert!(entry.restored(&blank, "foreign", "café").is_err());
        assert!(entry.restored(&blank, "op", "wrong").is_err());
        assert!(entry.restored(&row, "op", "café").is_err());
        blank.metadata = blank.metadata.replace("text_hash", "something_else");
        assert!(entry.restored(&blank, "op", "café").is_err());
        assert_eq!(
            Revisions::new(&store).revision("d", rid).unwrap().unwrap(),
            row
        );
    }
}
#[test]
fn metadata_only_replacements_in_original_and_stamped_rows_break_approval() {
    let (_dir, db) = fixture();
    let store = db.store();
    seed(&store, "d", "full");
    let a = add(&store, "d", "full", r#"{"v":1}"#);
    let b = add(&store, "d", "full", r#"{"v":1}"#);
    let report = plan(&store).unwrap();
    let entry: Entry = serde_json::from_str(report.inventory.lines().last().unwrap()).unwrap();
    let original = Revisions::new(&store).revision("d", b).unwrap().unwrap();
    let stamp = entry.stamped_metadata(&original, "op", "now").unwrap();
    let (_copy_dir, copy) = fixture();
    let copy = copy.store();
    seed(&copy, "d", "full");
    add(&copy, "d", "full", r#"{"v":2}"#);
    add(&copy, "d", "", &stamp.replace("\"v\":1", "\"v\":2"));
    let status = reconcile(&copy, &report.inventory, &report.inventory_digest, "op").unwrap();
    assert_eq!(status.conflicts, [a, b]);
    let (_changed_dir, changed) = fixture();
    seed(&changed.store(), "d", "full");
    add(&changed.store(), "d", "full", r#"{"v":1 }"#);
    add(&changed.store(), "d", "full", r#"{"v":1}"#);
    assert_ne!(
        plan(&changed.store()).unwrap().inventory_digest,
        report.inventory_digest
    );
}

#[test]
fn reconcile_uses_the_saved_inventory_after_a_partial_batch() {
    let (_dir, db) = fixture();
    let store = db.store();
    seed(&store, "d", "full");
    let first = add(&store, "d", "full", "{}");
    let second = add(&store, "d", "full", "{}");
    let report = plan(&store).unwrap();
    let saved = &report.inventory;
    let digest = &report.inventory_digest;
    let entry: Entry = serde_json::from_str(saved.lines().next().unwrap()).unwrap();
    let original = Revisions::new(&store)
        .revision("d", first)
        .unwrap()
        .unwrap();
    let stamp = entry.stamped_metadata(&original, "op", "now").unwrap();
    // Independently seed an interrupted state; never update a revision.
    let (_partial_dir, partial) = fixture();
    let partial = partial.store();
    let path = seed(&partial, "d", "full");
    assert_eq!(add(&partial, "d", "", &stamp), first);
    assert_eq!(add(&partial, "d", "full", "{}"), second);
    let fresh = plan(&partial).unwrap();
    assert!(reconcile(&partial, saved, &fresh.inventory_digest, "op").is_err());
    let status = reconcile(&partial, saved, digest, "op").unwrap();
    assert_eq!(status.blanked, [first]);
    assert_eq!(status.original, [second]);
    assert!(status.conflicts.is_empty());
    assert_eq!(
        reconcile(&partial, saved, digest, "foreign")
            .unwrap()
            .conflicts,
        [first]
    );
    fs::write(path, b"fake").unwrap();
    assert_eq!(
        reconcile(&partial, saved, digest, "op").unwrap().conflicts,
        [first, second]
    );
    let (_other_dir, replaced) = fixture();
    seed(&replaced.store(), "d", "full");
    add(&replaced.store(), "d", "oops", "{}");
    assert_eq!(
        reconcile(&replaced.store(), saved, digest, "op")
            .unwrap()
            .conflicts,
        [first, second]
    );
}
