//! One long local-model run at a time, started from the dashboard.
//!
//! This server answers one connection at a time with a ten-second write
//! deadline, so a run that takes minutes cannot live inside a request. A
//! start spawns the run on its own thread and answers at once; `GET` reports
//! whether it is still running and, once it is not, what it did. Both the
//! wiki compile ([`crate::AutoCompile`]) and the research distill
//! ([`crate::AutoDistill`]) run this way.

use serde::Serialize;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

/// The current or last run: what it was asked (`A`, flattened into the
/// JSON) and, once finished, its report (`R`) or why it could not run.
#[derive(Debug, Clone, Default, Serialize, PartialEq, Eq)]
pub struct Status<A, R> {
    pub running: bool,
    /// What the run was asked to do; the default before the first run.
    #[serde(flatten)]
    pub asked: A,
    /// Unix milliseconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_ms: Option<u64>,
    /// What the last finished run did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<R>,
    /// Why the last finished run could not run at all (no model configured,
    /// a store error, a panic).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// What a start request did, with the status of the run it concerns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Started<S> {
    /// A new run, just started.
    Now(S),
    /// Refused: this run was already going.
    Busy(S),
}

/// Starts runs on their own thread and remembers the latest one.
pub struct Runs<A, R> {
    status: Arc<Mutex<Status<A, R>>>,
}

impl<A, R> Default for Runs<A, R>
where
    A: Default,
{
    fn default() -> Self {
        Self {
            status: Arc::new(Mutex::new(Status {
                running: false,
                asked: A::default(),
                started_ms: None,
                finished_ms: None,
                report: None,
                error: None,
            })),
        }
    }
}

impl<A, R> Runs<A, R>
where
    A: Clone + Send + 'static,
    R: Clone + Send + 'static,
{
    pub fn status(&self) -> Status<A, R> {
        lock(&self.status).clone()
    }

    /// Run `job` on its own thread, asked `asked`, or refuse because a run
    /// is going. The job runs as this thread's caller
    /// ([`remind_me_core::sync::CallContext`]), so its writes are stamped
    /// with the requester's client. A panic in `job` is reported as an
    /// error, never left looking like a run in progress.
    pub fn start<F>(&self, asked: A, job: F) -> Started<Status<A, R>>
    where
        F: FnOnce() -> Result<R, String> + Send + 'static,
    {
        let started = {
            let mut status = lock(&self.status);
            if status.running {
                return Started::Busy(status.clone());
            }
            *status = Status {
                running: true,
                asked,
                started_ms: Some(now_ms()),
                finished_ms: None,
                report: None,
                error: None,
            };
            status.clone()
        };
        let shared = Arc::clone(&self.status);
        // The worker writes as the request's caller, not as the server.
        let caller = remind_me_core::sync::CallContext::capture();
        std::thread::spawn(move || {
            let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| caller.run(job)))
                .unwrap_or_else(|_| Err("the run panicked; see the server log".to_string()));
            let mut status = lock(&shared);
            status.running = false;
            status.finished_ms = Some(now_ms());
            match outcome {
                Ok(report) => status.report = Some(report),
                Err(why) => status.error = Some(why),
            }
        });
        Started::Now(started)
    }
}

/// The status, even if a run's thread panicked while holding it: the last
/// value written is still the best answer there is.
fn lock<T>(status: &Mutex<T>) -> MutexGuard<'_, T> {
    status
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
