//! Offline memory-database snapshots for #1909. Use only on a private,
//! quiescent copy; no writer may open it during preparation or publication.
//! No raw SQLite writes: the history port cannot update a revision in place.
//! Recovery publishes another independent memory store, never a live swap.
//! The append-only dialog store (and its blobs) is not part of this snapshot.

use super::{
    before_backup, check_backup_revisions, content_key, verify_inventory_rows, Mode, Report,
    Result, Space, StoreError,
};
use crate::db::{
    sqlite::{SqliteTables, FILE},
    store_kind::sqlite_dir,
};
use crate::dialog_backup::{flush_parent, io_error, rename_new, sync_dir};
use crate::Database;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use uuid::Uuid;

/// Retain independently of the snapshot. The state inside the package is
/// corroboration, not an authority to approve its own replacement.
#[derive(Serialize, Deserialize, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
pub(crate) struct Receipt {
    op: String,
    inventory_digest: String,
    database_digest: String,
    bytes: u64,
}

fn invalid(reason: &str) -> StoreError {
    StoreError::Invalid(format!("offline revision recovery: {reason}"))
}

fn require_dir(path: &Path) -> Result<()> {
    if !path.symlink_metadata().map_err(io_error(path))?.is_dir() {
        return Err(invalid("expected a real directory"));
    }
    Ok(())
}

fn regular(path: &Path) -> Result<fs::Metadata> {
    let m = path.symlink_metadata().map_err(io_error(path))?;
    if !m.is_file() || m.nlink() != 1 {
        return Err(invalid("expected a single-link regular file"));
    }
    Ok(m)
}

fn open(dir: &Path, path: Option<PathBuf>) -> Result<Database> {
    require_dir(dir)?;
    let file = dir.join(FILE);
    regular(&file)?;
    for suffix in ["-journal", "-wal", "-shm"] {
        if !matches!(dir.join(format!("{FILE}{suffix}")).symlink_metadata(), Err(e) if e.kind()==io::ErrorKind::NotFound)
        {
            return Err(invalid("cannot rule out SQLite sidecars"));
        }
    }
    Database::open_backend(Box::new(SqliteTables::open_existing_read_only(dir)?), path)
}

fn digest(file: &Path) -> Result<String> {
    sha256::try_digest(file).map_err(io_error(file))
}

// GNU stat's available blocks exclude reserved blocks. Probe the actual
// destination directory, not the cwd, and never go through a shell or PATH.
fn available(dir: &Path) -> Result<u64> {
    let out = Command::new("/usr/bin/stat")
        .env_clear()
        .args(["-f", "--format=%a:%S", "--"])
        .arg(dir)
        .output()
        .map_err(io_error(dir))?;
    if !out.status.success() {
        return Err(invalid("volume probe failed"));
    }
    let (blocks, size) = std::str::from_utf8(&out.stdout)
        .ok()
        .and_then(|s| s.trim().split_once(':'))
        .ok_or_else(|| invalid("invalid volume probe"))?;
    blocks
        .parse::<u64>()
        .ok()
        .zip(size.parse::<u64>().ok())
        .and_then(|(n, b)| n.checked_mul(b))
        .ok_or_else(|| invalid("invalid available bytes"))
}

fn source(path: &Path) -> Result<(Database, u64)> {
    let parent = path.parent().ok_or_else(|| invalid("missing parent"))?;
    require_dir(parent)?;
    let dir = sqlite_dir(path);
    let db = open(&dir, Some(path.to_owned()))?;
    let m = regular(&dir.join(FILE))?;
    if m.dev() != fs::metadata(parent).map_err(io_error(parent))?.dev() {
        return Err(invalid("source and backup must share a volume"));
    }
    Ok((db, m.len()))
}

fn new_package(db: &Database, mode: Mode, approved: &str, bytes: u64, free: u64) -> Result<Report> {
    let report = before_backup(
        &db.store(),
        mode,
        approved,
        Some(Space {
            database: bytes,
            backup: bytes,
            available: free,
        }),
    )?;
    let package_bytes = bytes
        .checked_add(report.inventory.len() as u64)
        .and_then(|n| n.checked_add(4096))
        .ok_or_else(|| invalid("package size overflow"))?;
    super::check_space(Some(Space {
        database: bytes,
        backup: package_bytes,
        available: free,
    }))?;
    Ok(report)
}

/// Prepare without writing. Pin the whole database as well as the approved
/// rows: a change outside the revision inventory must not silently follow it.
#[allow(dead_code)] // Not a public command.
pub(crate) fn prepare(path: &Path, mode: Mode, approved: &str) -> Result<Receipt> {
    let (db, bytes) = source(path)?;
    let parent = path.parent().ok_or_else(|| invalid("missing parent"))?;
    new_package(&db, mode, approved, bytes, available(parent)?)?;
    Ok(Receipt {
        op: Uuid::new_v4().to_string(),
        inventory_digest: approved.into(),
        database_digest: digest(&sqlite_dir(path).join(FILE))?,
        bytes,
    })
}

fn write_new(path: &Path, mut input: impl Read) -> Result<()> {
    let mut out = File::options()
        .write(true)
        .create_new(true)
        .mode(0o400)
        .open(path)
        .map_err(io_error(path))?;
    io::copy(&mut input, &mut out)
        .and_then(|_| out.set_permissions(fs::Permissions::from_mode(0o400)))
        .and_then(|_| out.sync_all())
        .map_err(io_error(path))
}

fn publish(stage: &Path, dest: &Path, expected_files: usize) -> Result<()> {
    // Enforce the same permissions and layout on first publication and retry.
    if !published(stage, expected_files)? {
        return Err(invalid("missing recovery stage"));
    }
    sync_dir(stage)?;
    rename_new(stage, dest)?;
    flush_parent(dest)
}

// A no-replace rename may have succeeded even if the parent flush failed.
// Never adopt partials. Only retry the flush after validating the result.
fn published(dest: &Path, expected_files: usize) -> Result<bool> {
    match dest.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Ok(m) if m.is_dir() && m.mode() & 0o7777 == 0o700 => {
            let entries = fs::read_dir(dest).map_err(io_error(dest))?;
            let mut count = 0;
            for entry in entries {
                let path = entry.map_err(io_error(dest))?.path();
                if regular(&path)?.mode() & 0o7777 != 0o400 {
                    return Err(invalid("unexpected recovery file permissions"));
                }
                count += 1;
            }
            if count != expected_files {
                return Err(invalid("unexpected recovery contents"));
            }
            Ok(true)
        }
        _ => Err(invalid("unexpected recovery destination")),
    }
}

fn stage_in(parent: &Path) -> Result<PathBuf> {
    let stage = parent.join(format!(".revstrip-{}.partial", Uuid::new_v4()));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&stage)
        .map_err(io_error(&stage))?;
    // Creation modes are filtered by umask. Repair only our fresh stage,
    // never an existing package or another process's permissions.
    fs::set_permissions(&stage, fs::Permissions::from_mode(0o700)).map_err(io_error(&stage))?;
    Ok(stage)
}

impl Receipt {
    fn package(&self, parent: &Path) -> Result<PathBuf> {
        require_dir(parent)?;
        if !Uuid::parse_str(&self.op).is_ok_and(|id| id.to_string() == self.op) {
            return Err(invalid("invalid operation id"));
        }
        Ok(parent.join(format!("pre-revstrip-{}", self.op)))
    }

    fn inventory(&self, dir: &Path) -> PathBuf {
        dir.join(format!("revstrip-{}.inventory", self.op))
    }
    fn state(&self, dir: &Path) -> PathBuf {
        dir.join(format!("revstrip-{}.state", self.op))
    }

    fn verify_database(&self, dir: &Path, inventory: &str) -> Result<()> {
        require_dir(dir)?;
        let file = dir.join(FILE);
        if regular(&file)?.len() != self.bytes || digest(&file)? != self.database_digest {
            return Err(invalid("database differs from receipt"));
        }
        let db = open(dir, None)?;
        verify_inventory_rows(&db.store(), inventory)?;
        Ok(())
    }

    fn verify_package(&self, dir: &Path) -> Result<String> {
        require_dir(dir)?;
        let state = self.state(dir);
        regular(&state)?;
        let saved: Self = serde_json::from_slice(&fs::read(&state).map_err(io_error(&state))?)
            .map_err(|_| invalid("unreadable state"))?;
        if &saved != self {
            return Err(invalid("foreign recovery state"));
        }
        let file = self.inventory(dir);
        regular(&file)?;
        let inventory = fs::read_to_string(&file).map_err(io_error(&file))?;
        if inventory.is_empty()
            || !inventory.ends_with('\n')
            || content_key(inventory.as_bytes()) != self.inventory_digest
        {
            return Err(invalid("inventory changed"));
        }
        self.verify_database(dir, &inventory)?;
        Ok(inventory)
    }

    #[allow(dead_code)] // Pending a separately approved caller.
    pub(crate) fn backup(&self, path: &Path, mode: Mode) -> Result<PathBuf> {
        self.backup_with_probe(path, mode, available)
    }

    fn backup_with_probe(
        &self,
        path: &Path,
        mode: Mode,
        probe: impl FnOnce(&Path) -> Result<u64>,
    ) -> Result<PathBuf> {
        let parent = path.parent().ok_or_else(|| invalid("missing parent"))?;
        let dest = self.package(parent)?;
        let (db, bytes) = source(path)?;
        let file = sqlite_dir(path).join(FILE);
        if bytes != self.bytes || digest(&file)? != self.database_digest {
            return Err(invalid("source changed"));
        }
        if published(&dest, 3)? {
            // Nothing to allocate. Still require primary and recheck the
            // approved source inventory inside check_backup_revisions.
            if mode != Mode::Primary {
                return Err(invalid("backup retry requires primary"));
            }
            self.verify_package(&dest)?;
            check_backup_revisions(&db.store(), &dest, &self.inventory_digest)?;
            flush_parent(&dest)?;
            return Ok(dest);
        }
        let report = new_package(&db, mode, &self.inventory_digest, bytes, probe(parent)?)?;
        let stage = stage_in(parent)?;
        write_new(
            &stage.join(FILE),
            File::open(&file).map_err(io_error(&file))?,
        )?;
        write_new(&self.inventory(&stage), report.inventory.as_bytes())?;
        let state = serde_json::to_vec(self).map_err(|_| invalid("cannot encode receipt"))?;
        write_new(&self.state(&stage), state.as_slice())?;
        self.verify_package(&stage)?;
        check_backup_revisions(&db.store(), &stage, &self.inventory_digest)?;
        if digest(&file)? != self.database_digest {
            return Err(invalid("source changed while copying"));
        }
        publish(&stage, &dest, 3)?;
        self.verify_package(&dest)?;
        Ok(dest)
    }

    /// Restore to a new isolated SQLite directory. No source database,
    /// dialog store, startup reconciliation or in-place replacement.
    #[allow(dead_code)] // Pending a separately approved caller.
    pub(crate) fn restore(&self, parent: &Path) -> Result<PathBuf> {
        let backup = self.package(parent)?;
        if !published(&backup, 3)? {
            return Err(invalid("no published backup"));
        }
        let inventory = self.verify_package(&backup)?;
        let dest = parent.join(format!("recovered-{}.sqlite", self.op));
        if published(&dest, 1)? {
            self.verify_database(&dest, &inventory)?;
            flush_parent(&dest)?;
            return Ok(dest);
        }
        super::check_space(Some(Space {
            database: self.bytes,
            backup: self.bytes,
            available: available(parent)?,
        }))?;
        let stage = stage_in(parent)?;
        let file = backup.join(FILE);
        write_new(
            &stage.join(FILE),
            File::open(&file).map_err(io_error(&file))?,
        )?;
        self.verify_database(&stage, &inventory)?;
        publish(&stage, &dest, 1)?;
        self.verify_database(&dest, &inventory)?;
        Ok(dest)
    }
}

#[cfg(test)]
mod tests;
