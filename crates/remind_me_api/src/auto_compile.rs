//! The dashboard's "run with the local model" control: the automatic wiki
//! compile (`remind_me_core::wiki_compile`, card #747) started from a browser.
//!
//! `POST /api/wiki/compile/auto` starts one on its own thread and returns at
//! once; `GET` on the same path reports whether it is still running and, once
//! it is not, what it did (see [`crate::background`]). The run takes its own
//! short store handles (the core loop never holds one while the model
//! writes), so the dashboard keeps working meanwhile.
//!
//! One run at a time, per server: a second start while one runs is refused
//! here. The core loop's own claim on the wiki root still stops a run started
//! elsewhere (the CLI, an MCP call) from overlapping it.

use crate::background::{Runs, Started, Status};
use remind_me_core::wiki_compile::{AutoOptions, AutoReport};
use remind_me_core::wiki_fs::Wiki;
use remind_me_core::Database;
use serde::Serialize;
use std::sync::Arc;

/// Runs one automatic compile. The port the configured model sits behind, so
/// tests can drive the endpoint without one.
pub type Compiler =
    dyn Fn(&Wiki, &Database, &AutoOptions) -> Result<AutoReport, String> + Send + Sync;

/// Batches one start may ask for, at most.
pub const MAX_BATCHES: usize = 20;

/// What a compile run was asked for.
#[derive(Debug, Clone, Copy, Default, Serialize, PartialEq, Eq)]
pub struct CompileAsk {
    /// Batches the run was asked for; 0 before the first run.
    pub max_batches: usize,
}

/// The current or last compile, as `GET /api/wiki/compile/auto` reports it.
/// A run that stopped on a failed batch has a `report` with `stopped` set,
/// not an `error`.
pub type RunStatus = Status<CompileAsk, AutoReport>;

/// Starts compiles on their own thread and remembers the latest one.
pub struct AutoCompile {
    runs: Runs<CompileAsk, AutoReport>,
    compiler: Arc<Compiler>,
}

impl AutoCompile {
    pub fn new(compiler: Arc<Compiler>) -> Self {
        Self {
            runs: Runs::default(),
            compiler,
        }
    }

    /// The configured local model (`REMIND_ME_WIKI_LLM_URL` and `_MODEL`).
    pub fn configured() -> Self {
        Self::new(Arc::new(
            remind_me_core::wiki_llm::compile_with_configured_model,
        ))
    }

    pub fn status(&self) -> RunStatus {
        self.runs.status()
    }

    /// Start a run of `options.max_batches` batches, or refuse because one
    /// is running.
    pub fn start(&self, db: Arc<Database>, wiki: Wiki, options: AutoOptions) -> Started<RunStatus> {
        let asked = CompileAsk {
            max_batches: options.max_batches,
        };
        let compiler = Arc::clone(&self.compiler);
        self.runs
            .start(asked, move || compiler(&wiki, &db, &options))
    }
}
