//! Mill Board's project list: which projects exist (ADR-0043; card #1717;
//! D245, D246, D247).
//!
//! Mill Board owns which projects exist, their status and their repos.
//! remind-me keeps only aliases on top, as entity aliases (D246), and its
//! ADR-0027 records keep stage, path, parent and tracker (D245).
//!
//! # The last good list
//!
//! A [`ProjectSource`] fetches the list; [`refresh`] writes it to
//! `board_projects.json` beside the store, atomically. That file is the
//! only thing the write paths read, so a numbered write never waits on the
//! network and the board being down never blocks one: the last good list
//! stays in force and [`BoardList::is_stale`] says so. The file is a cache
//! of the board, not schema: deleting it turns the feature off, and the
//! next refresh rebuilds it.
//!
//! # Three states
//!
//! - [`Cached::Off`]: no file (no board configured, or never fetched).
//!   Numbered writes resolve through the ADR-0027 registry, as before (Q71).
//! - [`Cached::Unusable`]: a file that does not parse. As `Off`, and
//!   `remind_me_server_status` names the reason.
//! - [`Cached::Ready`]: the board decides. A name resolves when it is a
//!   board project's name, or names the same entity as one (an alias),
//!   compared as entity names are (case and spacing ignored). Spelling
//!   variants such as `-` against `_` are not folded (D210): they need an
//!   alias, and [`resolve`] only suggests one.

use crate::db::{Result, Store, StoreError};
use crate::entity::normalize_entity_name;
use crate::project::Status;
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Mill Board's base URL on this machine, e.g. `http://127.0.0.1:8787`;
/// any other host is refused. Unset: no refresh.
pub const URL_ENV: &str = "REMIND_ME_MILL_BOARD_URL";
/// A file holding the bearer token for Mill Board's API.
pub const TOKEN_FILE_ENV: &str = "REMIND_ME_MILL_BOARD_TOKEN_FILE";
/// The last good list's file name, beside the store.
pub const CACHE_FILE_NAME: &str = "board_projects.json";
/// The board's read of its project list.
const API_PATH: &str = "/api/board_projects";
/// How often the background refresh runs.
pub const REFRESH_EVERY: std::time::Duration = std::time::Duration::from_secs(600);
/// Age past which the list is reported stale: three missed refreshes.
const STALE_AFTER_MINUTES: i64 = 30;

/// A project's status on Mill Board.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoardStatus {
    Active,
    Experiment,
    Paused,
    Archived,
}

impl BoardStatus {
    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "active" => Some(Self::Active),
            "experiment" => Some(Self::Experiment),
            "paused" => Some(Self::Paused),
            "archived" => Some(Self::Archived),
            _ => None,
        }
    }

    /// The ADR-0027 status the `project_status` search filter means by it.
    pub fn project_status(self) -> Status {
        match self {
            Self::Active | Self::Experiment => Status::Active,
            Self::Paused => Status::Dormant,
            Self::Archived => Status::Abandoned,
        }
    }
}

/// One project as Mill Board lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardProject {
    pub name: String,
    pub status: BoardStatus,
    /// Repository short names, as the board holds them.
    pub repos: Vec<String>,
}

/// The list as last fetched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardList {
    pub fetched_at: DateTime<Utc>,
    pub url: String,
    pub projects: Vec<BoardProject>,
}

impl BoardList {
    /// Whether the list is older than three missed refreshes.
    pub fn is_stale(&self, now: DateTime<Utc>) -> bool {
        now - self.fetched_at > Duration::minutes(STALE_AFTER_MINUTES)
    }

    /// `fetched_at`, with "stale" appended when it is.
    fn age_note(&self, now: DateTime<Utc>) -> String {
        let at = self
            .fetched_at
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        if self.is_stale(now) {
            format!("list fetched {at}, stale")
        } else {
            format!("list fetched {at}")
        }
    }
}

/// What `board_projects.json` holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cached {
    Off,
    Unusable { path: PathBuf, reason: String },
    Ready(BoardList),
}

/// The port: where the list comes from.
pub trait ProjectSource {
    /// The URL reported as the list's origin.
    fn url(&self) -> &str;
    /// Every project the board lists.
    ///
    /// # Errors
    ///
    /// Why the list could not be read; the caller keeps the last good one.
    fn fetch(&self) -> std::result::Result<Vec<BoardProject>, String>;
}

/// Parse `board_projects`' reply: `projects` maps each name to its repos,
/// and `status` names every project that is not active.
///
/// # Errors
///
/// A reply without a `projects` object, or with a status it does not know:
/// a list read wrong must not replace the last good one.
pub fn parse_reply(reply: &Value) -> std::result::Result<Vec<BoardProject>, String> {
    let projects = reply
        .get("projects")
        .and_then(Value::as_object)
        .ok_or("the reply has no `projects` object")?;
    let statuses = reply.get("status").and_then(Value::as_object);
    let mut out = Vec::with_capacity(projects.len());
    for (name, entry) in projects {
        let status = match statuses.and_then(|s| s.get(name)) {
            None => BoardStatus::Active,
            Some(raw) => raw
                .as_str()
                .and_then(BoardStatus::parse)
                .ok_or_else(|| format!("project {name} has an unknown status {raw}"))?,
        };
        let repos = entry
            .get("repos")
            .and_then(Value::as_object)
            .map(|r| r.keys().cloned().collect())
            .unwrap_or_default();
        out.push(BoardProject {
            name: name.clone(),
            status,
            repos,
        });
    }
    Ok(out)
}

/// The adapter: Mill Board's HTTP API, with a token read from a file.
pub struct HttpBoard {
    url: String,
    token_file: PathBuf,
}

impl HttpBoard {
    /// The board [`URL_ENV`] and [`TOKEN_FILE_ENV`] name; `None` when the
    /// URL is unset.
    ///
    /// # Errors
    ///
    /// The URL is set but the token file is not, or the URL is refused by
    /// [`HttpBoard::new`].
    pub fn from_env() -> std::result::Result<Option<Self>, String> {
        let Some(url) = std::env::var(URL_ENV).ok().filter(|u| !u.trim().is_empty()) else {
            return Ok(None);
        };
        let token_file = std::env::var(TOKEN_FILE_ENV)
            .map_err(|_| format!("{URL_ENV} is set but {TOKEN_FILE_ENV} is not"))?;
        Self::new(&url, PathBuf::from(token_file)).map(Some)
    }

    /// A board at `url`, which must be `http://` on this machine.
    ///
    /// # Errors
    ///
    /// Any other URL. The client sends the bearer token in plain HTTP, so
    /// it is refused before the token is read; a board on another host
    /// needs a separately reviewed secure transport.
    pub fn new(url: &str, token_file: PathBuf) -> std::result::Result<Self, String> {
        let url = url.trim().trim_end_matches('/');
        if !is_loopback_http(url) {
            return Err(format!(
                "{URL_ENV} must be http:// on this machine (localhost or 127.x.x.x), got {url:?}: \
                 the token is sent unencrypted"
            ));
        }
        Ok(Self {
            url: url.to_string(),
            token_file,
        })
    }
}

/// Whether `url` is `http://localhost` or `http://127.x.x.x`, with an
/// optional port and path, and no user info.
fn is_loopback_http(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') {
        return false;
    }
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if port.parse::<u16>().is_ok() => host,
        Some(_) => return false,
        None => authority,
    };
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_loopback())
}

impl ProjectSource for HttpBoard {
    fn url(&self) -> &str {
        &self.url
    }

    fn fetch(&self) -> std::result::Result<Vec<BoardProject>, String> {
        let token = std::fs::read_to_string(&self.token_file)
            .map_err(|e| format!("cannot read {}: {e}", self.token_file.display()))?;
        let url = format!("{}{API_PATH}", self.url);
        let (status, body) = crate::sync::http::post_json_bearer(&url, token.trim(), "{}")
            .map_err(|e| e.to_string())?;
        if status != 200 {
            return Err(format!("{url} answered {status}"));
        }
        let reply: Value =
            serde_json::from_str(&body).map_err(|e| format!("{url} sent bad JSON: {e}"))?;
        parse_reply(&reply)
    }
}

/// Where the list lives for this store: beside it. `None` in memory.
pub fn cache_path(store: &Store<'_>) -> Option<PathBuf> {
    Some(store.path()?.parent()?.join(CACHE_FILE_NAME))
}

/// Read the list at `path`.
pub fn load(path: &Path) -> Cached {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Cached::Off,
        Err(e) => return unusable(path, e.to_string()),
    };
    match serde_json::from_str(&text) {
        Ok(list) => Cached::Ready(list),
        Err(e) => unusable(path, e.to_string()),
    }
}

fn unusable(path: &Path, reason: String) -> Cached {
    Cached::Unusable {
        path: path.to_path_buf(),
        reason,
    }
}

/// The list for `store`, if one is in force.
pub fn in_force(store: &Store<'_>) -> Option<BoardList> {
    match load(&cache_path(store)?) {
        Cached::Ready(list) => Some(list),
        Cached::Off | Cached::Unusable { .. } => None,
    }
}

/// Fetch the list and write it to `path`. On failure the file is left as
/// it was, so the last good list stays in force.
///
/// # Errors
///
/// Why the fetch or the write failed.
pub fn refresh(
    source: &dyn ProjectSource,
    path: &Path,
    now: DateTime<Utc>,
) -> std::result::Result<BoardList, String> {
    let projects = source.fetch()?;
    if projects.is_empty() {
        return Err(format!(
            "{} lists no projects; keeping the last list",
            source.url()
        ));
    }
    let list = BoardList {
        fetched_at: now,
        url: source.url().to_string(),
        projects,
    };
    let json = serde_json::to_vec_pretty(&list).map_err(|e| e.to_string())?;
    rusty_atomic_file::write_private(path, &json)
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(list)
}

/// The board's list as of now, written nowhere: for a dry run that must
/// not turn the list on.
///
/// # Errors
///
/// Why the fetch failed.
pub fn fetch_now(source: &dyn ProjectSource) -> std::result::Result<BoardList, String> {
    Ok(BoardList {
        fetched_at: Utc::now(),
        url: source.url().to_string(),
        projects: source.fetch()?,
    })
}

/// [`refresh`], stamped now.
///
/// # Errors
///
/// As [`refresh`].
pub fn refresh_now(
    source: &dyn ProjectSource,
    path: &Path,
) -> std::result::Result<BoardList, String> {
    refresh(source, path, Utc::now())
}

/// How a name stands against the board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Resolution {
    /// The board project's own name.
    Exact { project: String },
    /// Another name of the same entity.
    Alias { project: String },
    /// Names the same entity as more than one board project.
    Ambiguous { projects: Vec<String> },
    /// Not a board project; `suggestion` differs only in case, `-` or `_`.
    Unknown { suggestion: Option<String> },
}

/// Resolve `name` against `list`. `canonical` gives an entity name's
/// canonical name (itself when it has no entity).
///
/// # Errors
///
/// Whatever `canonical` returns.
pub fn resolve(
    list: &BoardList,
    name: &str,
    canonical: impl Fn(&str) -> Result<String>,
) -> Result<Resolution> {
    let wanted = normalize_entity_name(name);
    if let Some(p) = list
        .projects
        .iter()
        .find(|p| normalize_entity_name(&p.name) == wanted)
    {
        return Ok(Resolution::Exact {
            project: p.name.clone(),
        });
    }
    let owner = normalize_entity_name(&canonical(name)?);
    let mut hits = Vec::new();
    for p in &list.projects {
        if normalize_entity_name(&canonical(&p.name)?) == owner {
            hits.push(p.name.clone());
        }
    }
    Ok(match hits.len() {
        0 => Resolution::Unknown {
            suggestion: list
                .projects
                .iter()
                .find(|p| fold(&p.name) == fold(name))
                .map(|p| p.name.clone()),
        },
        1 => Resolution::Alias {
            project: hits.remove(0),
        },
        _ => Resolution::Ambiguous { projects: hits },
    })
}

/// The spelling key suggestions use: case, `-` and `_` ignored.
fn fold(name: &str) -> String {
    normalize_entity_name(name).replace('-', "_")
}

/// The board project a numbered write under `name` goes to, or why none.
///
/// # Errors
///
/// [`StoreError::Invalid`] for an unknown or ambiguous name.
pub fn require(store: &Store<'_>, list: &BoardList, name: &str) -> Result<String> {
    let claims = crate::project::Claims::load(store)?;
    let canonical = |n: &str| crate::project::canonical_project(store, &claims, n);
    let age = list.age_note(Utc::now());
    match resolve(list, name, canonical)? {
        Resolution::Exact { project } | Resolution::Alias { project } => Ok(project),
        Resolution::Ambiguous { projects } => Err(StoreError::Invalid(format!(
            "{name} names more than one Mill Board project ({}); use one of them ({age})",
            projects.join(", ")
        ))),
        Resolution::Unknown { suggestion } => {
            let hint = suggestion.map_or_else(String::new, |s| {
                format!("; did you mean {s}? A different spelling needs an alias on its entity")
            });
            Err(StoreError::Invalid(format!(
                "{name} is not a Mill Board project{hint} ({age})"
            )))
        }
    }
}

/// Start refreshing the list every [`REFRESH_EVERY`] on a background
/// thread. `None` when [`URL_ENV`] is unset, the store is in memory, or the
/// config is incomplete (reported).
pub fn start_refresher_for(store: &Store<'_>) -> Option<RefresherHandle> {
    if store.is_read_only() {
        return None;
    }
    let path = cache_path(store)?;
    let board = match HttpBoard::from_env() {
        Ok(board) => board?,
        Err(e) => {
            eprintln!("rusty-remind-me: Mill Board project list not refreshed: {e}");
            return None;
        }
    };
    let stop = std::sync::Arc::new(crate::scheduler::Stop::new());
    let loop_stop = std::sync::Arc::clone(&stop);
    let spawned = std::thread::Builder::new()
        .name("board-projects".to_string())
        .spawn(move || {
            while !loop_stop.is_stopped() {
                if let Err(e) = refresh_now(&board, &path) {
                    eprintln!("rusty-remind-me: Mill Board project list kept: {e}");
                }
                loop_stop.wait(REFRESH_EVERY);
            }
        });
    match spawned {
        Ok(thread) => Some(RefresherHandle { stop, thread }),
        Err(e) => {
            eprintln!("rusty-remind-me: Mill Board project refresh not started: {e}");
            None
        }
    }
}

/// Stops the refresher.
pub struct RefresherHandle {
    stop: std::sync::Arc<crate::scheduler::Stop>,
    thread: std::thread::JoinHandle<()>,
}

impl RefresherHandle {
    /// Stop the loop and wait for it.
    pub fn stop(self) {
        self.stop.stop();
        if self.thread.join().is_err() {
            eprintln!("rusty-remind-me: Mill Board project refresh panicked");
        }
    }
}

/// The list's state for `remind_me_server_status`.
pub fn status(store: &Store<'_>) -> Value {
    let configured = std::env::var(URL_ENV).is_ok_and(|u| !u.trim().is_empty());
    let Some(path) = cache_path(store) else {
        return serde_json::json!({ "state": "off", "refresh_configured": configured });
    };
    match load(&path) {
        Cached::Off => serde_json::json!({ "state": "off", "refresh_configured": configured }),
        Cached::Unusable { path, reason } => serde_json::json!({
            "state": "unusable",
            "path": path,
            "reason": reason,
            "refresh_configured": configured,
        }),
        Cached::Ready(list) => serde_json::json!({
            "state": "ready",
            "url": list.url,
            "fetched_at": list.fetched_at,
            "stale": list.is_stale(Utc::now()),
            "projects": list.projects.len(),
            "refresh_configured": configured,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn list(projects: &[(&str, BoardStatus)]) -> BoardList {
        BoardList {
            fetched_at: Utc::now(),
            url: "http://board".into(),
            projects: projects
                .iter()
                .map(|(name, status)| BoardProject {
                    name: (*name).into(),
                    status: *status,
                    repos: vec![],
                })
                .collect(),
        }
    }

    /// Entities: `let-em-loose` owns the alias `lel`; `x` and `y` are both
    /// aliases of one entity `xy`.
    fn canonical(name: &str) -> Result<String> {
        Ok(match normalize_entity_name(name).as_str() {
            "lel" | "let-em-loose" => "let-em-loose".into(),
            "x" | "y" | "xy" => "xy".into(),
            other => other.into(),
        })
    }

    fn resolve_in(board: &BoardList, name: &str) -> Resolution {
        resolve(board, name, canonical).unwrap()
    }

    #[test]
    fn only_a_board_on_this_machine_is_accepted() {
        for ok in [
            "http://127.0.0.1:8787",
            "http://127.0.0.1:8787/",
            "http://127.9.9.9",
            "http://localhost:8787",
            "http://LOCALHOST",
        ] {
            assert!(HttpBoard::new(ok, PathBuf::from("t")).is_ok(), "{ok}");
        }
        for bad in [
            "http://192.168.10.120:8787",
            "http://board.example.com:8787",
            "http://127.0.0.1.evil.com",
            "http://user@127.0.0.1:8787",
            "http://localhost:notaport",
            "https://127.0.0.1:8787",
            "http://[::1]:8787",
            "127.0.0.1:8787",
        ] {
            let e = HttpBoard::new(bad, PathBuf::from("t"))
                .err()
                .unwrap_or_default();
            assert!(e.contains("on this machine"), "{bad}: {e}");
        }
    }

    #[test]
    fn the_reply_gives_each_project_its_status_and_repos() {
        let reply = json!({
            "projects": {
                "a": {"default_repo": "r", "repos": {"r": [], "s": ["x"]}},
                "b": {"repos": {}},
                "c": {}
            },
            "status": {"b": "paused", "c": "archived"}
        });
        let got = parse_reply(&reply).unwrap();
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].status, BoardStatus::Active);
        assert_eq!(got[0].repos, vec!["r", "s"]);
        assert_eq!(got[1].status, BoardStatus::Paused);
        assert_eq!(got[2].status, BoardStatus::Archived);
    }

    #[test]
    fn a_reply_read_wrong_is_refused() {
        assert!(parse_reply(&json!({"repos": {}})).is_err());
        let odd = json!({"projects": {"a": {}}, "status": {"a": "frozen"}});
        assert!(parse_reply(&odd).unwrap_err().contains("frozen"));
    }

    #[test]
    fn a_board_name_resolves_exactly_whatever_its_case() {
        let board = list(&[("rusty_mill", BoardStatus::Active)]);
        let exact = Resolution::Exact {
            project: "rusty_mill".into(),
        };
        assert_eq!(resolve_in(&board, "rusty_mill"), exact);
        assert_eq!(resolve_in(&board, " Rusty_Mill "), exact);
    }

    #[test]
    fn an_alias_of_the_entity_resolves_to_the_board_name() {
        let board = list(&[("let-em-loose", BoardStatus::Active)]);
        assert_eq!(
            resolve_in(&board, "lel"),
            Resolution::Alias {
                project: "let-em-loose".into()
            }
        );
    }

    #[test]
    fn a_spelling_variant_is_unknown_with_a_suggestion() {
        let board = list(&[("let_em_loose", BoardStatus::Active)]);
        assert_eq!(
            resolve_in(&board, "Let-Em-Loose"),
            Resolution::Unknown {
                suggestion: Some("let_em_loose".into())
            }
        );
        assert_eq!(
            resolve_in(&board, "nothing"),
            Resolution::Unknown { suggestion: None }
        );
    }

    #[test]
    fn a_name_owned_by_two_board_projects_is_ambiguous() {
        let board = list(&[("x", BoardStatus::Active), ("y", BoardStatus::Active)]);
        assert_eq!(
            resolve_in(&board, "xy"),
            Resolution::Ambiguous {
                projects: vec!["x".into(), "y".into()]
            }
        );
    }

    #[test]
    fn paused_and_archived_projects_still_resolve() {
        let board = list(&[("p", BoardStatus::Paused), ("a", BoardStatus::Archived)]);
        assert!(matches!(resolve_in(&board, "p"), Resolution::Exact { .. }));
        assert!(matches!(resolve_in(&board, "a"), Resolution::Exact { .. }));
    }

    #[test]
    fn board_status_maps_onto_the_search_filter() {
        assert_eq!(BoardStatus::Experiment.project_status(), Status::Active);
        assert_eq!(BoardStatus::Paused.project_status(), Status::Dormant);
        assert_eq!(BoardStatus::Archived.project_status(), Status::Abandoned);
    }

    #[test]
    fn a_list_goes_stale_after_three_missed_refreshes() {
        let mut board = list(&[]);
        let now = board.fetched_at;
        assert!(!board.is_stale(now + Duration::minutes(29)));
        board.fetched_at = now - Duration::minutes(31);
        assert!(board.is_stale(now));
    }

    struct Fixed(std::result::Result<Vec<BoardProject>, String>);

    impl ProjectSource for Fixed {
        fn url(&self) -> &str {
            "http://board"
        }
        fn fetch(&self) -> std::result::Result<Vec<BoardProject>, String> {
            self.0.clone()
        }
    }

    #[test]
    fn a_refresh_writes_the_list_and_a_failure_keeps_the_last_one() {
        let dir = tempfile_dir();
        let path = dir.join(CACHE_FILE_NAME);
        assert_eq!(load(&path), Cached::Off);

        let first = list(&[("a", BoardStatus::Active)]).projects;
        let written = refresh(&Fixed(Ok(first)), &path, Utc::now()).unwrap();
        assert_eq!(load(&path), Cached::Ready(written.clone()));

        assert!(refresh(&Fixed(Err("board down".into())), &path, Utc::now()).is_err());
        assert!(refresh(&Fixed(Ok(vec![])), &path, Utc::now()).is_err());
        assert_eq!(load(&path), Cached::Ready(written));
    }

    #[test]
    fn a_file_that_does_not_parse_is_unusable() {
        let dir = tempfile_dir();
        let path = dir.join(CACHE_FILE_NAME);
        std::fs::write(&path, "{not json").unwrap();
        assert!(matches!(load(&path), Cached::Unusable { .. }));
    }

    fn tempfile_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("board-projects-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
