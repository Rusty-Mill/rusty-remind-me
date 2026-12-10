//! Keeping the dialog keyword index in step with the dialog store (#1655, D212).
//!
//! The index ([`SqliteDialogIndex`]) is derived: a file beside the store,
//! filled after each append ([`after_append`]), caught up from the store on
//! node open ([`start_for`]) and rebuilt on request ([`reindex`] with `full`,
//! `rusty-remind-me dialogs reindex --full`). The store is only ever read
//! here. In [`Mode::Off`] nothing is indexed.

use crate::blobs::{content_key, BlobStore};
use crate::db::dialogs::{dir_beside, DialogStore};
use crate::db::sqlite::{
    dialog_index_lock, open_dialog_index_lock, Opened, SqliteDialogIndex, SqliteDialogs,
    DIALOGS_FILE, DIALOG_INDEX_FILE,
};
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
    /// Rows whose body blob is missing, does not match the row's hash and
    /// size, or is not UTF-8, by id: left out of the index, so a later pass
    /// indexes the repaired body. `dialogs check` reports the blob itself.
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

/// The lock file beside the index in `store_dir`: every index connection holds
/// it shared, and only recovery from damage takes it exclusive.
pub fn lock_file(store_dir: &Path) -> PathBuf {
    dialog_index_lock(&index_file(store_dir))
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

/// Rebuild the index for `store_dir` from nothing, in place and in one
/// transaction (readers keep the old index until it commits), then catch up
/// with rows appended meanwhile. The file is never swapped under another
/// connection.
///
/// Only a file SQLite reports damaged (it does not open as a database, or
/// fails the integrity check after a failed refill) is deleted and made
/// again, and only while no other connection uses it: the index holds
/// nothing the store lacks. A busy, locked or I/O failure, or a check that
/// cannot run, leaves the file and its sidecars as they are.
///
/// # Errors
///
/// [`StoreError`] if the store cannot be read or the index written, and
/// [`StoreError::Invalid`] when the index is damaged but in use, so it needs
/// recovering offline.
pub fn rebuild(store_dir: &Path) -> Result<Reindexed> {
    let file = index_file(store_dir);
    let mut index = match SqliteDialogIndex::open_checked(&file)? {
        Opened::Sound(index) => index,
        Opened::Damaged(why) => recreate(&file, &why)?,
    };
    let mut report = match index.replace_all(|index| fill(store_dir, index)) {
        Ok(report) => report,
        Err(e) if !damaged(index.is_intact()) => return Err(e),
        Err(e) => {
            drop(index);
            index = recreate(&file, &e)?;
            index.replace_all(|index| fill(store_dir, index))?
        }
    };
    let late = fill(store_dir, &mut index)?;
    report.rows = late.rows;
    report.indexed += late.indexed;
    // The catch-up rereads every row still missing from the index, so its
    // list is the final one: a body repaired meanwhile is gone from it, one
    // damaged meanwhile is in it.
    report.unreadable = late.unreadable;
    report.rebuilt = true;
    Ok(report)
}

/// Whether an integrity check is positive evidence of damage: a check that
/// could not run proves nothing.
fn damaged(check: Result<bool>) -> bool {
    matches!(check, Ok(false))
}

/// Delete the damaged index `file` and open an empty one in its place, once
/// no other connection holds it and it is still damaged: `why` may be stale,
/// since another repair can have replaced the file meanwhile, so the decision
/// to delete rests only on evidence taken under the exclusive lock.
fn recreate(file: &Path, why: &StoreError) -> Result<SqliteDialogIndex> {
    let lock = open_dialog_index_lock(file)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => {
            return Err(StoreError::Invalid(format!(
                "dialog index {} is damaged ({why}) and in use by another connection: \
                 stop every rusty-remind-me process using it, then run \
                 `rusty-remind-me dialogs reindex --full` offline",
                file.display()
            )))
        }
        Err(std::fs::TryLockError::Error(e)) => return Err(io(&dialog_index_lock(file), &e)),
    }
    if SqliteDialogIndex::is_damaged(file)? {
        remove_with_sidecars(file)?;
    }
    drop(lock);
    SqliteDialogIndex::open(file)
}

/// Catch up (or, with `full`, rebuild) the index of the dialog store beside
/// `store`'s database. `None` when there is no dialog store.
///
/// # Errors
///
/// [`StoreError`] as [`catch_up`] and [`rebuild`].
pub fn reindex(store: &Store<'_>, full: bool) -> Result<Option<Reindexed>> {
    if store.is_read_only() {
        return Err(crate::db::node_mode::refusal());
    }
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
    if store.is_read_only() {
        return None;
    }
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

/// Whether ranked search takes dialogs from this index rather than from
/// `memories`: in [`Mode::Primary`], for a database with a file (D81, D212).
pub fn ranks_dialogs(store: &Store<'_>) -> bool {
    crate::dialog_shadow::mode() == Mode::Primary && store.path().is_some()
}

/// The best `limit` dialogs for `query`, from the index of the dialog store
/// beside `store`'s database, each as its live `memories` row with the index's
/// bm25 (lower is better). `memories` decides visibility (D175): a hit with no
/// live dialog row there, a summary half filed as a dialog (it stays a
/// `memories` hit), or one `admit` refuses, is left out, so a store-only
/// row is never shown (D213). No dialog store means no hits.
///
/// # Errors
///
/// [`StoreError::Invalid`] when the store exists but its index does not
/// (`dialogs reindex` builds it): never a silent fall back to `memories`.
/// [`StoreError`] if either store cannot be read.
pub fn ranked_hits(
    store: &Store<'_>,
    query: &str,
    limit: usize,
    admit: &dyn Fn(&crate::models::Memory) -> bool,
) -> Result<Vec<(crate::models::Memory, f64)>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let Some(index) = open_for_search(store)? else {
        return Ok(Vec::new());
    };
    ranked_in(&index, store, query, limit, admit)
}

/// The ids of every indexed dialog matching `query`, best first (bm25,
/// then id): what a paged search counts and pages over. Ids only; whether
/// `memories` shows each one is the caller's to decide. No dialog store
/// means no ids.
///
/// # Errors
///
/// As [`ranked_hits`].
pub fn matching_ids(store: &Store<'_>, query: &str) -> Result<Vec<String>> {
    let Some(index) = open_for_search(store)? else {
        return Ok(Vec::new());
    };
    // No query matches more rows than the index holds.
    let rows = usize::try_from(index.count()?).unwrap_or(usize::MAX);
    Ok(index
        .search(query, rows)?
        .into_iter()
        .map(|hit| hit.id)
        .collect())
}

/// The index beside `store`'s database, or `None` with no dialog store.
fn open_for_search(store: &Store<'_>) -> Result<Option<SqliteDialogIndex>> {
    let Some(dir) = store_dir(store) else {
        return Ok(None);
    };
    let file = index_file(&dir);
    if !file.is_file() {
        return Err(StoreError::Invalid(format!(
            "no dialog index at {}: run `rusty-remind-me dialogs reindex`",
            file.display()
        )));
    }
    SqliteDialogIndex::open(&file).map(Some)
}

/// The index of the dialog store beside `store`'s database, opened read only
/// and never created ([`SqliteDialogIndex::open_built`]), for a check.
///
/// # Errors
///
/// [`StoreError::Invalid`] when there is no dialog store, no index file, or
/// the file is not a built index; [`StoreError`] if it cannot be opened.
pub fn open_built(store: &Store<'_>) -> Result<SqliteDialogIndex> {
    let dir = store_dir(store).ok_or_else(|| {
        StoreError::Invalid("there is no dialog store beside the database".into())
    })?;
    let file = index_file(&dir);
    if !file.is_file() {
        return Err(StoreError::Invalid(format!(
            "no dialog index at {}: run `rusty-remind-me dialogs reindex`",
            file.display()
        )));
    }
    SqliteDialogIndex::open_built(&file)
}

/// [`ranked_hits`] on an index already open.
///
/// # Errors
///
/// [`StoreError`] if the index or `memories` cannot be read.
pub fn ranked_in(
    index: &SqliteDialogIndex,
    store: &Store<'_>,
    query: &str,
    limit: usize,
    admit: &dyn Fn(&crate::models::Memory) -> bool,
) -> Result<Vec<(crate::models::Memory, f64)>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let memories = crate::db::memories::Memories::new(store);
    // Room for hits `memories` hides; widened until `limit` are admitted or
    // the matches run out, so hidden rows never crowd out visible ones.
    let mut fetch = limit.saturating_mul(4).max(1);
    loop {
        let candidates = index.search(query, fetch)?;
        let exhausted = candidates.len() < fetch;
        let mut hits = Vec::with_capacity(limit);
        for hit in candidates {
            let Some(memory) = memories.get_live(&hit.id)? else {
                continue;
            };
            let visible = memory.superseded_by.is_none()
                && crate::dialog::is_store_dialog(&memory)
                && admit(&memory);
            if visible {
                hits.push((memory, hit.rank));
            }
            if hits.len() == limit {
                return Ok(hits);
            }
        }
        if exhausted || fetch == usize::MAX {
            return Ok(hits);
        }
        fetch = fetch.saturating_mul(4);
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
            .map_err(|e| io(&blobs.path(&r.body_hash), &e))?
            // Only the body the row records: a damaged blob is never indexed.
            .filter(|b| b.len() as u64 == r.body_bytes && content_key(b) == r.body_hash);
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

fn remove_with_sidecars(file: &Path) -> Result<()> {
    remove_if_present(file)?;
    for path in sidecars(file) {
        remove_if_present(&path)?;
    }
    Ok(())
}

fn remove_if_present(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io(path, &e)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rrm_recreate_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        index_file(&dir)
    }

    #[test]
    fn a_repair_on_stale_evidence_keeps_the_sound_replacement() {
        let file = scratch("stale");
        SqliteDialogIndex::open(&file)
            .unwrap()
            .add("mem_kept", "omicron")
            .unwrap();
        // The damage another repair already fixed.
        let stale = StoreError::Engine("sqlite: file is not a database".into());
        let index = recreate(&file, &stale).unwrap();
        assert!(index.contains("mem_kept").unwrap());
    }

    #[test]
    fn a_repair_of_a_file_still_damaged_replaces_it() {
        let file = scratch("still");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"not an index").unwrap();
        let why = StoreError::Engine("sqlite: file is not a database".into());
        let index = recreate(&file, &why).unwrap();
        assert_eq!(index.count().unwrap(), 0);
    }

    #[test]
    fn only_a_failed_check_is_evidence_of_damage() {
        assert!(damaged(Ok(false)));
        assert!(!damaged(Ok(true)));
        let busy = StoreError::Engine("sqlite: database is locked".into());
        assert!(
            !damaged(Err(busy)),
            "a check that could not run proves nothing"
        );
    }
}
