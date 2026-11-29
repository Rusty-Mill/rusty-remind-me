//! `rusty-remind-me daemon`, and the client side of every other subcommand
//! when `REMIND_ME_DAEMON` is on (ADR-0023 §2).
//!
//! Every client falls back to opening the store in its own process, exactly
//! as before the daemon, whenever it cannot use one: none will start, a
//! different build is running, or this client's settings differ from the
//! daemon's. The fallback is announced on stderr, never silent.

use remind_me_api::ApiServer;
use remind_me_core::daemon::client::{self, ConnectError, DaemonConnection};
use remind_me_core::daemon::endpoint::Endpoint;
use remind_me_core::daemon::ops::{self, Op, OpReply};
use remind_me_core::daemon::server::{Daemon, Service, Start};
use remind_me_core::daemon::settings::{self, Fingerprint};
use remind_me_core::daemon::wire::Mode;
use remind_me_core::wiki_fs::Wiki;
use remind_me_core::Database;
use remind_me_mcp::daemon_proxy::DaemonProxy;
use remind_me_mcp::{Handler, McpServer};
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::error::Error;
use std::io;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// The dashboard API's own per-connection timeout.
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
/// Includes draining sessions, joining background workers and releasing storage.
const STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// What the daemon does with each request: the MCP server, the store
/// operations and the dashboard API, all over one database.
struct StoreService {
    db: Arc<Database>,
    mcp: McpServer,
    api: ApiServer,
}

impl Service for StoreService {
    fn mcp(&self, line: &str) -> Option<Value> {
        self.mcp.handle_line(line)
    }

    fn op(&self, op: &Op) -> OpReply {
        ops::execute_on(&self.db, op)
    }

    fn http(&self, stream: &mut TcpStream, client: &Fingerprint) -> io::Result<()> {
        stream.set_read_timeout(Some(HTTP_TIMEOUT))?;
        stream.set_write_timeout(Some(HTTP_TIMEOUT))?;
        let served = self
            .api
            .serve_one_for(stream, settings::api_key_digest(client));
        let _ = stream.shutdown(Shutdown::Both);
        served
    }
}

/// `rusty-remind-me daemon [status|stop]`.
pub fn command(args: &[String], db_path: &Path) -> Result<()> {
    let endpoint = Endpoint::for_db(db_path);
    match args.first().map(String::as_str) {
        None | Some("run") => run(db_path, endpoint),
        Some("status") => status(&endpoint),
        Some("stop") => stop(&endpoint),
        Some(other) => {
            eprintln!("Unknown daemon command: {other}. Available: run (default), status, stop");
            std::process::exit(1);
        }
    }
}

/// Own the store until a client asks this daemon to stop.
fn run(db_path: &Path, endpoint: Endpoint) -> Result<()> {
    // Lock before opening: a second daemon must stand down without running
    // migrations against a store the first one owns.
    let locked = match Daemon::start(endpoint)? {
        Start::Started(locked) => locked,
        Start::AlreadyRunning => {
            eprintln!(
                "rusty-remind-me daemon: already running for {}",
                db_path.display()
            );
            return Ok(());
        }
    };
    let db = Arc::new(Database::open(db_path)?);
    // Published only now, with any migration done, so no client connects to
    // a daemon that cannot answer yet.
    let daemon = locked.listen()?;
    // The background loops every long-lived subcommand used to start for
    // itself now run here once, however many clients there are.
    let scheduler = remind_me_core::scheduler::start_scheduler_for(&db.store());
    let watcher = remind_me_core::watcher::start_watcher_for(&db.store());
    let nudge = remind_me_core::promotion::start_nudge_for(&db.store());
    let pruner = remind_me_core::sync::retention::start_pruner_for(&db.store());
    // One read-only pass over the dialog store, if there is one (D132);
    // detached, since it never writes and must not hold up the daemon.
    let _dialog_check = remind_me_core::dialog_reconcile::start_for(&db.store());
    let compactor =
        remind_me_core::compaction::start_compactor(Arc::clone(&db)).unwrap_or_else(|e| {
            eprintln!("rusty-remind-me daemon: {e}");
            None
        });

    let wiki = Wiki::from_env();
    let service = StoreService {
        mcp: McpServer::shared(Arc::clone(&db), wiki.clone()),
        api: ApiServer::shared(Arc::clone(&db), wiki),
        db,
    };
    eprintln!(
        "rusty-remind-me daemon: serving {} on 127.0.0.1:{} (pid {})",
        db_path.display(),
        daemon.info().port,
        daemon.info().pid
    );
    let served = daemon.serve_with_cleanup(Arc::new(service), move || {
        if let Some(scheduler) = scheduler {
            scheduler.stop();
        }
        if let Some(watcher) = watcher {
            watcher.stop();
        }
        if let Some(nudge) = nudge {
            nudge.stop();
        }
        if let Some(pruner) = pruner {
            pruner.stop();
        }
        if let Some(compactor) = compactor {
            compactor.stop();
        }
    });
    Ok(served?)
}

fn status(endpoint: &Endpoint) -> Result<()> {
    match client::connect(endpoint, Mode::Control) {
        Ok(mut control) => {
            let status: Value = control.call(&Op::Status)?.into_result()?;
            println!("{}", serde_json::to_string_pretty(&status)?);
            Ok(())
        }
        Err(ConnectError::NotRunning) => {
            println!("not running");
            std::process::exit(1);
        }
        Err(e) => Err(e.into()),
    }
}

fn stop(endpoint: &Endpoint) -> Result<()> {
    match client::connect(endpoint, Mode::Control) {
        Ok(control) => {
            control.shutdown(STOP_TIMEOUT)?;
            println!("stopped");
            Ok(())
        }
        Err(ConnectError::NotRunning) => {
            if endpoint.try_lock()?.is_none() {
                return Err("the daemon is not accepting connections but still holds its lock; shutdown is not confirmed".into());
            }
            println!("not running");
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

/// This executable, which is what a client starts as the daemon.
fn this_exe() -> io::Result<PathBuf> {
    std::env::current_exe()
}

/// Why this process opens the store itself instead of using the daemon.
/// It is carried to [`Fallback::open`] so that, when the store turns out to
/// be held (usually by that same daemon), the error names the root cause
/// rather than only the lock (card #755).
pub struct Fallback {
    /// `None` when the daemon is off; otherwise why it could not be used.
    reason: Option<String>,
}

impl Fallback {
    /// The daemon is off: nothing to explain.
    fn disabled() -> Self {
        Self { reason: None }
    }

    /// The daemon is on but unusable: say so now, and remember why.
    fn announced(e: &dyn std::fmt::Display) -> Self {
        let reason = e.to_string();
        eprintln!(
            "rusty-remind-me: not using the store daemon: {reason}. Opening the store in this process."
        );
        Self {
            reason: Some(reason),
        }
    }

    /// Open the store in this process. A failure is reported together with
    /// why the daemon was not used, since that is usually what to fix.
    pub fn open(&self, db_path: &Path) -> Result<Database> {
        Database::open(db_path).map_err(|e| match &self.reason {
            None => e.into(),
            Some(reason) => format!(
                "{e}. This process opened the store itself because the store daemon \
                 was not usable: {reason}"
            )
            .into(),
        })
    }
}

/// The running daemon, for commands that promise to write nothing: no daemon
/// is started and the store is never opened in this process, because opening
/// it runs housekeeping that writes (outbox, vectors, tombstones).
pub fn existing_daemon(db_path: &Path) -> Result<DaemonConnection> {
    existing_daemon_with(remind_me_core::daemon::enabled(), || {
        client::connect(&Endpoint::for_db(db_path), Mode::Op)
    })
}

/// Whether a daemon for `db_path` may be running, whatever the switch says.
pub fn answers(db_path: &Path) -> bool {
    may_be_running(&client::connect(&Endpoint::for_db(db_path), Mode::Op))
}

/// Only "nothing answered" means no daemon: one that refused this client
/// (another build or settings) still owns the store.
fn may_be_running<T>(connected: &std::result::Result<T, ConnectError>) -> bool {
    !matches!(connected, Err(ConnectError::NotRunning))
}

/// [`existing_daemon`] with the switch and the connector injected. It can
/// only connect: there is no start and no local store on this path.
fn existing_daemon_with(
    enabled: bool,
    connect: impl FnOnce() -> std::result::Result<DaemonConnection, ConnectError>,
) -> Result<DaemonConnection> {
    let refuse = |why: &str| -> Box<dyn Error> {
        format!(
            "this read-only command needs the remind-me daemon already running ({why}); \
             start it with `rusty-remind-me daemon` and retry. Nothing was read or written."
        )
        .into()
    };
    if !enabled {
        return Err(refuse("REMIND_ME_DAEMON is off"));
    }
    connect().map_err(|e| refuse(&e.to_string()))
}

/// A relay to the daemon's MCP server, or the [`Fallback`] to serve
/// in-process.
pub fn mcp_proxy(db_path: &Path) -> std::result::Result<DaemonProxy, Fallback> {
    if !remind_me_core::daemon::enabled() {
        return Err(Fallback::disabled());
    }
    let exe = this_exe().map_err(|e| Fallback::announced(&e))?;
    DaemonProxy::connect(Endpoint::for_db(db_path), exe).map_err(|e| Fallback::announced(&e))
}

/// Where the CLI's store operations run.
pub enum Store {
    Local(Database),
    Daemon(DaemonConnection),
}

impl Store {
    /// The daemon when it is enabled and usable, otherwise the store itself.
    pub fn open(db_path: &Path) -> Result<Self> {
        if !remind_me_core::daemon::enabled() {
            return Ok(Store::Local(Fallback::disabled().open(db_path)?));
        }
        let endpoint = Endpoint::for_db(db_path);
        let connected = this_exe().map_err(|e| e.to_string()).and_then(|exe| {
            client::connect_or_start(&endpoint, &exe, Mode::Op).map_err(|e| e.to_string())
        });
        match connected {
            Ok(connection) => Ok(Store::Daemon(connection)),
            Err(e) => Ok(Store::Local(Fallback::announced(&e).open(db_path)?)),
        }
    }

    /// Run `op`, wherever the store is.
    pub fn call<T: DeserializeOwned>(&mut self, op: Op) -> Result<T> {
        let reply = match self {
            Store::Local(db) => ops::execute_on(db, &op),
            Store::Daemon(connection) => connection.call(&op)?,
        };
        Ok(reply.into_result()?)
    }
}

/// Serve the dashboard API on `addr` by relaying each connection to the
/// daemon. `Ok(Some(fallback))` when the daemon is not usable and the caller
/// should serve in-process.
pub fn serve_api_via_daemon(db_path: &Path, addr: &str) -> Result<Option<Fallback>> {
    if !remind_me_core::daemon::enabled() {
        return Ok(Some(Fallback::disabled()));
    }
    let endpoint = Endpoint::for_db(db_path);
    // One probe up front, starting the daemon if need be, so a refusal falls
    // back before this process binds the port.
    let probe = this_exe().map_err(|e| e.to_string()).and_then(|exe| {
        client::connect_or_start(&endpoint, &exe, Mode::Op).map_err(|e| e.to_string())
    });
    if let Err(e) = probe {
        return Ok(Some(Fallback::announced(&e)));
    }
    let listener = TcpListener::bind(addr)?;
    println!(
        "REST API server listening on http://{} (via the store daemon)",
        addr
    );
    for browser in listener.incoming() {
        let Ok(browser) = browser else { continue };
        let endpoint = endpoint.clone();
        std::thread::spawn(move || {
            let relayed = this_exe()
                .map_err(|e| e.to_string())
                .and_then(|exe| {
                    client::connect_or_start(&endpoint, &exe, Mode::Http).map_err(|e| e.to_string())
                })
                .and_then(|daemon| {
                    client::relay(browser, daemon.into_stream()).map_err(|e| e.to_string())
                });
            if let Err(e) = relayed {
                eprintln!("rusty-remind-me api: could not reach the store daemon: {e}");
            }
        });
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_nothing_answering_means_no_daemon() {
        use remind_me_core::daemon::wire::Refusal;
        assert!(!may_be_running::<()>(&Err(ConnectError::NotRunning)));
        assert!(may_be_running(&Ok(())));
        for refusal in [
            Refusal::Token,
            Refusal::Build {
                daemon: "other".into(),
            },
            Refusal::Settings {
                differing: vec!["REMIND_ME_DB_PATH".into()],
            },
        ] {
            assert!(may_be_running::<()>(&Err(ConnectError::Refused(refusal))));
        }
    }

    #[test]
    fn a_disabled_daemon_refuses_without_trying_to_connect() {
        let refused = existing_daemon_with(false, || panic!("must not connect"));
        let message = refused.err().map(|e| e.to_string()).unwrap_or_default();
        assert!(message.contains("REMIND_ME_DAEMON is off"), "{message}");
        assert!(message.contains("Nothing was read or written."));
    }

    #[test]
    fn no_running_daemon_fails_closed() {
        let refused = existing_daemon_with(true, || Err(ConnectError::NotRunning));
        let message = refused.err().map(|e| e.to_string()).unwrap_or_default();
        assert!(message.contains("no daemon is running"), "{message}");
        assert!(message.contains("already running"));
    }
}
