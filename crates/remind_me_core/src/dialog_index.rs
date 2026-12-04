//! Keeping the dialog keyword index in step with the dialog store (#1655, D212).
//!
//! The index ([`SqliteDialogIndex`]) is derived: a file beside the store,
//! filled after each append ([`after_append`]), caught up from the store on
//! node open ([`start_for`]) and rebuilt on request ([`reindex`] with `full`,
//! `rusty-remind-me dialogs reindex --full`). The store is only ever read
//! here. In [`Mode::Off`] nothing is indexed.

use crate::blobs::BlobStore;
use crate::db::dialogs::{dir_beside, DialogStore};
use crate::db::sqlite::{SqliteDialogIndex, SqliteDialogs, DIALOGS_FILE, DIALOG_INDEX_FILE};
use crate::db::{Result, Store, StoreError};
use crate::dialog_shadow::Mode;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// What one pass over the store did to the index.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reindexed {
    /// Rows in the dialog store.
    pub rows: u64,
    /// Rows added to the index by this pass.
    pub indexed: u64,
    /// Rows the index already held.
    pub already: u64,
    /// Rows whose body blob is missing or not UTF-8, by id: left out of the
    /// index. `dialogs check` reports the blob itself.
    pub unreadable: Vec<String>,
    /// Whether the pass rebuilt the file from nothing.
    pub rebuilt: bool,
}

static FAILURES: AtomicU64 = AtomicU64::new(0);

/// Index writes after an append that failed in this process. The next catch-up
/// repairs each one.
pub fn failures() -> u64 {
    FAILURES.load(Ordering::Relaxed)
}

/// The index file of the dialog store in `store_dir`.
pub fn index_file(store_dir: &Path) -> PathBuf {
    store_dir.join(DIALOG_INDEX_FILE)
}

/// Index `body`, just appended to the store in `store_dir` under `id`.
/// Best-effort: the store is the record, so a failure is logged and counted,
/// and the next catch-up indexes the row.
pub fn after_append(store_dir: &Path, id: &str, body: &str) {
    if let Err(e) =
        SqliteDialogIndex::open(&index_file(store_dir)).and_then(|mut i| i.add(id, body))
    {
        FAILURES.fetch_add(1, Ordering::Relaxed);
        eprintln!("rusty-remind-me: dialog index of {id} failed: {e}");
    }
}

/// Index every store row in `store_dir` the index lacks.
///
/// # Errors
///
/// [`StoreError`] if the store or index cannot be read or written.
pub fn catch_up(store_dir: &Path) -> Result<Reindexed> {
    let mut index = SqliteDialogIndex::open(&index_file(store_dir))?;
    fill(store_dir, &mut index)
}

/// Build the index for `store_dir` from nothing beside the live one, then put
/// it in its place and catch up with rows appended meanwhile.
///
/// # Errors
///
/// [`StoreError`] if the store cannot be read or the new file written or moved.
pub fn rebuild(store_dir: &Path) -> Result<Reindexed> {
    let live = index_file(store_dir);
    let partial = live.with_extension("sqlite3.partial");
    remove_with_sidecars(&partial)?;
    let mut report = {
        let mut index = SqliteDialogIndex::open(&partial)?;
        fill(store_dir, &mut index)?
    };
    // A leftover WAL beside the old file would be replayed into the new one.
    remove_sidecars(&live)?;
    std::fs::rename(&partial, &live).map_err(|e| io(&live, &e))?;
    let late = catch_up(store_dir)?;
    report.rows = late.rows;
    report.indexed += late.indexed;
    report.rebuilt = true;
    Ok(report)
}

/// Catch up (or, with `full`, rebuild) the index of the dialog store beside
/// `store`'s database. `None` when there is no dialog store.
///
/// # Errors
///
/// [`StoreError`] as [`catch_up`] and [`rebuild`].
pub fn reindex(store: &Store<'_>, full: bool) -> Result<Option<Reindexed>> {
    let Some(dir) = store_dir(store) else {
        return Ok(None);
    };
    let report = if full {
        rebuild(&dir)?
    } else {
        catch_up(&dir)?
    };
    Ok(Some(report))
}

/// Catch the index up once on a background thread and log one line. `None`
/// with no dialog store, in [`Mode::Off`], or if the thread cannot be spawned
/// (reported). Never blocks the caller.
pub fn start_for(store: &Store<'_>) -> Option<std::thread::JoinHandle<()>> {
    if crate::dialog_shadow::mode() == Mode::Off {
        return None;
    }
    let dir = store_dir(store)?;
    let spawned = std::thread::Builder::new()
        .name("dialog-index".to_string())
        .spawn(move || {
            let started = std::time::Instant::now();
            match catch_up(&dir) {
                Ok(r) => eprintln!(
                    "rusty-remind-me: dialog index {}: {} rows, {} indexed now, {} unreadable, \
                     in {} ms",
                    dir.display(),
                    r.rows,
                    r.indexed,
                    r.unreadable.len(),
                    started.elapsed().as_millis()
                ),
                Err(e) => eprintln!("rusty-remind-me: dialog index catch-up failed: {e}"),
            }
        });
    match spawned {
        Ok(handle) => Some(handle),
        Err(e) => {
            eprintln!("rusty-remind-me: dialog index catch-up not started: {e}");
            None
        }
    }
}

/// The dialog store directory beside `store`'s database, if its file exists.
fn store_dir(store: &Store<'_>) -> Option<PathBuf> {
    let dir = dir_beside(store.path()?)?;
    dir.join(DIALOGS_FILE).is_file().then_some(dir)
}

/// Add every row of the store in `store_dir` that `index` lacks, one body at
/// a time.
fn fill(store_dir: &Path, index: &mut SqliteDialogIndex) -> Result<Reindexed> {
    let dialogs = SqliteDialogs::open_read_only(&store_dir.join(DIALOGS_FILE))?;
    let blobs = BlobStore::new(store_dir.join("blobs"));
    let mut report = Reindexed::default();
    dialogs.scan(&mut |r| {
        report.rows += 1;
        if index.contains(&r.id)? {
            report.already += 1;
            return Ok(());
        }
        let bytes = blobs
            .get(&r.body_hash)
            .map_err(|e| io(&blobs.path(&r.body_hash), &e))?;
        let Some(body) = bytes.and_then(|b| String::from_utf8(b).ok()) else {
            report.unreadable.push(r.id);
            return Ok(());
        };
        index.add(&r.id, &body)?;
        report.indexed += 1;
        Ok(())
    })?;
    Ok(report)
}

fn io(path: &Path, e: &dyn std::fmt::Display) -> StoreError {
    StoreError::Engine(format!("dialog index: {}: {e}", path.display()))
}

/// SQLite's `-wal` and `-shm` files of `file`.
fn sidecars(file: &Path) -> [PathBuf; 2] {
    ["-wal", "-shm"].map(|suffix| {
        let mut name = file.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    })
}

fn remove_sidecars(file: &Path) -> Result<()> {
    for path in sidecars(file) {
        remove_if_present(&path)?;
    }
    Ok(())
}

fn remove_with_sidecars(file: &Path) -> Result<()> {
    remove_if_present(file)?;
    remove_sidecars(file)
}

fn remove_if_present(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io(path, &e)),
        _ => Ok(()),
    }
}
