use super::{client_identity, forwarded_caller, CALLER_META_KEY};
use serde_json::{json, Value};

fn parse(params: serde_json::Value) -> Option<String> {
    client_identity(&json!({ "method": "initialize", "params": params }))
}

#[test]
fn name_and_version_are_joined() {
    // Both, because "which agent" and "which build of it" are different
    // questions and the interesting difference is often between releases.
    assert_eq!(
        parse(json!({ "clientInfo": { "name": "claude-code", "version": "2.1.0" } })),
        Some("claude-code/2.1.0".to_string())
    );
}

#[test]
fn a_missing_version_still_yields_the_name() {
    assert_eq!(
        parse(json!({ "clientInfo": { "name": "claude-code" } })),
        Some("claude-code".to_string())
    );
    assert_eq!(
        parse(json!({ "clientInfo": { "name": "claude-code", "version": "  " } })),
        Some("claude-code".to_string())
    );
}

#[test]
fn nothing_usable_yields_none_rather_than_an_empty_client() {
    // `None` matters: it makes `configured_client` fall through to the
    // configured value. An empty string would be recorded as the client
    // and would outrank a correctly-set REMIND_ME_CLIENT.
    assert_eq!(parse(json!({})), None);
    assert_eq!(parse(json!({ "clientInfo": {} })), None);
    assert_eq!(parse(json!({ "clientInfo": { "name": "" } })), None);
    assert_eq!(parse(json!({ "clientInfo": { "name": "   " } })), None);
    assert_eq!(parse(json!({ "clientInfo": { "name": 42 } })), None);
    // A handshake with no params at all must not panic.
    assert_eq!(client_identity(&json!({ "method": "initialize" })), None);
}

#[test]
fn a_forwarded_caller_is_named_null_or_absent() {
    let line = |meta: Value| {
        json!({ "method": "tools/call", "params": { "name": "x", "_meta": meta } }).to_string()
    };
    assert_eq!(
        forwarded_caller(&line(json!({ CALLER_META_KEY: "claude-ai/1.0" }))),
        Some(Some("claude-ai/1.0".to_string()))
    );
    // Null is a caller that named nobody: still a decision, so the
    // connection's handshake must not stand in for it.
    assert_eq!(
        forwarded_caller(&line(json!({ CALLER_META_KEY: null }))),
        Some(None)
    );
    assert_eq!(forwarded_caller(&line(json!({}))), None);
    assert_eq!(forwarded_caller(r#"{"method":"tools/list"}"#), None);
}
