//! HTTP surface over the memory store: the routes a dashboard, a script, or
//! another machine reaches instead of going through MCP.
//!
//! # Auth posture (stated explicitly, per this crate's own review history —
//! adding mutating routes to an unauthenticated surface is exactly the kind
//! of change that must not inherit a posture silently)
//!
//! The reference always runs authenticated: `resolve_api_key()` auto-generates
//! and persists a key on first run, so there is no unauthenticated mode short
//! of the explicit `REMIND_ME_API_KEY=disabled` opt-out. This crate does not
//! reproduce that — auto-generating a secret needs a vetted random source and
//! a place to persist it, neither of which exists here yet, and improvising
//! one for a security token is worse than not having the feature.
//!
//! Instead, [`ApiConfig::from_env`] reads [`API_KEY_ENV`]
//! (`REMIND_ME_API_KEY`) and the posture is:
//!
//! - **Unset**: `GET` routes under `/api/*` stay open — this crate's existing
//!   behaviour for `/stats` before this surface grew any further, called out
//!   here rather than left for a reader to assume. Every mutating route
//!   (`POST`/`PUT`/`PATCH`/`DELETE`) is refused with 401, because *that* is
//!   the part adding routes actually changes: a store that could previously
//!   only be read over HTTP could now be written to, and that must not
//!   default open.
//! - **Set**: every `/api/*` request, read or write, requires
//!   `Authorization: Bearer <key>`, compared in constant time via
//!   [`remind_me_core::webhook::constant_time_eq`] — reused, not
//!   reimplemented, so this is not a second bearer-auth implementation next
//!   to the webhook's to drift out of sync with.
//! - **`GET /health`** is always public, matching the reference's own
//!   rationale: a liveness probe has to work whether or not auth is
//!   configured, and it reveals no data.
//!
//! Every mutating `/api/*` request additionally requires a JSON
//! `Content-Type`, refusing anything else with 415 — the reference's
//! `JSONContentTypeMiddleware`, and for the same reason: a browser's
//! "simple" cross-origin request cannot carry that header without a CORS
//! preflight, so requiring it closes a CSRF hole independent of whether auth
//! is configured.
//!
//! **`GET /` serves the dashboard** (`#78`, ADR-0042): one page of plain
//! JavaScript and CSS embedded in the binary, with its fonts under
//! `/ui/fonts/`, so it works offline and asks no other host for anything. It
//! only ever calls `window.location.origin + "/api"`. CORS
//! ([`http::cors_allowed_origin`]) matches the reference's `CORSMiddleware`
//! exactly (`allow_origin_regex=r"http://(localhost|127\.0\.0\.1)(:\d+)?"`,
//! every method and header allowed), confirmed from source rather than
//! assumed, and applied to every response — not just `/api/*` — the same way
//! Starlette's middleware wraps the whole app.
//!
//! # One request at a time
//!
//! Connections are accepted and served one at a time on a single thread —
//! the same shape as [`remind_me_core::webhook`], and the same reasoning:
//! every handler takes the database's lock to do anything, so concurrent
//! connections would not finish faster; they would only move the queue from
//! the kernel's accept backlog into this process.

mod auto_compile;
mod auto_distill;
mod background;
mod http;
mod routes;

pub use auto_compile::{AutoCompile, CompileAsk, Compiler, RunStatus};
pub use auto_distill::{AutoDistill, DistillAsk, DistillStatus, Distiller};
pub use background::{Started, Status};

use http::{match_pattern, Body};
use remind_me_core::api_keys::{Scope, VerifiedKey, DEFAULT_KEY_NAME};
use remind_me_core::daemon::settings::digest;
use remind_me_core::webhook::constant_time_eq;
use remind_me_core::wiki_fs::Wiki;
use remind_me_core::Database;
use routes::ROUTES;
use serde_json::json;
use std::io;
use std::net::TcpListener;
use std::sync::Arc;
use std::time::Duration;

/// Bearer token required for a mutating `/api/*` request; also required for
/// every `/api/*` request, mutating or not, once set. See the module docs.
pub const API_KEY_ENV: &str = "REMIND_ME_API_KEY";

const MUTATING_METHODS: [&str; 4] = ["POST", "PUT", "PATCH", "DELETE"];

/// Where the dashboard starts and watches automatic compiles.
/// The admin route, `POST /api/admin/{verb}` (card #1696): only an admin
/// key passes [`check_auth`] for anything under it.
const ADMIN_PATH: &str = "/api/admin";
const ADMIN_PREFIX: &str = "/api/admin/";
/// The held-back candidates route: quarantined claims and verbatim session
/// quotes, so it needs a credential of at least [`Scope::ReadWrite`] (card
/// #1878, D1192; read-scoped keys are the ones handed to other clients).
const CANDIDATES_PATH: &str = "/api/candidates";

const AUTO_COMPILE_PATH: &str = "/api/wiki/compile/auto";

/// Where the dashboard starts and watches research distills (#1311).
const AUTO_DISTILL_PATH: &str = "/api/research/distill/auto";

/// The start request's JSON object; an empty body is `{}`.
fn start_body(request: &http::Request) -> Result<serde_json::Value, String> {
    if request.body.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(&request.body).map_err(|e| format!("Invalid JSON body: {e}"))
}

/// `body[key]`: `default` when absent or null, else a number from 1 to `max`.
fn bounded(
    body: &serde_json::Value,
    key: &str,
    default: usize,
    max: usize,
) -> Result<usize, String> {
    match body.get(key) {
        None | Some(serde_json::Value::Null) => Ok(default),
        Some(value) => value
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| (1..=max).contains(n))
            .ok_or_else(|| format!("'{key}' must be a number from 1 to {max}")),
    }
}

/// `body[key]`: false when absent or null, else a boolean.
fn flag(body: &serde_json::Value, key: &str) -> Result<bool, String> {
    match body.get(key) {
        None | Some(serde_json::Value::Null) => Ok(false),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| format!("'{key}' must be true or false")),
    }
}

/// A start's answer: 202 with the new run, or 409 with the one going.
fn started<S: serde::Serialize>(outcome: Started<S>, what: &str) -> (u16, Body) {
    match outcome {
        Started::Now(status) => (202, Body::Json(json!(status))),
        Started::Busy(status) => (
            409,
            Body::Json(json!({
                "error": format!("{what} is already running"),
                "status": status,
            })),
        ),
    }
}

/// Per-read and per-write deadline on a client connection.
const IO_TIMEOUT: Duration = Duration::from_secs(10);

pub struct ApiServer {
    db: Arc<Database>,
    wiki: Wiki,
    /// SHA-256 hex digest of `REMIND_ME_API_KEY`, as the store daemon's
    /// settings fingerprint carries it, so a key that arrives from a
    /// relaying unit is checked the same way as this process's own.
    api_key_digest: Option<String>,
    /// The dashboard's automatic compile runs (`/api/wiki/compile/auto`).
    auto: AutoCompile,
    /// The dashboard's research distill runs (`/api/research/distill/auto`).
    distill: AutoDistill,
}

impl ApiServer {
    pub fn new(db: Database) -> Self {
        Self::with_wiki(db, Wiki::from_env())
    }

    /// Build a server against a specific wiki directory.
    ///
    /// Tests need this: the default root is a real shared directory, so a
    /// test using it would write into whatever wiki the machine's user
    /// actually has.
    pub fn with_wiki(db: Database, wiki: Wiki) -> Self {
        Self::shared(Arc::new(db), wiki)
    }

    /// Build a server over a database other servers also use: the daemon
    /// runs this and the MCP server over one store.
    pub fn shared(db: Arc<Database>, wiki: Wiki) -> Self {
        Self {
            db,
            wiki,
            api_key_digest: resolve_api_key().map(|key| digest(&key)),
            auto: AutoCompile::configured(),
            distill: AutoDistill::configured(),
        }
    }

    /// Run automatic compiles with `compiler` instead of the configured
    /// model — tests have no model to call.
    pub fn with_auto_compiler(mut self, compiler: Arc<Compiler>) -> Self {
        self.auto = AutoCompile::new(compiler);
        self
    }

    /// Run research distills with `distiller` instead of the configured
    /// model — tests have no model to call.
    pub fn with_auto_distiller(mut self, distiller: Arc<Distiller>) -> Self {
        self.distill = AutoDistill::new(distiller);
        self
    }

    /// Override the resolved key — tests need a deterministic key rather
    /// than whatever happens to be in the process environment.
    pub fn with_api_key(mut self, key: Option<String>) -> Self {
        self.api_key_digest = key.filter(|k| !k.is_empty()).map(|k| digest(&k));
        self
    }

    pub fn status(&self) -> serde_json::Value {
        json!({
            "status": "ok",
            "server": "rusty_remind_me_api",
            "version": "0.1.0"
        })
    }

    /// Bind `addr` and serve forever, one connection at a time.
    pub fn run(&self, addr: &str) -> io::Result<()> {
        // The dashboard is a person at a browser, not a model.
        remind_me_core::context::set_default_writer(remind_me_core::context::Writer::Human);
        let listener = TcpListener::bind(addr)?;
        println!("REST API server listening on http://{}", addr);
        loop {
            let (mut stream, _peer) = listener.accept()?;
            let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
            let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
            let _ = self.serve_one(&mut stream);
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }

    /// Handle exactly one request on an already-accepted connection.
    ///
    /// Exposed so tests can drive the whole stack — routing, auth, the
    /// content-type check — without a real socket.
    pub fn serve_one<S: io::Read + io::Write>(&self, stream: &mut S) -> io::Result<()> {
        self.serve_one_for(stream, self.api_key_digest.as_deref())
    }

    /// [`Self::serve_one`], guarded by the API key whose digest is
    /// `api_key_digest` instead of this process's own. The store daemon
    /// serves each dashboard connection this way, under the key of the unit
    /// that relayed it (card #742): a unit with a key is never served open
    /// by a daemon without one, and a unit without one is not locked out by
    /// a daemon's key.
    pub fn serve_one_for<S: io::Read + io::Write>(
        &self,
        stream: &mut S,
        api_key_digest: Option<&str>,
    ) -> io::Result<()> {
        let Some(request) = http::read_request(stream)? else {
            return Ok(());
        };
        let cors = http::cors_allowed_origin(&request.origin);

        // A CORS preflight never carries auth and never reaches a real route
        // -- answered here, uniformly, before anything else looks at the
        // request. A non-matching origin gets a bare 200 with no CORS
        // headers, which is what makes the browser refuse to read the
        // actual response it's asking permission to send.
        if request.method == "OPTIONS" {
            return http::write_response_cors(stream, 200, Body::Json(json!({})), cors);
        }

        if request.path == "/health" {
            let (status, body) =
                routes::health(&self.db.store(), &self.wiki, &request, &Default::default());
            return http::write_response_cors(stream, status, body, cors);
        }

        // Secret-path auth, before the header gate. A calendar app polls
        // this URL from its provider's servers with no way to attach an
        // Authorization header, so the credential has to be the path itself.
        // This is the only route exempted, and it authenticates itself.
        if request.method == "GET" {
            if let Some(token) = request
                .path
                .strip_prefix("/api/reminders/")
                .and_then(|rest| rest.strip_suffix(".ics"))
            {
                let (status, body) = routes::api_reminders_ics(&self.db.store(), token);
                return http::write_response_cors(stream, status, body, cors);
            }
        }

        let mut credential = None;
        if request.path.starts_with("/api/") {
            match check_auth(&request, api_key_digest) {
                Ok(key) => credential = key.map(remind_me_core::clients::Credential::ApiKey),
                Err((status, body)) => {
                    return http::write_response_cors(stream, status, body, cors)
                }
            }
            if MUTATING_METHODS.contains(&request.method.as_str()) {
                let content_type = request.content_type.split(';').next().unwrap_or("").trim();
                if content_type != "application/json" {
                    return http::write_response_cors(
                        stream,
                        415,
                        Body::Json(json!({ "error": "Content-Type must be application/json" })),
                        cors,
                    );
                }
            }
        }

        // The verified key's name is this call's credential: the client
        // registry may map it to a client id (ADR-0028 §1).
        let (status, body) = remind_me_core::sync::with_call_credential(credential, || {
            if request.path == AUTO_COMPILE_PATH {
                self.auto_compile(&request)
            } else if request.path == AUTO_DISTILL_PATH {
                self.auto_distill(&request)
            } else {
                self.dispatch(&request)
            }
        });
        http::write_response_cors(stream, status, body, cors)
    }

    /// `GET` reports the current or last automatic compile; `POST` starts
    /// one (`{"max_batches": 1..=20}`, default 1) and answers 202 at once,
    /// or 409 while one runs. Outside [`ROUTES`] because it needs the
    /// database itself, not a store handle: see [`auto_compile`].
    fn auto_compile(&self, request: &http::Request) -> (u16, Body) {
        match request.method.as_str() {
            "GET" => (200, Body::Json(json!(self.auto.status()))),
            "POST" => {
                let max_batches = match start_body(request)
                    .and_then(|b| bounded(&b, "max_batches", 1, auto_compile::MAX_BATCHES))
                {
                    Ok(n) => n,
                    Err(why) => return (400, Body::Json(json!({ "error": why }))),
                };
                let options = remind_me_core::wiki_compile::AutoOptions {
                    max_batches,
                    ..Default::default()
                };
                let outcome = self
                    .auto
                    .start(Arc::clone(&self.db), self.wiki.clone(), options);
                started(outcome, "a compile")
            }
            _ => (405, Body::Json(json!({ "error": "Method Not Allowed" }))),
        }
    }

    /// `GET` reports the current or last research distill; `POST` starts one
    /// (`{"limit": 1..=20, "dry_run": bool}`, default 5 pages, not a dry
    /// run) and answers 202 at once, or 409 while one runs. Outside
    /// [`ROUTES`] for the same reason as [`Self::auto_compile`].
    fn auto_distill(&self, request: &http::Request) -> (u16, Body) {
        match request.method.as_str() {
            "GET" => (200, Body::Json(json!(self.distill.status()))),
            "POST" => {
                let asked = start_body(request).and_then(|b| {
                    Ok(DistillAsk {
                        limit: bounded(
                            &b,
                            "limit",
                            remind_me_core::research_distill::DEFAULT_LIMIT,
                            auto_distill::MAX_LIMIT,
                        )?,
                        dry_run: flag(&b, "dry_run")?,
                    })
                });
                let asked = match asked {
                    Ok(asked) => asked,
                    Err(why) => return (400, Body::Json(json!({ "error": why }))),
                };
                started(self.distill.start(Arc::clone(&self.db), asked), "a distill")
            }
            _ => (405, Body::Json(json!({ "error": "Method Not Allowed" }))),
        }
    }

    fn dispatch(&self, request: &http::Request) -> (u16, Body) {
        let mut path_matched = false;
        for route in ROUTES {
            let Some(params) = match_pattern(route.pattern, &request.path) else {
                continue;
            };
            path_matched = true;
            if route.methods.contains(&request.method.as_str()) {
                let store = self.db.store();
                return (route.handler)(&store, &self.wiki, request, &params);
            }
        }
        if path_matched {
            (405, Body::Json(json!({ "error": "Method Not Allowed" })))
        } else {
            (404, Body::Json(json!({ "error": "Not Found" })))
        }
    }
}

/// The scope of the flat `REMIND_ME_API_KEY`: read-write, exactly as before
/// scopes existed. Not admin: the flat key is copied onto other clients, and
/// the admin verbs delete data or show secrets (card #1696, D233).
const FLAT_KEY_SCOPE: Scope = Scope::ReadWrite;

/// Whether `path` is the admin route, which needs [`Scope::Admin`].
fn is_admin_path(path: &str) -> bool {
    path == ADMIN_PATH || path.starts_with(ADMIN_PREFIX)
}

/// Whether `path` is the candidates route, which needs a credential.
fn is_candidates_path(path: &str) -> bool {
    path == CANDIDATES_PATH
}

/// `Ok` with the verified key's name (`None` when no key is configured and
/// the request may proceed unauthenticated), or `Err((status, body))` with
/// the response to send.
fn check_auth(
    request: &http::Request,
    api_key_digest: Option<&str>,
) -> Result<Option<String>, (u16, Body)> {
    let Some(expected) = api_key_digest else {
        if MUTATING_METHODS.contains(&request.method.as_str()) {
            return Err((
                401,
                Body::Json(json!({
                    "error": "unauthenticated write access is disabled; set REMIND_ME_API_KEY to enable it"
                })),
            ));
        }
        if is_admin_path(&request.path) || is_candidates_path(&request.path) {
            return Err((401, Body::Json(json!({ "error": "Unauthorized" }))));
        }
        return Ok(None);
    };
    let (name, scope) = verify_key(request, expected)
        .ok_or((401, Body::Json(json!({ "error": "Unauthorized" }))))?;
    match refusal(&name, scope, request) {
        None => Ok(Some(name)),
        // 403, not 401: the key is genuine and was authenticated. Answering
        // 401 would send the holder looking for a credentials problem they
        // do not have.
        Some(why) => Err((403, Body::Json(json!({ "error": why })))),
    }
}

/// The presented key's name and scope: the flat key first (the common path
/// is one comparison), then the named, scope-limited keys (issue #120).
fn verify_key(request: &http::Request, expected: &str) -> Option<(String, Scope)> {
    let presented = request.authorization.strip_prefix("Bearer ").map(digest);
    if presented.is_some_and(|got| constant_time_eq(got.as_bytes(), expected.as_bytes())) {
        return Some((DEFAULT_KEY_NAME.to_string(), FLAT_KEY_SCOPE));
    }
    rusty_oauth::bearer::token_from_authorization(&request.authorization)
        .and_then(remind_me_core::api_keys::verify)
        .map(|v| (v.name, v.scope))
}

/// Why a genuine key with `scope` may not make `request`, or `None`.
fn refusal(name: &str, scope: Scope, request: &http::Request) -> Option<String> {
    if is_admin_path(&request.path) {
        return (scope < Scope::Admin).then(|| {
            format!(
                "API key '{}' has scope={}; the admin route requires an admin key",
                name,
                scope.as_str()
            )
        });
    }
    if is_candidates_path(&request.path) && scope < Scope::ReadWrite {
        return Some(format!(
            "API key '{}' has scope={}; the candidates route requires a read-write or admin key",
            name,
            scope.as_str()
        ));
    }
    let key = VerifiedKey {
        name: name.to_string(),
        scope,
    };
    (!key.may_use(&request.method)).then(|| {
        format!(
            "API key '{}' is read-only (scope=read); {} requires a read-write key",
            name, request.method
        )
    })
}

fn resolve_api_key() -> Option<String> {
    std::env::var(API_KEY_ENV).ok().filter(|k| !k.is_empty())
}
