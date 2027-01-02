use super::super::tests::{add, fixture, seed, Fixture};
use super::*;
use crate::db::history::Revisions;
use crate::db::memories::{Memories, NewMemory};
use std::os::unix::fs::MetadataExt;

fn closed() -> (Fixture, PathBuf, String) {
    let (dir, db) = fixture();
    let path = dir.0.join("fixture.db");
    let store = db.store();
    seed(&store, "d", "éclair");
    add(&store, "d", "é", r#" { "v":1.00 } "#);
    add(&store, "d", "éclair", "{}");
    Memories::new(&store)
        .insert(&NewMemory::new("note", "keep", "now"))
        .unwrap();
    add(&store, "note", "private", "{}");
    let digest = super::super::plan(&store).unwrap().inventory_digest;
    (dir, path, digest)
}

fn entries(dir: &Path) -> usize {
    fs::read_dir(dir).unwrap().count()
}

#[test]
fn restart_from_retained_receipt_ignores_partial_and_rechecks_published_outputs() {
    let (dir, path, digest) = closed();
    let receipt = prepare(&path, Mode::Primary, &digest).unwrap();
    let saved = serde_json::to_vec(&receipt).unwrap();
    let interrupted = stage_in(&dir.0).unwrap();
    fs::write(interrupted.join(FILE), b"torn").unwrap();
    let backup = receipt.backup(&path, Mode::Primary).unwrap();
    let count = entries(&dir.0);
    let resumed: Receipt = serde_json::from_slice(&saved).unwrap();
    assert_eq!(resumed.backup(&path, Mode::Primary).unwrap(), backup);
    assert_eq!(entries(&dir.0), count);
    let recovered = resumed.restore(&dir.0).unwrap();
    assert_eq!(receipt.restore(&dir.0).unwrap(), recovered);
    assert_eq!(entries(&dir.0), count + 1);
    assert_eq!(fs::read(interrupted.join(FILE)).unwrap(), b"torn");
    let file = recovered.join(FILE);
    fs::remove_file(&file).unwrap();
    fs::write(&file, b"foreign").unwrap();
    assert!(resumed.restore(&dir.0).is_err());
    assert_eq!(fs::read(file).unwrap(), b"foreign");
    assert_eq!(entries(&dir.0), count + 1);
}

#[test]
fn refusal_before_staging_for_bad_approval_mode_sidecars_or_collisions() {
    let (dir, path, digest) = closed();
    let receipt = prepare(&path, Mode::Primary, &digest).unwrap();
    let count = entries(&dir.0);
    assert!(prepare(&path, Mode::Primary, "stale").is_err());
    assert!(receipt.backup(&path, Mode::Shadow).is_err());
    let wal = sqlite_dir(&path).join(format!("{FILE}-wal"));
    fs::write(&wal, b"pending").unwrap();
    assert!(receipt.backup(&path, Mode::Primary).is_err());
    assert_eq!(fs::read(&wal).unwrap(), b"pending");
    fs::remove_file(wal).unwrap();
    assert_eq!(entries(&dir.0), count);
    let dest = receipt.package(&dir.0).unwrap();
    fs::create_dir(&dest).unwrap();
    assert!(receipt.backup(&path, Mode::Primary).is_err());
    assert_eq!(entries(&dest), 0);
    assert_eq!(entries(&dir.0), count + 1);
}

#[test]
fn torn_or_foreign_package_never_publishes_a_restore() {
    let (dir, path, digest) = closed();
    let receipt = prepare(&path, Mode::Primary, &digest).unwrap();
    let backup = receipt.backup(&path, Mode::Primary).unwrap();
    let count = entries(&dir.0);
    for file in [
        receipt.inventory(&backup),
        receipt.state(&backup),
        backup.join(FILE),
    ] {
        let kept = dir.0.join("kept");
        fs::rename(&file, &kept).unwrap();
        fs::write(&file, b"torn").unwrap();
        fs::set_permissions(&file, fs::metadata(&kept).unwrap().permissions()).unwrap();
        assert!(receipt.restore(&dir.0).is_err());
        assert_eq!(entries(&dir.0), count + 1);
        fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&kept, &file).unwrap();
        assert!(receipt.restore(&dir.0).is_err());
        fs::remove_file(&file).unwrap();
        fs::rename(kept, file).unwrap();
    }
    receipt.restore(&dir.0).unwrap();
}

#[test]
fn missing_or_low_capacity_prevents_creating_any_staging_directory() {
    let (dir, path, digest) = closed();
    let receipt = prepare(&path, Mode::Primary, &digest).unwrap();
    assert!(available(&dir.0).unwrap() >= 2 * receipt.bytes);
    let count = entries(&dir.0);
    for probe in [Ok(2 * receipt.bytes - 1), Err(invalid("probe failed"))] {
        assert!(receipt
            .backup_with_probe(&path, Mode::Primary, |target| {
                assert_eq!(target, dir.0);
                probe
            })
            .is_err());
        assert_eq!(entries(&dir.0), count);
    }
}

#[test]
fn receipt_rejects_source_drift_even_if_revision_approval_still_matches() {
    let (dir, path, digest) = closed();
    let receipt = prepare(&path, Mode::Primary, &digest).unwrap();
    let count = entries(&dir.0);
    {
        let db = Database::open_backend(
            Box::new(SqliteTables::open_existing(&sqlite_dir(&path)).unwrap()),
            Some(path.clone()),
        )
        .unwrap();
        Memories::new(&db.store())
            .insert(&NewMemory::new("extra", "outside inventory", "now"))
            .unwrap();
    }
    assert!(prepare(&path, Mode::Primary, &digest).is_ok());
    assert!(receipt.backup(&path, Mode::Primary).is_err());
    assert_eq!(entries(&dir.0), count);
}

#[test]
fn late_destination_and_same_length_corruption_are_never_adopted() {
    let (dir, path, digest) = closed();
    let receipt = prepare(&path, Mode::Primary, &digest).unwrap();
    let stage = stage_in(&dir.0).unwrap();
    let dest = dir.0.join("appeared");
    fs::create_dir(&dest).unwrap();
    let inode = dest.metadata().unwrap().ino();
    assert!(publish(&stage, &dest).is_err());
    assert_eq!(dest.metadata().unwrap().ino(), inode);
    assert!(stage.is_dir());
    let backup = receipt.backup(&path, Mode::Primary).unwrap();
    let file = backup.join(FILE);
    let mut bytes = fs::read(&file).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::remove_file(&file).unwrap();
    write_new(&file, bytes.as_slice()).unwrap();
    let count = entries(&dir.0);
    assert!(receipt.restore(&dir.0).is_err());
    assert!(receipt.backup(&path, Mode::Primary).is_err());
    assert_eq!(entries(&dir.0), count);
    assert_eq!(fs::read(file).unwrap(), bytes);
}

#[test]
fn publishes_and_recovers_a_byte_identical_database_without_the_source() {
    let (dir, path, digest) = closed();
    let db_file = sqlite_dir(&path).join(FILE);
    let original = fs::read(&db_file).unwrap();
    let receipt = prepare(&path, Mode::Primary, &digest).unwrap();
    let backup = receipt.backup(&path, Mode::Primary).unwrap();
    assert_eq!(fs::metadata(&backup).unwrap().mode() & 0o777, 0o700);
    assert_eq!(
        fs::metadata(backup.join(FILE)).unwrap().mode() & 0o777,
        0o400
    );
    assert_ne!(
        fs::metadata(&db_file).unwrap().ino(),
        fs::metadata(backup.join(FILE)).unwrap().ino()
    );
    assert_eq!(fs::read(&db_file).unwrap(), original);
    assert_eq!(fs::read(backup.join(FILE)).unwrap(), original);
    fs::rename(sqlite_dir(&path), dir.0.join("unavailable")).unwrap();
    let restored = receipt.restore(&dir.0).unwrap();
    assert_eq!(fs::read(restored.join(FILE)).unwrap(), original);
    let db = open(&restored, None).unwrap();
    let store = db.store();
    let revisions = Revisions::new(&store);
    assert_eq!(revisions.list("d", 10).unwrap().len(), 2);
    assert_eq!(
        revisions.list("d", 10).unwrap()[1].metadata,
        r#" { "v":1.00 } "#
    );
    assert_eq!(revisions.list("note", 10).unwrap()[0].content, "private");
    assert!(!sqlite_dir(&path).exists());
    assert!(backup.join(FILE).exists());
}
