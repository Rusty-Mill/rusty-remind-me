//! The dashboard's research distill control (Mill Board #1311): the local
//! model turns stored clipped pages into `research` memories, started from a
//! browser like the wiki compile ([`crate::AutoCompile`]).
//!
//! `POST /api/research/distill/auto` starts a run of 1 to [`MAX_LIMIT`]
//! pages on its own thread and returns at once; `GET` reports it. Manual
//! only: nothing starts a run on a schedule. The core run holds the model
//! slot the wiki compile uses, so the two never overlap on the model.

use crate::background::{Runs, Started, Status};
use remind_me_core::research_distill::DistillReport;
use remind_me_core::Database;
use serde::Serialize;
use std::sync::Arc;

pub use remind_me_core::research_distill::MAX_LIMIT;

/// Runs one distill of `limit` pages, or only lists them when `dry_run`.
/// The port the configured model sits behind, so tests need none.
pub type Distiller = dyn Fn(&Database, usize, bool) -> Result<DistillReport, String> + Send + Sync;

/// What a distill run was asked for.
#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq, Eq)]
pub struct DistillAsk {
    /// Pages the run was asked for; 0 before the first run.
    pub limit: usize,
    pub dry_run: bool,
}

/// The current or last distill, as `GET /api/research/distill/auto`
/// reports it.
pub type DistillStatus = Status<DistillAsk, DistillReport>;

/// Starts distills on their own thread and remembers the latest one.
pub struct AutoDistill {
    runs: Runs<DistillAsk, DistillReport>,
    distiller: Arc<Distiller>,
}

impl AutoDistill {
    pub fn new(distiller: Arc<Distiller>) -> Self {
        Self {
            runs: Runs::default(),
            distiller,
        }
    }

    /// The configured local model (`REMIND_ME_WIKI_LLM_*`).
    pub fn configured() -> Self {
        Self::new(Arc::new(
            remind_me_core::wiki_llm::distill_with_configured_model,
        ))
    }

    pub fn status(&self) -> DistillStatus {
        self.runs.status()
    }

    /// Start a run, or refuse because one is going.
    pub fn start(&self, db: Arc<Database>, asked: DistillAsk) -> Started<DistillStatus> {
        let distiller = Arc::clone(&self.distiller);
        self.runs
            .start(asked, move || distiller(&db, asked.limit, asked.dry_run))
    }
}
