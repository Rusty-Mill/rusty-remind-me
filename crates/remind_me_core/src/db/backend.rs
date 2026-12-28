//! The backend a [`super::Store`] holds: every storage port in one handle,
//! plus the few operations that span them (ADR-0035, step 6).
//!
//! Each table group's port is declared beside its repository. [`Backend`]
//! is their supertrait, so a type that implements every port and the
//! whole-store operations here can back a running
//! [`super::Database`] ([`super::Database::open_backend`]). The engine is
//! the only backend so far (`db::engine`); R3 adds others to measure them
//! on the same suites.
//!
//! [`BackendLock`] is the backend behind its lock, shared by every thread
//! that uses it, with the transaction gate in front: while one thread holds
//! a transaction open, every other thread waits at [`BackendLock::lock`],
//! as a second SQLite writer waits for a write transaction.

use super::archives::ArchiveStore;
use super::curation::CurationStore;
use super::entities::EntityStore;
use super::feedback::FeedbackStore;
use super::history::HistoryStore;
use super::imports::ImportStore;
use super::links::LinkStore;
use super::memories::MemoryStore;
use super::outbox::OutboxStore;
use super::promotions::PromotionStore;
use super::references::ReferenceStore;
use super::related::RelatedStore;
use super::reminders::ReminderStore;
use super::saved_searches::SavedSearchStore;
use super::sessions::SessionStore;
use super::stats::{SnapshotStore, StatsStore};
use super::sync_state::SyncStateStore;
use super::transfer::TransferStore;
use super::vectors::VectorStore;
use super::wiki::WikiStore;
use super::{Result, StoreError};
use parking_lot::{Condvar, MappedMutexGuard, Mutex, MutexGuard};
use std::any::Any;
use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::thread::ThreadId;

/// A whole store: every table group's port, and what spans them.
///
/// `Any` lets engine-only code (the engine's own tests and copy) find the
/// engine behind a handle and refuse plainly on any other backend.
pub trait Backend:
    ArchiveStore
    + CurationStore
    + EntityStore
    + FeedbackStore
    + HistoryStore
    + ImportStore
    + LinkStore
    + MemoryStore
    + OutboxStore
    + PromotionStore
    + ReferenceStore
    + RelatedStore
    + ReminderStore
    + SavedSearchStore
    + SessionStore
    + StatsStore
    + SnapshotStore
    + SyncStateStore
    + TransferStore
    + VectorStore
    + WikiStore
    + Send
    + Any
{
    /// Open a transaction for the calling thread. Its writes are readable
    /// at once, by this thread, and land together at
    /// [`Self::commit_transaction`] or not at all. Transactions do not
    /// nest; [`Transaction::begin`] refuses a nested one before it gets
    /// here.
    ///
    /// # Errors
    ///
    /// The backend's error if it refuses writes or one is already open.
    fn begin_transaction(&mut self) -> Result<()>;

    /// Make every write of the open transaction durable, as one.
    ///
    /// **When it fails**, the backend must leave one of these states, and
    /// nothing else, before it returns:
    ///
    /// 1. rolled back: none of the transaction's writes is visible;
    /// 2. committed: all of them are visible and will survive a reopen,
    ///    and only housekeeping after the commit point failed;
    /// 3. still open ([`TransactionState::Open`]): the caller then calls
    ///    [`Self::rollback_transaction`];
    /// 4. indeterminate or unsettled ([`TransactionState::NeedsRecovery`]):
    ///    the outcome is not known, or cleanup failed; reopening the
    ///    backend settles the transaction whole one way or the other, and
    ///    the evidence it needs (logs, journals) is left in place.
    ///
    /// The wrapper does not take an error to mean the transaction closed.
    /// It holds the gate, rolls back in state 3, and lets other threads in
    /// only once [`Self::transaction_state`] is
    /// [`TransactionState::Closed`]. Anything else fails the
    /// [`BackendLock`] closed: every later read and write, on every thread,
    /// is refused until the database is reopened. So other threads see the
    /// whole batch or none of it, never unsettled state.
    ///
    /// # Errors
    ///
    /// The backend's error if none is open, a write in it failed, or it
    /// cannot be made durable.
    fn commit_transaction(&mut self) -> Result<()>;

    /// Where this backend's transaction stands.
    fn transaction_state(&self) -> TransactionState;

    /// Put back everything the open transaction wrote.
    ///
    /// # Errors
    ///
    /// The backend's error if none is open or the rollback fails. A failed
    /// rollback must leave [`TransactionState::NeedsRecovery`] (or still
    /// [`TransactionState::Open`]), never `Closed` over half-restored rows.
    fn rollback_transaction(&mut self) -> Result<()>;

    /// Rebuild every derived index (full-text, tags) from the stored rows.
    /// Always safe: nothing derived is a source of truth.
    ///
    /// # Errors
    ///
    /// The backend's error if a row cannot be read or an index written.
    fn rebuild_indexes(&mut self) -> Result<()>;

    /// Reclaim space wherever there is enough to be worth it. How many
    /// tables (or files) were compacted; `0` when there was nothing to do.
    ///
    /// # Errors
    ///
    /// The backend's error; a failure must leave the store readable.
    fn compact(&mut self) -> Result<usize>;

    /// Write a copy of the whole store to `dest`, which must not exist yet,
    /// in a form this backend opens as it would after a clean shutdown.
    ///
    /// # Errors
    ///
    /// The backend's error naming what could not be copied.
    fn backup_to(&self, dest: &Path) -> Result<()>;

    /// The extension of a backup directory this backend writes, so a
    /// listing and a restore tell the stores apart: `engine` or `sqlite`.
    fn backup_extension(&self) -> &'static str {
        "engine"
    }

    /// What the refinement flag reads (D104), in one call:
    /// - `settled_captures`: how many distinct `capture_id`s
    ///   [`CurationStore::undecomposed`] lists rows for (sessions, not rows);
    /// - `last_capture_at`: as [`CurationStore::capture_activity`] gives it;
    /// - `last_run`: the newest live memory of `run_category` by
    ///   `(created_at, id)`, sensitive or not, as `(id, created_at)`.
    ///
    /// The default composes those existing reads
    /// ([`super::curation::observe_by_parts`]), so any backend has it; the
    /// engine and SQLite override it with one pass and narrow reads.
    ///
    /// # Errors
    ///
    /// The backend's error from any of those reads.
    fn refine_observation(
        &self,
        settled_before: Option<&str>,
        run_category: &str,
    ) -> Result<super::curation::RefineObservation> {
        super::curation::observe_by_parts(self, settled_before, run_category)
    }

    /// Whether this backend refuses every write (read-only node mode,
    /// [`super::node_mode`]). Fixed for the backend's life.
    fn read_only(&self) -> bool {
        false
    }

    /// This backend's raw rows, for `crate::testing`'s helpers (D42).
    /// `None`, the default, makes those helpers refuse.
    #[doc(hidden)]
    fn test_rows(&mut self) -> Option<&mut dyn crate::testing::TestRows> {
        None
    }
}

/// Where a backend's transaction stands ([`Backend::transaction_state`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransactionState {
    /// None open, and every earlier one settled: safe for any thread.
    Closed,
    /// One is open.
    Open,
    /// An earlier one did not settle (an indeterminate commit, a failed
    /// rollback): only reopening the backend makes it safe to read again.
    NeedsRecovery,
}

/// The backend shared by the database, its stores, and the background
/// threads that work beside it.
pub type BackendHandle = Arc<BackendLock>;

/// The backend, locked for one call. Derefs to `dyn Backend`, so a port
/// method is called on it directly.
pub type BackendGuard<'a> = MappedMutexGuard<'a, dyn Backend>;

/// The backend behind its lock, and the transaction gate in front of it.
///
/// While one thread holds a transaction open, every other thread's
/// [`Self::lock`] waits until it is committed or rolled back: its reads
/// and writes then see the transaction whole or not at all. The
/// transaction's own thread passes straight through.
///
/// A transaction that does not settle cleanly fails the lock closed (see
/// [`Backend::commit_transaction`]): from then on [`Self::lock`] refuses
/// every caller until the database is reopened.
pub struct BackendLock {
    backend: Mutex<Box<dyn Backend>>,
    gate: Mutex<Gate>,
    /// Signalled when a transaction closes.
    closed: Condvar,
    /// [`Backend::read_only`], read once so callers need not take the lock.
    read_only: bool,
}

/// Who holds the transaction gate, and whether the lock has failed closed.
#[derive(Default)]
struct Gate {
    owner: Option<ThreadId>,
    /// Why the backend needs recovery, once a transaction failed to settle.
    failed: Option<String>,
}

impl BackendLock {
    pub fn new(backend: Box<dyn Backend>) -> Self {
        Self {
            read_only: backend.read_only(),
            backend: Mutex::new(backend),
            gate: Mutex::new(Gate::default()),
            closed: Condvar::new(),
        }
    }

    /// Whether the backend refuses every write (read-only node mode).
    pub fn read_only(&self) -> bool {
        self.read_only
    }

    /// The backend, once no other thread holds a transaction open.
    ///
    /// # Errors
    ///
    /// [`StoreError::Engine`] once the lock has failed closed: an earlier
    /// transaction did not settle, and only reopening the database makes
    /// the store safe to read or write again.
    pub fn lock(&self) -> Result<BackendGuard<'_>> {
        let mut gate = self.gate.lock();
        self.wait_for_gate(&mut gate);
        if let Some(why) = &gate.failed {
            return Err(needs_recovery(why));
        }
        // Taken while still holding the gate, so no transaction can open
        // between the check and the lock.
        let guard = self.backend_guard();
        // A write can leave the backend unsettled before any commit: an
        // indeterminate commit of its own outside a transaction, or a
        // transaction SQLite ended underneath its owner. Fail closed then,
        // for the owner too, so nothing reads or writes past the loss.
        // Commit, rollback and drop settle through `backend_guard`.
        if guard.transaction_state() == TransactionState::NeedsRecovery {
            let why = match gate.owner {
                None => "a write outside a transaction did not settle",
                Some(_) => "the open transaction was lost",
            }
            .to_string();
            let refused = needs_recovery(&why);
            gate.failed = Some(why);
            return Err(refused);
        }
        Ok(guard)
    }

    /// The backend, without the gate checks: only for a thread that holds
    /// the gate.
    fn backend_guard(&self) -> BackendGuard<'_> {
        MutexGuard::map(self.backend.lock(), |b| &mut **b)
    }

    /// Wait until no thread but the caller holds the gate.
    fn wait_for_gate(&self, gate: &mut MutexGuard<'_, Gate>) {
        let me = std::thread::current().id();
        while gate.owner.is_some_and(|o| o != me) {
            self.closed.wait(gate);
        }
    }

    /// Whether the calling thread holds the gate: has a transaction open.
    pub(crate) fn held_here(&self) -> bool {
        self.gate.lock().owner == Some(std::thread::current().id())
    }

    /// Claim the gate for the calling thread. A thread that already holds
    /// it is refused, and keeps it: transactions do not nest, and a nested
    /// begin must not touch the outer transaction's ownership.
    fn claim(&self) -> Result<()> {
        let me = std::thread::current().id();
        let mut gate = self.gate.lock();
        if gate.owner == Some(me) {
            return Err(StoreError::Invalid(
                "a transaction is already open on this thread; transactions do not nest"
                    .to_string(),
            ));
        }
        self.wait_for_gate(&mut gate);
        if let Some(why) = &gate.failed {
            return Err(needs_recovery(why));
        }
        gate.owner = Some(me);
        Ok(())
    }

    /// Hold the gate for reads that must see one state of the store: other
    /// threads on this backend (a background writer from a
    /// [`crate::db::SecondarySource`]) wait at their next call until the
    /// hold drops. No SQL transaction is opened, so this works on a
    /// read-only node. Refused when this thread already holds the gate.
    pub(crate) fn hold(&self) -> Result<Hold<'_>> {
        self.claim()?;
        Ok(Hold { backend: self })
    }

    /// Release the gate and wake every waiting thread. `failed` fails the
    /// lock closed first, so no waiting thread reads unsettled state.
    fn release(&self, failed: Option<String>) {
        let mut gate = self.gate.lock();
        if failed.is_some() {
            gate.failed = failed;
        }
        gate.owner = None;
        drop(gate);
        self.closed.notify_all();
    }
}

/// The refusal a failed-closed lock gives every caller.
fn needs_recovery(why: &str) -> StoreError {
    StoreError::Engine(format!(
        "a transaction did not settle ({why}); the store refuses reads and writes until it is \
         reopened, which recovers it"
    ))
}

/// Bring the backend to [`TransactionState::Closed`] after a commit or a
/// rollback whose error, if any, is `failure`: roll back a transaction
/// still open, then check. `None` when it is safe to let other threads in;
/// otherwise why it is not.
fn settle(backend: &mut dyn Backend, failure: Option<String>) -> Option<String> {
    let mut why = failure;
    if backend.transaction_state() == TransactionState::Open {
        if let Err(e) = backend.rollback_transaction() {
            why = Some(format!("rolling back failed: {e}"));
        }
    }
    match backend.transaction_state() {
        TransactionState::Closed => None,
        TransactionState::Open => Some(why.unwrap_or_else(|| "it is still open".to_string())),
        TransactionState::NeedsRecovery => {
            Some(why.unwrap_or_else(|| "the backend needs recovery".to_string()))
        }
    }
}

impl fmt::Debug for BackendLock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BackendLock").finish_non_exhaustive()
    }
}

/// The gate held for a consistent read ([`BackendLock::hold`]); released on
/// drop.
pub(crate) struct Hold<'t> {
    backend: &'t BackendLock,
}

impl Drop for Hold<'_> {
    fn drop(&mut self) {
        self.backend.release(None);
    }
}

/// An open transaction on a shared backend: committed by
/// [`Transaction::commit`], rolled back when dropped uncommitted (an error
/// or a panic in the work it wraps). While it is open, every other thread
/// waits at the backend's lock.
pub(crate) struct Transaction<'t> {
    backend: &'t BackendLock,
    open: bool,
}

impl<'t> Transaction<'t> {
    pub(crate) fn begin(backend: &'t BackendLock) -> Result<Self> {
        backend.claim()?;
        let mut guard = backend.backend_guard();
        // A write outside any transaction may have left the backend
        // unsettled; `claim` sees only the gate, so check the backend too.
        if guard.transaction_state() == TransactionState::NeedsRecovery {
            drop(guard);
            let why = "a write outside a transaction did not settle".to_string();
            let refused = needs_recovery(&why);
            backend.release(Some(why));
            return Err(refused);
        }
        let begun = guard.begin_transaction();
        drop(guard);
        if let Err(e) = begun {
            backend.release(None);
            return Err(e);
        }
        Ok(Self {
            backend,
            open: true,
        })
    }

    /// Commit, then let other threads in. A failed commit that leaves the
    /// transaction open is rolled back first, and one that leaves it
    /// unsettled fails the lock closed (see [`Backend::commit_transaction`]),
    /// so the gate never opens on a half-settled batch. A commit that
    /// reports success but leaves the backend unsettled is an error too.
    pub(crate) fn commit(mut self) -> Result<()> {
        self.open = false;
        let (committed, failed) = {
            let mut backend = self.backend.backend_guard();
            let committed = backend.commit_transaction();
            let failed = settle(
                &mut *backend,
                committed.as_ref().err().map(ToString::to_string),
            );
            (committed, failed)
        };
        let unsettled = failed.as_deref().map(needs_recovery);
        self.backend.release(failed);
        committed.and(unsettled.map_or(Ok(()), Err))
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        if !self.open {
            return;
        }
        let failed = {
            let mut backend = self.backend.backend_guard();
            let rolled_back = backend.rollback_transaction();
            settle(&mut *backend, rolled_back.err().map(|e| e.to_string()))
        };
        if let Some(why) = &failed {
            // Nothing to return it to: the lock now refuses every caller,
            // and reopening the database finishes the rollback.
            eprintln!("store: a transaction did not roll back cleanly: {why}");
        }
        self.backend.release(failed);
    }
}
