//! The MCP admin group as verbs a caller names, for `POST /api/admin/{verb}`
//! (card #1696, pack Q65).
//!
//! Each verb runs the same core function its MCP tool runs: `backup` is
//! `remind_me_backup`, `reindex` is `remind_me_reindex`, `archive-prune` is
//! `remind_me_archive_prune`, `api-key` is `remind_me_api_key` and
//! `revoke-clients` is `remind_me_revoke_clients`. Parsing is separate from
//! running, so a malformed call is refused before anything is touched.
//!
//! Who may call these is the HTTP layer's business (an admin-scoped key);
//! nothing here checks it.

use crate::api_keys::{self, Scope};
use crate::db::Store;
use serde::Serialize;
use serde_json::{json, Value};
use std::fmt;

/// The verbs, as the route names them.
pub const VERBS: [&str; 5] = [
    "backup",
    "reindex",
    "archive-prune",
    "api-key",
    "revoke-clients",
];

/// One admin call, parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminVerb {
    Backup,
    Reindex,
    /// Deletes archived transcripts past the retention limits unless
    /// `dry_run`, which is the default: the destructive reading is the
    /// explicit one.
    ArchivePrune {
        dry_run: bool,
    },
    ApiKey(KeyAction),
    /// Lists the remote connector's OAuth clients, or revokes one.
    RevokeClients {
        client_id: Option<String>,
    },
}

/// What `api-key` does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyAction {
    List,
    Issue { name: String, scope: Scope },
    Revoke { name: String },
}

/// Why an admin call failed; each maps to one HTTP status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdminError {
    /// No such verb (404).
    UnknownVerb(String),
    /// Malformed arguments, or a refused name or scope (400).
    Invalid(String),
    /// The thing named does not exist (404).
    NotFound(String),
    /// The handler failed (500).
    Failed(String),
}

impl fmt::Display for AdminError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownVerb(m) | Self::Invalid(m) | Self::NotFound(m) | Self::Failed(m) => {
                f.write_str(m)
            }
        }
    }
}

impl std::error::Error for AdminError {}

fn failed(what: &str, e: impl fmt::Display) -> AdminError {
    AdminError::Failed(format!("{what}: {e}"))
}

/// An optional string argument: absent and null are `None`, blank is
/// `None`, any other type is refused.
fn opt_str(args: &Value, key: &str) -> Result<Option<String>, AdminError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.trim().to_string()).filter(|s| !s.is_empty())),
        Some(_) => Err(AdminError::Invalid(format!("`{key}` must be a string"))),
    }
}

fn required_str(args: &Value, key: &str) -> Result<String, AdminError> {
    opt_str(args, key)?.ok_or_else(|| AdminError::Invalid(format!("`{key}` is required")))
}

fn opt_bool(args: &Value, key: &str) -> Result<Option<bool>, AdminError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(AdminError::Invalid(format!(
            "`{key}` must be true or false"
        ))),
    }
}

impl AdminVerb {
    /// `verb` with its `args` (a JSON object, or null for none).
    pub fn parse(verb: &str, args: &Value) -> Result<Self, AdminError> {
        if !(args.is_object() || args.is_null()) {
            return Err(AdminError::Invalid(
                "the body must be a JSON object".to_string(),
            ));
        }
        match verb {
            "backup" => Ok(Self::Backup),
            "reindex" => Ok(Self::Reindex),
            "archive-prune" => Ok(Self::ArchivePrune {
                dry_run: opt_bool(args, "dry_run")?.unwrap_or(true),
            }),
            "api-key" => KeyAction::parse(args).map(Self::ApiKey),
            "revoke-clients" => Ok(Self::RevokeClients {
                client_id: opt_str(args, "client_id")?,
            }),
            other => Err(AdminError::UnknownVerb(format!(
                "unknown admin verb '{other}' (one of {})",
                VERBS.join(", ")
            ))),
        }
    }
}

impl KeyAction {
    fn parse(args: &Value) -> Result<Self, AdminError> {
        match opt_str(args, "action")?.as_deref().unwrap_or("list") {
            "list" => Ok(Self::List),
            "issue" => {
                let raw = opt_str(args, "scope")?;
                let raw = raw.as_deref().unwrap_or(api_keys::SCOPE_READ);
                let scope = Scope::parse_known(raw).ok_or_else(|| {
                    AdminError::Invalid(format!(
                        "scope must be one of {:?}, got '{raw}'",
                        api_keys::SCOPES
                    ))
                })?;
                Ok(Self::Issue {
                    name: required_str(args, "name")?,
                    scope,
                })
            }
            "revoke" => Ok(Self::Revoke {
                name: required_str(args, "name")?,
            }),
            other => Err(AdminError::Invalid(format!(
                "unknown api-key action '{other}' (list, issue or revoke)"
            ))),
        }
    }
}

/// A key just issued. `key` is the plaintext, readable only here: the store
/// keeps its hash.
#[derive(Debug, Clone, Serialize)]
pub struct IssuedKey {
    pub name: String,
    pub scope: Scope,
    pub key: String,
    pub notice: &'static str,
}

const ISSUED_NOTICE: &str = "This is the only time this key is shown: only its hash is stored. \
Copy it now; if it is lost, revoke it and issue another.";

/// Run `verb`. The answer is the same JSON the matching MCP tool returns.
pub fn run(store: &Store<'_>, verb: &AdminVerb) -> Result<Value, AdminError> {
    match verb {
        AdminVerb::Backup => crate::backup::create_backup(store, "manual")
            .map_err(|e| failed("backup", e))
            .map(to_json),
        AdminVerb::Reindex => crate::vectors::reindex(store)
            .map_err(|e| failed("reindex", e))
            .map(to_json),
        AdminVerb::ArchivePrune { dry_run } => crate::archive::prune(store, *dry_run)
            .map_err(|e| failed("archive prune", e))
            .map(to_json),
        AdminVerb::ApiKey(action) => run_key(action),
        AdminVerb::RevokeClients { client_id } => run_clients(client_id.as_deref()),
    }
}

fn to_json(value: impl Serialize) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

fn key_err(e: api_keys::ApiKeyError) -> AdminError {
    match e {
        api_keys::ApiKeyError::Invalid(m) => AdminError::Invalid(m),
        api_keys::ApiKeyError::Io(m) => AdminError::Failed(m),
    }
}

fn run_key(action: &KeyAction) -> Result<Value, AdminError> {
    match action {
        KeyAction::List => Ok(json!({ "keys": api_keys::list_keys() })),
        KeyAction::Issue { name, scope } => {
            let key = api_keys::create_key(name, scope.as_str()).map_err(key_err)?;
            Ok(to_json(IssuedKey {
                name: name.clone(),
                scope: *scope,
                key,
                notice: ISSUED_NOTICE,
            }))
        }
        KeyAction::Revoke { name } => match api_keys::revoke_key(name).map_err(key_err)? {
            true => Ok(json!({ "status": "revoked", "name": name })),
            false => Err(AdminError::NotFound(format!(
                "no API key named '{name}'; nothing was revoked"
            ))),
        },
    }
}

fn run_clients(client_id: Option<&str>) -> Result<Value, AdminError> {
    let store = crate::remote::OAuthStateStore::new(crate::remote::oauth_state_file_path());
    let Some(client_id) = client_id else {
        return Ok(json!({
            "clients": store.list_clients().iter().map(crate::remote::oauth_client_json).collect::<Vec<_>>(),
            "state_file": store.path().to_string_lossy(),
        }));
    };
    match store.revoke_client(client_id) {
        Ok(Some(summary)) => {
            let mut body = crate::remote::oauth_revoke_json(&summary);
            body["status"] = json!("revoked");
            Ok(body)
        }
        Ok(None) => Err(AdminError::NotFound(format!(
            "unknown client_id: {client_id}"
        ))),
        // The client exists and is still authorized: never report it revoked.
        Err(e) => Err(AdminError::Failed(format!(
            "could not persist revocation for {client_id}: {e}; the client remains authorized"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(verb: &str, args: Value) -> Result<AdminVerb, AdminError> {
        AdminVerb::parse(verb, &args)
    }

    #[test]
    fn every_listed_verb_parses_with_no_arguments() {
        for verb in VERBS {
            assert!(parse(verb, Value::Null).is_ok(), "{verb}");
        }
    }

    #[test]
    fn an_unknown_verb_is_refused_by_name() {
        let e = parse("self-update", json!({})).unwrap_err();
        assert!(matches!(e, AdminError::UnknownVerb(ref m) if m.contains("self-update")));
    }

    #[test]
    fn archive_prune_is_a_dry_run_unless_told_otherwise() {
        assert_eq!(
            parse("archive-prune", json!({})).unwrap(),
            AdminVerb::ArchivePrune { dry_run: true }
        );
        assert_eq!(
            parse("archive-prune", json!({ "dry_run": false })).unwrap(),
            AdminVerb::ArchivePrune { dry_run: false }
        );
        // A string "false" is a typo, not a request to delete.
        assert!(matches!(
            parse("archive-prune", json!({ "dry_run": "false" })),
            Err(AdminError::Invalid(_))
        ));
    }

    #[test]
    fn api_key_defaults_to_list_and_issue_defaults_to_read() {
        assert_eq!(
            parse("api-key", json!({})).unwrap(),
            AdminVerb::ApiKey(KeyAction::List)
        );
        assert_eq!(
            parse("api-key", json!({ "action": "issue", "name": "laptop" })).unwrap(),
            AdminVerb::ApiKey(KeyAction::Issue {
                name: "laptop".into(),
                scope: Scope::Read
            })
        );
        assert_eq!(
            parse(
                "api-key",
                json!({ "action": "issue", "name": "ops", "scope": "admin" })
            )
            .unwrap(),
            AdminVerb::ApiKey(KeyAction::Issue {
                name: "ops".into(),
                scope: Scope::Admin
            })
        );
    }

    #[test]
    fn api_key_refuses_a_missing_name_and_an_unknown_scope() {
        for args in [
            json!({ "action": "issue" }),
            json!({ "action": "issue", "name": "  " }),
            json!({ "action": "issue", "name": "x", "scope": "root" }),
            json!({ "action": "revoke" }),
            json!({ "action": "rotate", "name": "x" }),
            json!({ "action": 1 }),
        ] {
            assert!(
                matches!(parse("api-key", args.clone()), Err(AdminError::Invalid(_))),
                "{args}"
            );
        }
    }

    #[test]
    fn a_body_that_is_not_an_object_is_refused() {
        assert!(matches!(
            parse("backup", json!([1])),
            Err(AdminError::Invalid(_))
        ));
    }

    #[test]
    fn revoke_clients_reads_a_blank_id_as_list() {
        assert_eq!(
            parse("revoke-clients", json!({ "client_id": "" })).unwrap(),
            AdminVerb::RevokeClients { client_id: None }
        );
        assert_eq!(
            parse("revoke-clients", json!({ "client_id": "c1" })).unwrap(),
            AdminVerb::RevokeClients {
                client_id: Some("c1".into())
            }
        );
    }
}
