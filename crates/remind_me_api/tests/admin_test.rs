//! `POST /api/admin/{verb}` (card #1696): only an admin-scoped key reaches it,
//! every verb is refused to read and read-write keys (the flat key
//! included), archive prune is a dry run unless told otherwise, and an
//! issued key's plaintext is in the response and nowhere on disk.

#[path = "../../remind_me_core/src/test_env.rs"]
mod test_env;

mod common;
use common::{call, Response, KEY};
use remind_me_api::ApiServer;
use remind_me_core::api_keys::{
    self, API_KEYS_FILE_ENV, SCOPE_ADMIN, SCOPE_READ, SCOPE_READ_WRITE,
};
use remind_me_core::remote::REMOTE_OAUTH_STATE_FILE_ENV;
use remind_me_core::wiki_fs::Wiki;
use remind_me_core::Database;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};

const VERBS: [&str; 5] = [
    "backup",
    "reindex",
    "archive-prune",
    "api-key",
    "revoke-clients",
];

fn env_lock() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// A server with scratch key and OAuth state files, and one key per scope.
struct Fixture {
    srv: ApiServer,
    root: PathBuf,
    keys_dir: PathBuf,
    read: String,
    read_write: String,
    admin: String,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let keys_dir =
            std::env::temp_dir().join(format!("rrm_admin_{}_{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&keys_dir);
        std::fs::create_dir_all(&keys_dir).unwrap();
        test_env::set_var(API_KEYS_FILE_ENV, keys_dir.join("api_keys.json"));
        test_env::set_var(
            REMOTE_OAUTH_STATE_FILE_ENV,
            keys_dir.join("oauth_state.json"),
        );
        let read = api_keys::create_key("r", SCOPE_READ).unwrap();
        let read_write = api_keys::create_key("rw", SCOPE_READ_WRITE).unwrap();
        let admin = api_keys::create_key("ops", SCOPE_ADMIN).unwrap();
        // On disk: a backup is written beside the database file.
        let root = keys_dir.join("server");
        std::fs::create_dir_all(&root).unwrap();
        let db = Database::open(root.join("remind_me.db")).unwrap();
        let srv = ApiServer::with_wiki(db, Wiki::new(&root)).with_api_key(Some(KEY.to_string()));
        Self {
            srv,
            root,
            keys_dir,
            read,
            read_write,
            admin,
        }
    }

    fn post(&self, verb: &str, key: &str, body: &str) -> Response {
        call(
            &self.srv,
            "POST",
            &format!("/api/admin/{verb}"),
            Some(&format!("Bearer {key}")),
            Some("application/json"),
            body,
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        test_env::remove_var(API_KEYS_FILE_ENV);
        test_env::remove_var(REMOTE_OAUTH_STATE_FILE_ENV);
        let _ = std::fs::remove_dir_all(&self.keys_dir);
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn every_verb_refuses_read_read_write_and_the_flat_key() {
    let _guard = env_lock();
    let fx = Fixture::new("refuse");
    for verb in VERBS {
        for key in [fx.read.as_str(), fx.read_write.as_str(), KEY] {
            let res = fx.post(verb, key, "{}");
            assert_eq!(
                res.status, 403,
                "{verb} let a non-admin key in: {}",
                res.body
            );
            assert!(res.body.contains("admin key"), "{}", res.body);
        }
        assert_eq!(fx.post(verb, "nonsense", "{}").status, 401, "{verb}");
        let anon = call(
            &fx.srv,
            "POST",
            &format!("/api/admin/{verb}"),
            None,
            Some("application/json"),
            "{}",
        );
        assert_eq!(anon.status, 401, "{verb}");
    }
}

#[test]
fn an_admin_key_runs_each_verb() {
    let _guard = env_lock();
    let fx = Fixture::new("run");
    for verb in [
        "backup",
        "reindex",
        "archive-prune",
        "api-key",
        "revoke-clients",
    ] {
        let res = fx.post(verb, &fx.admin, "{}");
        assert_eq!(res.status, 200, "{verb}: {}", res.body);
        let body = res.json();
        assert_eq!(body["verb"], verb);
        assert_eq!(body["ok"], true);
    }
    // An empty body reads as no arguments.
    assert_eq!(fx.post("backup", &fx.admin, "").status, 200);
}

#[test]
fn an_admin_key_still_passes_ordinary_routes() {
    let _guard = env_lock();
    let fx = Fixture::new("ordinary");
    let res = call(
        &fx.srv,
        "POST",
        "/api/memories",
        Some(&format!("Bearer {}", fx.admin)),
        Some("application/json"),
        r#"{"content":"written by an admin key"}"#,
    );
    assert!(res.status < 300, "{}", res.body);
}

#[test]
fn archive_prune_is_a_dry_run_by_default() {
    let _guard = env_lock();
    let fx = Fixture::new("prune");
    let body = fx.post("archive-prune", &fx.admin, "{}").json();
    assert_eq!(body["result"]["dry_run"], true, "{body}");
    let typo = fx.post("archive-prune", &fx.admin, r#"{"dry_run":"false"}"#);
    assert_eq!(typo.status, 400);
}

#[test]
fn an_issued_key_is_in_the_response_once_and_works() {
    let _guard = env_lock();
    let fx = Fixture::new("issue");
    let res = fx.post(
        "api-key",
        &fx.admin,
        r#"{"action":"issue","name":"laptop","scope":"read-write"}"#,
    );
    assert_eq!(res.status, 200, "{}", res.body);
    let result = &res.json()["result"];
    let key = result["key"].as_str().unwrap().to_string();
    assert_eq!(result["scope"], "read-write");
    let on_disk = std::fs::read_to_string(fx.keys_dir.join("api_keys.json")).unwrap();
    assert!(!on_disk.contains(&key), "the plaintext reached disk");

    // Listing names it, without the key.
    let list = fx.post("api-key", &fx.admin, r#"{"action":"list"}"#);
    assert!(list.body.contains("laptop") && !list.body.contains(&key));

    // It authenticates, as read-write: not on the admin route.
    assert_eq!(fx.post("backup", &key, "{}").status, 403);

    // Revoked, it stops working; revoking it again is a 404.
    let revoke = r#"{"action":"revoke","name":"laptop"}"#;
    assert_eq!(fx.post("api-key", &fx.admin, revoke).status, 200);
    assert_eq!(fx.post("api-key", &fx.admin, revoke).status, 404);
    let stats = call(
        &fx.srv,
        "GET",
        "/api/stats",
        Some(&format!("Bearer {key}")),
        None,
        "",
    );
    assert_eq!(stats.status, 401);
}

#[test]
fn an_admin_key_is_never_minted_over_http() {
    let _guard = env_lock();
    let fx = Fixture::new("mint");
    let res = fx.post(
        "api-key",
        &fx.admin,
        r#"{"action":"issue","name":"again","scope":"admin"}"#,
    );
    assert_eq!(res.status, 400, "{}", res.body);
    assert!(res.body.contains("on the host"));
    assert!(api_keys::list_keys().iter().all(|k| k.name != "again"));
}

#[test]
fn bad_calls_get_their_own_status() {
    let _guard = env_lock();
    let fx = Fixture::new("bad");
    assert_eq!(fx.post("self-update", &fx.admin, "{}").status, 404);
    assert_eq!(fx.post("backup", &fx.admin, "not json").status, 400);
    assert_eq!(
        fx.post("api-key", &fx.admin, r#"{"action":"issue"}"#)
            .status,
        400
    );
    let unknown_client = fx.post("revoke-clients", &fx.admin, r#"{"client_id":"nope"}"#);
    assert_eq!(unknown_client.status, 404, "{}", unknown_client.body);
    let get = call(
        &fx.srv,
        "GET",
        "/api/admin/backup",
        Some(&format!("Bearer {}", fx.admin)),
        None,
        "",
    );
    assert_eq!(get.status, 405);
    let _: Value = fx.post("revoke-clients", &fx.admin, "{}").json();
}
