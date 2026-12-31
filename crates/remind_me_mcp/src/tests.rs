use super::*;
use std::sync::Mutex;

thread_local! {
    /// Set by [`handler_view`]: `tools/list` returns every handler under
    /// its own name, for the tests that check a handler's declared schema
    /// rather than the public surface built from it.
    pub(super) static HANDLER_VIEW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Switch this test's thread to the handler view until the guard drops.
fn handler_view() -> impl Drop {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            HANDLER_VIEW.with(|v| v.set(false));
        }
    }
    HANDLER_VIEW.with(|v| v.set(true));
    Reset
}

/// Held by every test that reads or sets `REMIND_ME_EMBEDDING_BACKEND`
/// (a process-global env var), **and by every test that calls
/// `remind_me_server_status`**: that tool's `embeddings` override
/// (`#90`) runs `embedder::embedding_status`, a live probe of whatever
/// backend the env names, through a process-global availability cache
/// whose lock is released during the network round trip. A status call
/// racing a test that has pointed the env at a one-shot fake daemon can
/// therefore consume that daemon's single connection, or record a
/// failed probe in the cache under the same fingerprint, and make the
/// other test's "active" assertion fail. Same convention as
/// `remind_me_core`'s own `sync_test.rs`/`status_test.rs` `ENV_LOCK`.
///
/// The lock alone cannot isolate a test that *installs* a backend:
/// `remind_me_add` and `remind_me_search` reach the same probe and are
/// called by tests that have no reason to take it. The one test that
/// installs a live configuration therefore runs in a child process
/// instead (`run_in_child`), and the parent never sets those variables.
static ENV_LOCK: Mutex<()> = Mutex::new(());

/// A fake Ollama daemon for exactly one embedding probe: accepts one
/// connection, reads the whole request (head and `Content-Length`
/// body), answers with a two-dimensional embedding and closes. One
/// overall `deadline` bounds every step: the accept loop, each read
/// (its timeout is the time remaining) and the write. A probe that
/// never arrives or stalls fails with a reason instead of hanging the
/// thread; the caller's own deadline bounds the `join`.
fn fake_ollama_once(
    listener: std::net::TcpListener,
    deadline: std::time::Duration,
) -> std::thread::JoinHandle<Result<(), String>> {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};
    std::thread::spawn(move || {
        let started = Instant::now();
        let remaining = |what: &str| -> Result<Duration, String> {
            deadline
                .checked_sub(started.elapsed())
                .filter(|d| !d.is_zero())
                .ok_or_else(|| format!("deadline {deadline:?} passed before {what}"))
        };

        listener
            .set_nonblocking(true)
            .map_err(|e| format!("set_nonblocking: {e}"))?;
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    remaining("a probe connected")?;
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => return Err(format!("accept: {e}")),
            }
        };
        stream
            .set_nonblocking(false)
            .map_err(|e| format!("set_blocking: {e}"))?;

        // Read the head, then exactly the declared body, so the response
        // never races the client's own write. Every read is bounded by
        // the time left on the overall deadline.
        let mut raw = Vec::new();
        let mut chunk = [0u8; 4096];
        let mut read_some = |raw: &mut Vec<u8>, what: &str| -> Result<(), String> {
            stream
                .set_read_timeout(Some(remaining(what)?))
                .map_err(|e| format!("set_read_timeout: {e}"))?;
            let n = stream
                .read(&mut chunk)
                .map_err(|e| format!("reading {what}: {e}"))?;
            if n == 0 {
                return Err(format!("client closed before {what} completed"));
            }
            raw.extend_from_slice(&chunk[..n]);
            Ok(())
        };
        let head_end = loop {
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
            read_some(&mut raw, "the request head")?;
        };
        let head = String::from_utf8_lossy(&raw[..head_end]).to_string();
        let content_length: usize = head
            .lines()
            .find_map(|l| {
                let (name, value) = l.split_once(':')?;
                name.trim()
                    .eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse().ok())
                    .flatten()
            })
            .unwrap_or(0);
        while raw.len() - head_end < content_length {
            read_some(&mut raw, "the request body")?;
        }

        let body = serde_json::json!({ "embeddings": [[1.0, 0.0]] }).to_string();
        let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
        stream
            .set_write_timeout(Some(remaining("the response write")?))
            .map_err(|e| format!("set_write_timeout: {e}"))?;
        stream
            .write_all(response.as_bytes())
            .map_err(|e| format!("writing response: {e}"))?;
        Ok(())
    })
}

/// Selects the one scenario this test binary runs in child mode: the
/// environment-mutating active-embeddings fixture below.
const CHILD_SCENARIO_VAR: &str = "REMIND_ME_MCP_TEST_CHILD_SCENARIO";

/// Attempts to terminate `child` and reap it within `deadline`, polling
/// rather than blocking so a hung child cannot hang the parent, and
/// returns a description that says plainly when cleanup did not succeed.
fn terminate_child(child: &mut std::process::Child, deadline: std::time::Duration) -> String {
    let kill = child.kill();
    let started = std::time::Instant::now();
    let reaped = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(Some(status)),
            Ok(None) if started.elapsed() >= deadline => break Ok(None),
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(10)),
            Err(e) => break Err(e),
        }
    };
    match (kill, reaped) {
        (Ok(()), Ok(Some(status))) => format!("child killed and reaped ({status})"),
        (Ok(()), Ok(None)) => {
            format!("child killed but NOT reaped within {deadline:?}; it may still be running")
        }
        (Ok(()), Err(e)) => {
            format!("child killed but polling failed: {e}; it may still be running")
        }
        (Err(k), Ok(Some(status))) => {
            format!("kill failed ({k}) but the child exited ({status})")
        }
        (Err(k), Ok(None)) => {
            format!("kill FAILED ({k}) and the child is still running after {deadline:?}")
        }
        (Err(k), Err(w)) => {
            format!("kill FAILED ({k}) and polling failed ({w}); the child may still be running")
        }
    }
}

/// Runs `test_name`'s body in a child process (this same test binary,
/// re-executed with `CHILD_SCENARIO_VAR` set) and asserts it exits
/// cleanly within `deadline`. The parent process never installs the
/// scenario's environment, so no other test in this binary, however it
/// reaches the embedding probe, can observe it or consume its fixture.
/// Returns `true` in the child, after running `body`.
fn run_in_child(test_name: &str, deadline: std::time::Duration, body: fn()) -> bool {
    use std::process::{Command, Stdio};
    if std::env::var(CHILD_SCENARIO_VAR).as_deref() == Ok(test_name) {
        body();
        return true;
    }
    let exe = std::env::current_exe().expect("locate the running test binary");
    let mut child = Command::new(exe)
        .args([
            "--exact",
            &format!("tests::{test_name}"),
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD_SCENARIO_VAR, test_name)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn child test process");
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let output = child.wait_with_output().expect("collect child output");
                let stderr = String::from_utf8_lossy(&output.stderr);
                assert!(
                    status.success(),
                    "child `{test_name}` failed ({status}):\n{stderr}"
                );
                return false;
            }
            Ok(None) => {}
            Err(poll_error) => {
                let cleanup = terminate_child(&mut child, std::time::Duration::from_secs(5));
                panic!("polling child `{test_name}` failed: {poll_error}; {cleanup}");
            }
        }
        if started.elapsed() > deadline {
            let cleanup = terminate_child(&mut child, std::time::Duration::from_secs(5));
            panic!("child `{test_name}` exceeded {deadline:?}; {cleanup}");
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[test]
fn a_panicking_handler_produces_an_internal_error_response_instead_of_unwinding() {
    let resp = dispatch_line_catching_panics(
        r#"{"jsonrpc":"2.0","id":42,"method":"whatever"}"#,
        |_line| panic!("simulated handler panic"),
    )
    .unwrap();
    assert_eq!(resp["jsonrpc"], "2.0");
    assert_eq!(resp["id"], 42);
    assert_eq!(resp["error"]["code"], -32603);
}

#[test]
fn a_panicking_handler_on_unparseable_input_gets_the_fallback_id() {
    let resp =
        dispatch_line_catching_panics("not even json", |_line| panic!("simulated panic")).unwrap();
    assert_eq!(resp["id"], 1);
    assert_eq!(resp["error"]["code"], -32603);
}

#[test]
fn a_non_panicking_handler_passes_its_response_through_unchanged() {
    let resp = dispatch_line_catching_panics(r#"{"id":7}"#, |_line| {
        Some(json!({ "jsonrpc": "2.0", "id": 7, "result": {} }))
    });
    assert_eq!(
        resp,
        Some(json!({ "jsonrpc": "2.0", "id": 7, "result": {} }))
    );
}

#[test]
fn a_non_panicking_handler_that_returns_none_passes_none_through() {
    // Matches notifications, which `handle_request` also answers with
    // `None` -- the stdio loop must not synthesize a response for them.
    let resp =
        dispatch_line_catching_panics(r#"{"method":"notifications/initialized"}"#, |_line| None);
    assert_eq!(resp, None);
}

#[test]
fn a_caught_panic_while_holding_the_db_lock_still_leaves_it_usable() {
    // What makes catching the panic here safe rather than merely quiet:
    // unwinding through a held `db.store()` guard runs its destructor the
    // same as any other scope exit, and `parking_lot::Mutex` (unlike
    // `std::sync::Mutex`) never poisons on that unwind -- so the lock is
    // free again by the time `catch_unwind` returns. A synthetic panic
    // stands in for whatever future bug in `handle_request` would
    // trigger this for real, since no request panics through real
    // dispatch today.
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    let resp = dispatch_line_catching_panics(r#"{"id":1}"#, |_line| {
        let _guard = server.db.store();
        panic!("simulated panic while a connection guard is live")
    });
    assert_eq!(resp.unwrap()["error"]["code"], -32603);

    let ping = json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" });
    let resp = server.handle_request(&ping.to_string()).unwrap();
    assert_eq!(resp["result"], json!({ "resultType": "complete" }));
}

#[test]
fn test_mcp_initialize_dynamic_version() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    let req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2026-07-28"
        }
    });
    let resp = server.handle_request(&req.to_string()).unwrap();
    assert_eq!(resp["result"]["protocolVersion"], "2026-07-28");
    assert_eq!(resp["result"]["capabilities"]["tools"]["listChanged"], true);
}

/// A `2026-07-28` client requires `resultType` on every result, and a
/// server that echoes that version in `initialize` has promised it.
/// Before this stamp every tool call was rejected by such a client as
/// malformed — the symptom that motivated it. Every method that answers
/// with a `result` carries the member; a JSON-RPC `error` does not.
#[test]
fn every_result_carries_result_type_complete() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    let with_result = [
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize",
                    "params": { "protocolVersion": "2026-07-28" } }),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }),
        json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/list" }),
        json!({ "jsonrpc": "2.0", "id": 4, "method": "resources/list" }),
        json!({ "jsonrpc": "2.0", "id": 5, "method": "resources/read",
                    "params": { "uri": "memory://stats" } }),
        json!({ "jsonrpc": "2.0", "id": 6, "method": "prompts/list" }),
        json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/call",
                    "params": { "name": "remind_me_add",
                                "arguments": { "content": "resultType is required" } } }),
        // A tool execution error is still a result, not a JSON-RPC error.
        json!({ "jsonrpc": "2.0", "id": 8, "method": "tools/call",
                    "params": { "name": "remind_me_get",
                                "arguments": { "memory_id": "mem_missing" } } }),
    ];
    for req in with_result {
        let resp = server.handle_request(&req.to_string()).unwrap();
        assert_eq!(
            resp["result"]["resultType"], "complete",
            "{} must answer with resultType: complete — got {resp}",
            req["method"]
        );
    }
    let error_req = json!({ "jsonrpc": "2.0", "id": 9, "method": "no/such/method" });
    let resp = server.handle_request(&error_req.to_string()).unwrap();
    assert!(resp.get("result").is_none(), "{resp}");
    assert_eq!(resp["error"]["code"], -32601);

    // A result that already names its type is left alone.
    let mut interim = json!({ "jsonrpc": "2.0", "id": 10,
                                  "result": { "resultType": "input_required" } });
    stamp_result_type(&mut interim);
    assert_eq!(interim["result"]["resultType"], "input_required");
}

fn call(server: &McpServer, name: &str, args: Value) -> Value {
    let req = json!({
        "jsonrpc": "2.0", "id": 9, "method": "tools/call",
        "params": { "name": name, "arguments": args }
    });
    server.handle_request(&req.to_string()).unwrap()["result"].clone()
}

fn text_of(result: &Value) -> String {
    result["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

/// Add `content` and return its id.
fn add(server: &McpServer, content: &str) -> String {
    let added = call(server, "remind_me_add", json!({ "content": content }));
    serde_json::from_str::<Value>(&text_of(&added)).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string()
}

fn long_body(tail: &str) -> String {
    format!("Compactness {} {tail}", "filler ".repeat(60))
}

#[test]
fn search_is_compact_by_default() {
    let server = McpServer::new(Database::open_in_memory().unwrap());
    let id = add(&server, &long_body("ENDMARK"));

    let text = text_of(&call(
        &server,
        "remind_me_search",
        json!({ "query": "Compactness" }),
    ));
    assert!(text.contains(&format!("- `{id}` · ")), "{text}");
    assert!(text.contains('…'), "{text}");
    assert!(!text.contains("ENDMARK"), "compact must not carry the body");

    let full = text_of(&call(
        &server,
        "remind_me_search",
        json!({ "query": "Compactness", "detail": "full" }),
    ));
    assert!(full.contains("ENDMARK"), "{full}");
}

#[test]
fn compact_json_carries_a_snippet_not_the_memory() {
    let server = McpServer::new(Database::open_in_memory().unwrap());
    let id = add(&server, &long_body("ENDMARK"));

    let res = call(
        &server,
        "remind_me_search",
        json!({ "query": "Compactness", "response_format": "json" }),
    );
    let res: Value = serde_json::from_str(&text_of(&res)).unwrap();
    let hit = &res["memories"][0];
    assert_eq!(hit["id"], id.as_str());
    assert!(hit["snippet"].as_str().unwrap().starts_with("Compactness"));
    assert!(hit.get("memory").is_none(), "{hit}");
    assert_eq!(res["trimmed"], 0);
}

#[test]
fn a_blank_query_with_a_window_searches_and_keeps_its_shaping_options() {
    let server = McpServer::new(Database::open_in_memory().unwrap());
    let id = add(&server, &long_body("ENDMARK"));
    let windowed = |extra: Value| {
        let mut args = json!({ "query": "", "since": "1h" });
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        call(&server, "remind_me_search", args)
    };

    let compact = text_of(&windowed(json!({})));
    assert!(compact.contains(&format!("- `{id}` · ")), "{compact}");
    assert!(
        !compact.contains("ENDMARK"),
        "compact must not carry the body"
    );

    let full = windowed(json!({ "detail": "full" }));
    assert!(full.get("isError").is_none(), "{}", text_of(&full));
    assert!(text_of(&full).contains("ENDMARK"), "{}", text_of(&full));

    add(&server, &long_body("second"));
    let tight = text_of(&windowed(json!({ "detail": "full", "token_budget": 100 })));
    assert!(tight.contains("Trimmed:"), "{tight}");

    let future = windowed(json!({ "since": "2999-01-01T00:00:00Z" }));
    assert!(
        text_of(&future).contains("No memories"),
        "{}",
        text_of(&future)
    );

    // No `query` at all: the window alone still lists.
    for bound in [
        json!({ "since": "1h" }),
        json!({ "until": "2999-01-01T00:00:00Z" }),
    ] {
        let listed = call(&server, "remind_me_search", bound.clone());
        assert!(
            listed.get("isError").is_none(),
            "{bound}: {}",
            text_of(&listed)
        );
        assert!(
            text_of(&listed).contains(&id),
            "{bound}: {}",
            text_of(&listed)
        );
    }
}

#[test]
fn a_window_leaves_dialogs_out_unless_asked_and_falls_back_to_them() {
    let server = McpServer::new(Database::open_in_memory().unwrap());
    let add_in = |content: &str, category: &str| {
        call(
            &server,
            "remind_me_add",
            json!({ "content": content, "category": category }),
        );
    };
    let window = |extra: Value| {
        let mut args = json!({ "since": "1h" });
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        text_of(&call(&server, "remind_me_search", args))
    };

    add_in("Gamma dialog turn", "dialog");
    let fallback = window(json!({}));
    assert!(fallback.contains("Gamma dialog turn"), "{fallback}");
    assert!(fallback.contains("Raw sessions"), "{fallback}");

    add_in("Gamma refined fact", "fact");
    let refined = window(json!({}));
    assert!(refined.contains("Gamma refined fact"), "{refined}");
    assert!(!refined.contains("Gamma dialog turn"), "{refined}");

    let raw = window(json!({ "include_raw": true }));
    assert!(raw.contains("Gamma refined fact"), "{raw}");
    assert!(
        raw.contains("Gamma dialog turn"),
        "include_raw was dropped: {raw}"
    );
}

#[test]
fn search_finds_a_task_link_by_kind_or_by_its_uuid_alone() {
    let server = McpServer::new(Database::open_in_memory().unwrap());
    let uuid = "0b9f2c1e-4d3a-4e5f-9a6b-7c8d9e0f1a2b";
    let id = add(&server, &format!("Blocked on tick:{uuid} landing first"));
    add(&server, "No task here");

    for lookup in [
        json!({ "reference_kind": "task" }),
        json!({ "reference": uuid }),
        json!({ "reference": uuid, "reference_kind": "task" }),
    ] {
        let found = call(&server, "remind_me_search", lookup.clone());
        let text = text_of(&found);
        assert!(found.get("isError").is_none(), "{lookup}: {text}");
        assert!(text.contains(&id), "{lookup}: {text}");
        assert!(!text.contains("No task here"), "{lookup}: {text}");
    }
}

#[test]
fn a_window_narrows_by_what_it_applies_and_refuses_what_it_does_not() {
    let server = McpServer::new(Database::open_in_memory().unwrap());
    for (content, category, tag) in [
        ("Alpha window", "fact", "wanted"),
        ("Beta window", "note", "other"),
    ] {
        call(
            &server,
            "remind_me_add",
            json!({ "content": content, "category": category, "tags": [tag] }),
        );
    }

    for narrowing in [
        json!({ "since": "1h", "category": "fact" }),
        json!({ "query": "", "since": "1h", "tags": ["wanted"] }),
    ] {
        let narrowed = call(&server, "remind_me_search", narrowing.clone());
        let text = text_of(&narrowed);
        assert!(narrowed.get("isError").is_none(), "{narrowing}: {text}");
        assert!(text.contains("Alpha window"), "{narrowing}: {text}");
        assert!(
            !text.contains("Beta window"),
            "{narrowing} was dropped: {text}"
        );
    }

    for unapplied in [
        json!({ "since": "1h", "source": "chat" }),
        json!({ "since": "1h", "offset": 1 }),
    ] {
        let refused = call(&server, "remind_me_search", unapplied.clone());
        assert_eq!(refused["isError"], true, "{unapplied} was silently dropped");
        assert!(
            text_of(&refused).contains("list that window"),
            "{unapplied}"
        );
    }
}

#[test]
fn a_search_without_a_query_lists_under_its_filters_and_refuses_ranking_options() {
    let server = McpServer::new(Database::open_in_memory().unwrap());
    for (content, category) in [("Alpha listing", "fact"), ("Beta listing", "note")] {
        call(
            &server,
            "remind_me_add",
            json!({ "content": content, "category": category }),
        );
    }

    let listed = call(
        &server,
        "remind_me_search",
        json!({ "query": "", "category": "fact" }),
    );
    let text = text_of(&listed);
    assert!(listed.get("isError").is_none(), "{text}");
    assert!(text.contains("Alpha listing"), "{text}");
    assert!(
        !text.contains("Beta listing"),
        "category filter was dropped: {text}"
    );

    for shaped in [
        json!({ "detail": "full" }),
        json!({ "token_budget": 10 }),
        json!({ "include_expired": true }),
        json!({ "min_confidence": 0.9 }),
        json!({ "min_vitality": 0.5 }),
    ] {
        let refused = call(&server, "remind_me_search", shaped.clone());
        assert_eq!(refused["isError"], true, "{shaped} was silently dropped");
        assert!(text_of(&refused).contains("without `query`"), "{shaped}");
    }
}

#[test]
fn a_trimmed_search_names_the_dropped_ids_and_get_fetches_them() {
    let server = McpServer::new(Database::open_in_memory().unwrap());
    for i in 0..3 {
        add(&server, &long_body(&i.to_string()));
    }
    let search = |format: &str| {
        text_of(&call(
            &server,
            "remind_me_search",
            json!({ "query": "Compactness", "detail": "full", "token_budget": 100, "response_format": format }),
        ))
    };

    let res: Value = serde_json::from_str(&search("json")).unwrap();
    let dropped = res["trimmed_ids"].as_array().unwrap().clone();
    assert_eq!(dropped.len(), 2, "{res}");

    let text = search("markdown");
    assert!(text.contains("remind_me_get"), "{text}");
    for id in &dropped {
        assert!(
            text.contains(&format!("`{}`", id.as_str().unwrap())),
            "{text}"
        );
    }

    let got = call(
        &server,
        "remind_me_get",
        json!({ "memory_ids": [dropped[0], dropped[1], "mem_missing"] }),
    );
    let got: Value = serde_json::from_str(&text_of(&got)).unwrap();
    assert_eq!(got["memories"].as_array().unwrap().len(), 2, "{got}");
    assert_eq!(got["missing"], json!(["mem_missing"]));
}

#[test]
fn get_rejects_bad_memory_ids() {
    let server = McpServer::new(Database::open_in_memory().unwrap());
    let too_many: Vec<String> = (0..=GET_IDS_MAX).map(|i| format!("m{i}")).collect();
    for args in [
        json!({ "memory_ids": [] }),
        json!({ "memory_ids": too_many }),
        json!({ "memory_ids": [1] }),
        json!({ "memory_ids": "m1" }),
        json!({ "memory_ids": ["m1"], "memory_id": "m1" }),
    ] {
        assert_eq!(
            call(&server, "remind_me_get", args.clone())["isError"],
            true,
            "{args}"
        );
    }
}

#[test]
fn every_handler_is_a_public_tool_or_an_alias_and_every_alias_has_a_handler() {
    use remind_me_core::tool_profiles::{group_of, replacement, ALIASES};
    let _handlers = handler_view();
    let server = McpServer::new(Database::open_in_memory().unwrap());
    let req = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let resp = server.handle_request(&req.to_string()).unwrap();
    let handlers: Vec<String> = resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect();

    // A handler in neither table would be unreachable under any narrowed
    // profile and missing from the public list: a tool nobody can find.
    for handler in &handlers {
        assert!(
            group_of(handler).is_some(),
            "{handler} is neither a public tool nor an alias"
        );
    }
    for (old, _) in ALIASES {
        assert!(
            handlers.iter().any(|h| h == old),
            "alias {old} has no handler"
        );
        assert!(replacement(old).is_some());
    }
}

#[test]
fn test_crud_tools_are_registered() {
    let _handlers = handler_view();
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    let req = json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/list" });
    let resp = server.handle_request(&req.to_string()).unwrap();
    let names: Vec<&str> = resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();

    for expected in [
        "remind_me_list",
        "remind_me_update",
        "remind_me_delete",
        "remind_me_session_timeline",
    ] {
        assert!(names.contains(&expected), "{} not in tools/list", expected);
    }
}

#[test]
fn a_reference_search_leaves_out_sensitive_memories_unless_asked() {
    let server = McpServer::new(Database::open_in_memory().unwrap());
    call(
        &server,
        "remind_me_add",
        json!({ "content": "Open note on o/r#77" }),
    );
    call(
        &server,
        "remind_me_add",
        json!({ "content": "Private note on o/r#77", "sensitive": true }),
    );
    let found = |args: Value| {
        let result = call(&server, "remind_me_search", args);
        serde_json::from_str::<Value>(&text_of(&result)).unwrap()
    };

    let plain = found(json!({ "reference": "o/r#77" }));
    assert_eq!(plain["count"], 1, "{plain}");
    assert!(!plain.to_string().contains("Private"), "{plain}");
    let all = found(json!({ "reference": "o/r#77", "include_sensitive": true }));
    assert_eq!(all["count"], 2, "{all}");

    let scoped = call(
        &server,
        "remind_me_search",
        json!({ "reference": "o/r#77", "project": "elsewhere" }),
    );
    assert_eq!(
        scoped["isError"], true,
        "a scope it cannot honour is refused"
    );
}

#[test]
fn the_published_get_schema_does_not_require_a_memory_id() {
    // `capture_id` alone is a complete call, so the merged tool cannot
    // require `memory_id`.
    let server = McpServer::new(Database::open_in_memory().unwrap());
    let req = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let resp = server.handle_request(&req.to_string()).unwrap();
    let get = resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "remind_me_get")
        .cloned()
        .unwrap();
    assert!(get["inputSchema"].get("required").is_none(), "{get}");
    assert!(get["inputSchema"]["properties"]["capture_id"].is_object());
}

#[test]
fn references_tool_is_registered_and_reverse_lookup_works() {
    let _handlers = handler_view();
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    let req = json!({ "jsonrpc": "2.0", "id": 4, "method": "tools/list" });
    let resp = server.handle_request(&req.to_string()).unwrap();
    let names: Vec<&str> = resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"remind_me_references"));

    let added = call(
        &server,
        "remind_me_add",
        json!({ "content": "Shipped o/r#321 in 3ac9f797" }),
    );
    let id = serde_json::from_str::<Value>(&text_of(&added)).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    let by_value = call(
        &server,
        "remind_me_references",
        json!({ "value": "o/r#321" }),
    );
    let found: Value = serde_json::from_str(&text_of(&by_value)).unwrap();
    assert_eq!(found["count"], 1, "{found}");
    assert_eq!(found["references"][0]["memory_id"], id.as_str());
    assert_eq!(found["references"][0]["memory"]["id"], id.as_str());

    let by_memory = call(&server, "remind_me_references", json!({ "memory_id": id }));
    let found: Value = serde_json::from_str(&text_of(&by_memory)).unwrap();
    assert_eq!(found["count"], 2, "{found}");

    let none = call(&server, "remind_me_references", json!({}));
    assert_eq!(none["isError"], true);

    let got = call(&server, "remind_me_get", json!({ "memory_id": id }));
    let got: Value = serde_json::from_str(&text_of(&got)).unwrap();
    assert_eq!(got["references"].as_array().unwrap().len(), 2);

    let searched = call(
        &server,
        "remind_me_search",
        json!({ "query": "Shipped", "response_format": "json", "detail": "full" }),
    );
    let searched: Value = serde_json::from_str(&text_of(&searched)).unwrap();
    assert_eq!(
        searched["memories"][0]["memory"]["references"]
            .as_array()
            .unwrap()
            .len(),
        2,
        "{searched}"
    );
    let md = call(
        &server,
        "remind_me_search",
        json!({ "query": "Shipped", "detail": "full" }),
    );
    assert!(
        text_of(&md).contains("refs: commit:3ac9f797, issue:o/r#321"),
        "{}",
        text_of(&md)
    );
}

#[test]
fn capture_transcript_stores_one_capture_per_session_with_the_callers_context() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    let line = |text: &str| {
        json!({"type": "user", "sessionId": "cloud-1", "cwd": "/nowhere/here",
                   "message": {"role": "user", "content": text}})
        .to_string()
    };
    let args = |transcript: String| {
        json!({ "session_id": "cloud-1", "transcript": transcript, "reason": "stop",
                    "project": "rusty_mill", "git_branch": "main", "cwd": "/home/user/rusty_mill" })
    };

    let first = call(
        &server,
        "remind_me_capture_transcript",
        args(line("ship it")),
    );
    assert!(first.get("isError").is_none(), "{first}");
    let first: Value = serde_json::from_str(&text_of(&first)).unwrap();
    let grown = format!("{}\n{}", line("ship it"), line("and test it"));
    let second = call(&server, "remind_me_capture_transcript", args(grown));
    let second: Value = serde_json::from_str(&text_of(&second)).unwrap();
    assert_eq!(first["capture_id"], second["capture_id"]);
    assert_eq!(second["messages"], 2);

    let got = call(
        &server,
        "remind_me_get",
        json!({ "memory_id": second["dialog_id"], "response_format": "json" }),
    );
    let dialog: Value = serde_json::from_str(&text_of(&got)).unwrap();
    assert_eq!(dialog["project"], "rusty_mill");
    assert_eq!(dialog["git_branch"], "main");
    assert_eq!(dialog["cwd"], "/home/user/rusty_mill");
}

#[test]
fn capture_transcript_refuses_bad_input() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    for args in [
        json!({ "transcript": "{}" }),
        json!({ "session_id": "s", "transcript": "" }),
        json!({ "session_id": "s", "transcript": "{}", "reason": "later" }),
        json!({ "session_id": "s", "transcript": "x".repeat(remind_me_core::transcript::MAX_TRANSCRIPT_BYTES + 1) }),
    ] {
        let result = call(&server, "remind_me_capture_transcript", args);
        assert_eq!(result["isError"], true, "{result}");
    }
}

#[test]
fn capture_transcript_bounds_what_travels_not_what_it_decodes_to() {
    use remind_me_core::transcript::MAX_TRANSCRIPT_BYTES;
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    // Quote-heavy: under the limit decoded, twice it once escaped.
    let heavy = "\"".repeat(MAX_TRANSCRIPT_BYTES / 2 + 1);
    let result = call(
        &server,
        "remind_me_capture_transcript",
        json!({ "session_id": "s", "transcript": heavy }),
    );
    assert_eq!(result["isError"], true, "{result}");
    assert!(text_of(&result).contains("JSON-escaped"), "{result}");

    // The worst transcript the limit admits still fits a 4 MiB body.
    let at_limit = "\"".repeat(MAX_TRANSCRIPT_BYTES / 2);
    let body = json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": { "name": "remind_me_capture_transcript", "arguments": {
            "session_id": "x".repeat(200), "transcript": at_limit, "reason": "precompact",
            "project": "p".repeat(200), "git_remote": "r".repeat(500),
            "git_branch": "b".repeat(250), "git_sha": "0".repeat(40), "cwd": "c".repeat(4096),
        }},
    });
    assert!(serde_json::to_vec(&body).unwrap().len() <= 4 * 1024 * 1024);
}

#[test]
fn test_session_timeline_answers_for_an_empty_store_and_an_unknown_session() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let listed = call(
        &server,
        "remind_me_session_timeline",
        json!({ "response_format": "markdown" }),
    );
    assert!(listed.get("isError").is_none(), "{listed}");
    assert!(text_of(&listed).contains("No sessions recorded"));

    let as_json = call(
        &server,
        "remind_me_session_timeline",
        json!({ "response_format": "json", "limit": 3 }),
    );
    let parsed: Value = serde_json::from_str(&text_of(&as_json)).unwrap();
    assert_eq!(parsed["count"], 0);

    let unknown = call(
        &server,
        "remind_me_session_timeline",
        json!({ "session_id": "nope" }),
    );
    assert!(text_of(&unknown).contains("No session found"));
}

#[test]
fn test_crud_tools_round_trip_over_jsonrpc() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let added = call(
        &server,
        "remind_me_add",
        json!({ "content": "a fact worth keeping" }),
    );
    let id = serde_json::from_str::<Value>(&text_of(&added)).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    // `json` is explicit now: `remind_me_list` defaults to Markdown,
    // matching the reference's `MemoryListInput` (#224). This test is
    // about the round trip, not the rendering, so it asks for the
    // structured form rather than parsing prose.
    let listed = call(
        &server,
        "remind_me_list",
        json!({ "response_format": "json" }),
    );
    let page: Value = serde_json::from_str(&text_of(&listed)).unwrap();
    assert_eq!(page["total"], 1);
    assert_eq!(page["memories"][0]["id"], id);

    let updated = call(
        &server,
        "remind_me_update",
        json!({ "memory_id": id, "content": "a revised fact" }),
    );
    assert!(
        updated.get("isError").is_none(),
        "update failed: {:?}",
        updated
    );
    assert!(text_of(&updated).contains("a revised fact"));

    let deleted = call(&server, "remind_me_delete", json!({ "memory_id": id }));
    assert!(
        deleted.get("isError").is_none(),
        "delete failed: {:?}",
        deleted
    );

    let after = call(
        &server,
        "remind_me_list",
        json!({ "response_format": "json" }),
    );
    assert_eq!(
        serde_json::from_str::<Value>(&text_of(&after)).unwrap()["total"],
        0
    );
}

#[test]
fn test_crud_tools_surface_errors() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let missing = call(
        &server,
        "remind_me_delete",
        json!({ "memory_id": "mem_nope" }),
    );
    assert_eq!(missing["isError"], true);

    let no_fields = call(
        &server,
        "remind_me_update",
        json!({ "memory_id": "mem_nope" }),
    );
    assert_eq!(no_fields["isError"], true);

    // `limit` is typed usize; a negative value must be an input error rather
    // than a silent clamp to zero.
    let bad_limit = call(&server, "remind_me_list", json!({ "limit": -3 }));
    assert_eq!(bad_limit["isError"], true);
}

#[test]
fn test_feedback_tool_both_modes() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let added = call(&server, "remind_me_add", json!({ "content": "a fact" }));
    let id = serde_json::from_str::<Value>(&text_of(&added)).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Global: no query, so the weight moves and the response reports it.
    let global = call(
        &server,
        "remind_me_feedback",
        json!({ "memory_id": id, "signal": "helpful" }),
    );
    assert!(global.get("isError").is_none(), "failed: {:?}", global);
    let body: Value = serde_json::from_str(&text_of(&global)).unwrap();
    assert_eq!(body["signal"], "helpful");
    assert!(body["vitality"].as_f64().unwrap() > 1.0);

    // Contextual: a query is supplied, so vitality is reported unchanged.
    let contextual = call(
        &server,
        "remind_me_feedback",
        json!({ "memory_id": id, "signal": "unhelpful", "query": "some question" }),
    );
    let after: Value = serde_json::from_str(&text_of(&contextual)).unwrap();
    assert_eq!(after["vitality"], body["vitality"]);
}

#[test]
fn test_feedback_rejects_a_bad_signal_and_unknown_memory() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let bad = call(
        &server,
        "remind_me_feedback",
        json!({ "memory_id": "mem_x", "signal": "maybe" }),
    );
    assert_eq!(bad["isError"], true, "signal is a closed set of two values");

    let missing = call(
        &server,
        "remind_me_feedback",
        json!({ "memory_id": "mem_nope", "signal": "helpful" }),
    );
    assert_eq!(missing["isError"], true);
}

#[test]
fn test_backup_tool_is_registered_and_takes_no_parameters() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    let req = json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list" });
    let resp = server.handle_request(&req.to_string()).unwrap();
    let tool = resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "remind_me_backup")
        .expect("remind_me_backup not in tools/list");

    assert!(
        tool["inputSchema"]["properties"]
            .as_object()
            .unwrap()
            .is_empty(),
        "backup takes no caller-supplied destination"
    );
}

#[test]
fn test_backup_of_an_in_memory_database_reports_why() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let result = call(&server, "remind_me_backup", json!({}));
    assert_eq!(result["isError"], true);
    assert!(
        text_of(&result).contains("in memory"),
        "expected an explanation, got: {}",
        text_of(&result)
    );
}

#[test]
fn test_remind_me_get_schema_advertises_memory_id_as_required() {
    // The handler's own schema: the public `get` also takes `capture_id`
    // alone, so it requires nothing.
    let _handlers = handler_view();
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    let listed = server
        .handle_request(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string())
        .unwrap();
    let tools = listed["result"]["tools"].as_array().unwrap().clone();
    let tool = tools
        .iter()
        .find(|t| t["name"] == "remind_me_get")
        .expect("remind_me_get must still be declared");

    let props = tool["inputSchema"]["properties"].as_object().unwrap();
    assert!(
        props.contains_key("memory_id"),
        "memory_id must be advertised, matching every other single-memory tool"
    );
    assert!(
        props.contains_key("id"),
        "id stays advertised as a deprecated alias so existing schema-reading clients still see it"
    );
    assert!(
        props.contains_key("memory_ids"),
        "memory_ids fetches several at once (card #51)"
    );
    assert!(
        tool["inputSchema"].get("required").is_none(),
        "either memory_id or memory_ids may be given, so neither is required"
    );
}

#[test]
fn test_remind_me_get_accepts_both_memory_id_and_the_deprecated_id_alias() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let added = call(&server, "remind_me_add", json!({ "content": "a fact" }));
    let id = serde_json::from_str::<Value>(&text_of(&added)).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    // Canonical: memory_id.
    let via_memory_id = call(&server, "remind_me_get", json!({ "memory_id": id }));
    assert!(via_memory_id.get("isError").is_none());
    assert_eq!(
        serde_json::from_str::<Value>(&text_of(&via_memory_id)).unwrap()["id"],
        id
    );

    // Deprecated alias: id, for backward compatibility (#283).
    let via_id = call(&server, "remind_me_get", json!({ "id": id }));
    assert!(via_id.get("isError").is_none());
    assert_eq!(
        serde_json::from_str::<Value>(&text_of(&via_id)).unwrap()["id"],
        id
    );

    // memory_id wins when both are somehow present.
    let both = call(
        &server,
        "remind_me_get",
        json!({ "memory_id": id, "id": "mem_nope" }),
    );
    assert!(both.get("isError").is_none());
    assert_eq!(
        serde_json::from_str::<Value>(&text_of(&both)).unwrap()["id"],
        id
    );
}

#[test]
fn test_annotate_tool_round_trip_and_partial_failure() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let added = call(&server, "remind_me_add", json!({ "content": "a fact" }));
    let id = serde_json::from_str::<Value>(&text_of(&added)).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    let annotated = call(
        &server,
        "remind_me_annotate",
        json!({ "annotations": [
            { "memory_id": id, "predicate": "uses", "entities": [{ "name": "SQLite" }] },
            { "memory_id": "mem_nope", "predicate": "uses" }
        ]}),
    );
    assert!(annotated.get("isError").is_none());

    let body: Value = serde_json::from_str(&text_of(&annotated)).unwrap();
    assert_eq!(body["results"].as_array().unwrap().len(), 1);
    assert_eq!(body["errors"].as_array().unwrap().len(), 1);
    assert_eq!(body["results"][0]["entities_linked"], 1);

    let fetched = call(&server, "remind_me_get", json!({ "id": id }));
    assert_eq!(
        serde_json::from_str::<Value>(&text_of(&fetched)).unwrap()["predicate"],
        "uses"
    );
}

#[test]
fn test_annotate_rejects_an_out_of_range_batch() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let empty = call(&server, "remind_me_annotate", json!({ "annotations": [] }));
    assert_eq!(empty["isError"], true);

    let oversized: Vec<Value> = (0..ANNOTATE_BATCH_MAX + 1)
        .map(|_| json!({ "memory_id": "mem_x" }))
        .collect();
    let too_many = call(
        &server,
        "remind_me_annotate",
        json!({ "annotations": oversized }),
    );
    assert_eq!(too_many["isError"], true);
}

#[test]
fn test_vitality_report_tool() {
    let _handlers = handler_view();
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let req = json!({ "jsonrpc": "2.0", "id": 6, "method": "tools/list" });
    let resp = server.handle_request(&req.to_string()).unwrap();
    let tool = resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "remind_me_vitality_report")
        .expect("remind_me_vitality_report not in tools/list");
    assert_eq!(
        tool["inputSchema"]["properties"]["response_format"]["default"], "json",
        "the reference defaults this tool to JSON, unlike most others"
    );
    // The schema literal used to define `response_format` twice inside
    // the same object -- legal Rust (duplicate keys in a `json!` macro
    // just overwrite each other), but the second copy carried no
    // `description` and a reversed `enum` order. Asserting both here
    // pins the single surviving definition and would catch either kind
    // of regression: a dropped description, or the pre-fix duplicate
    // silently winning again.
    assert_eq!(
        tool["inputSchema"]["properties"]["response_format"]["enum"],
        json!(["markdown", "json"])
    );
    assert!(tool["inputSchema"]["properties"]["response_format"]["description"].is_string());

    call(&server, "remind_me_add", json!({ "content": "a memory" }));
    let report = call(&server, "remind_me_vitality_report", json!({}));
    assert!(
        report.get("isError").is_none(),
        "report failed: {:?}",
        report
    );

    let body: Value = serde_json::from_str(&text_of(&report)).unwrap();
    assert_eq!(body["total_memories"], 1);
    assert_eq!(body["vault_health_score"], "100%");
    assert!(body["vitality_buckets"].is_object());
}

#[test]
fn test_consolidate_tool_is_registered_and_defaults_to_a_safe_dry_run() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let req = json!({ "jsonrpc": "2.0", "id": 7, "method": "tools/list" });
    let resp = server.handle_request(&req.to_string()).unwrap();
    let tool = resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "remind_me_consolidate")
        .expect("remind_me_consolidate not in tools/list");
    let schema = &tool["inputSchema"]["properties"];
    assert_eq!(schema["dry_run"]["default"], true);
    assert_eq!(schema["similarity_threshold"]["default"], 0.85);
    assert_eq!(schema["similarity_threshold"]["minimum"], 0.5);
    assert_eq!(schema["similarity_threshold"]["maximum"], 1.0);
    assert_eq!(schema["limit"]["default"], 500);
    assert_eq!(schema["limit"]["minimum"], 10);
    assert_eq!(schema["limit"]["maximum"], 5000);

    // No embedder is configured in this test harness, so nothing has a
    // chunk-0 vector -- the round trip still exercises real dispatch and
    // must report cleanly rather than erroring.
    call(&server, "remind_me_add", json!({ "content": "a memory" }));
    let result = call(&server, "remind_me_consolidate", json!({}));
    assert!(result.get("isError").is_none(), "call failed: {:?}", result);

    let body: Value = serde_json::from_str(&text_of(&result)).unwrap();
    assert_eq!(body["clusters_found"], 0);
    assert_eq!(body["message"], "No eligible memories found");
}

/// A server whose wiki lives in its own scratch directory.
///
/// `McpServer::new` reads the configured wiki root, which is a real shared
/// directory — a test using it would write into the machine user's actual
/// wiki.
fn wiki_server(name: &str) -> (McpServer, std::path::PathBuf) {
    let root = std::env::temp_dir().join(format!("rrm_mcp_wiki_{}_{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let db = Database::open_in_memory().unwrap();
    (
        McpServer::with_wiki(db, remind_me_core::wiki_fs::Wiki::new(&root)),
        root,
    )
}

#[test]
fn test_wiki_tools_are_registered() {
    let _handlers = handler_view();
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    let req = json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/list" });
    let resp = server.handle_request(&req.to_string()).unwrap();
    let names: Vec<&str> = resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();

    for expected in ["remind_me_wiki_list", "remind_me_wiki_delete"] {
        assert!(names.contains(&expected), "{} not in tools/list", expected);
    }
}

#[test]
fn test_wiki_tools_round_trip_over_jsonrpc() {
    let (server, root) = wiki_server("roundtrip");

    call(
        &server,
        "remind_me_wiki_write",
        json!({ "title": "VLAN Setup", "content": "body" }),
    );

    // Same as the crud round trip above: `remind_me_wiki_list` now
    // defaults to Markdown like the reference's `WikiListInput`.
    let listed = call(
        &server,
        "remind_me_wiki_list",
        json!({ "response_format": "json" }),
    );
    let page: Value = serde_json::from_str(&text_of(&listed)).unwrap();
    assert_eq!(page["count"], 1);
    assert_eq!(page["pages"][0]["slug"], "vlan-setup");

    // Address it by human title rather than slug.
    let deleted = call(
        &server,
        "remind_me_wiki_delete",
        json!({ "title": "VLAN Setup" }),
    );
    assert!(
        deleted.get("isError").is_none(),
        "delete failed: {:?}",
        deleted
    );

    let after = call(
        &server,
        "remind_me_wiki_list",
        json!({ "response_format": "json" }),
    );
    assert_eq!(
        serde_json::from_str::<Value>(&text_of(&after)).unwrap()["count"],
        0
    );

    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn test_wiki_search_tool() {
    let _handlers = handler_view();
    let (server, root) = wiki_server("search");

    let req = json!({ "jsonrpc": "2.0", "id": 8, "method": "tools/list" });
    let resp = server.handle_request(&req.to_string()).unwrap();
    assert!(
        resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "remind_me_wiki_search"),
        "remind_me_wiki_search not in tools/list"
    );

    call(
        &server,
        "remind_me_wiki_write",
        json!({ "title": "VLAN Setup", "content": "trunking notes" }),
    );

    let hits = call(
        &server,
        "remind_me_wiki_search",
        json!({ "query": "trunking" }),
    );
    assert!(hits.get("isError").is_none(), "search failed: {:?}", hits);
    let body: Value = serde_json::from_str(&text_of(&hits)).unwrap();
    assert_eq!(body["count"], 1);
    // The slug is derived from the title, and the summary from the first
    // body line — neither is caller-supplied any more, because a file-backed
    // page has to be self-describing.
    assert_eq!(body["results"][0]["slug"], "vlan-setup");
    assert_eq!(body["results"][0]["summary"], "trunking notes");

    let missing = call(&server, "remind_me_wiki_search", json!({}));
    assert_eq!(missing["isError"], true);

    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn test_memory_search_survives_punctuation() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    call(
        &server,
        "remind_me_add",
        json!({ "content": "the plan is to ship" }),
    );

    // Unsanitised, this is an FTS5 syntax error rather than a search.
    let found = call(
        &server,
        "remind_me_search",
        json!({ "query": "what's the plan, exactly?" }),
    );
    assert!(
        found.get("isError").is_none(),
        "search errored: {:?}",
        found
    );
    assert!(text_of(&found).contains("the plan is to ship"));
}

#[test]
fn candidates_tool_is_scan_off_until_a_cutoff_and_refuses_bad_calls() {
    let server = McpServer::new(Database::open_in_memory().unwrap());

    let due = call(&server, "remind_me_candidates", json!({"action": "due"}));
    assert_ne!(due["isError"], true, "{due}");
    let body: Value = serde_json::from_str(&text_of(&due)).unwrap();
    assert_eq!(
        body["enabled"], false,
        "scan is off without a cutoff: {body}"
    );
    assert_eq!(body["dialogs"], json!([]));

    let add = call(
        &server,
        "remind_me_candidates",
        json!({"action": "add", "capture_id": "cap_missing", "kind": "decision",
                   "content": "Use SQLite", "quote": "use SQLite", "rationale": "simpler"}),
    );
    assert_eq!(add["isError"], true);
    assert!(
        text_of(&add).contains("scanning is off"),
        "add is refused while the cutoff is unset: {}",
        text_of(&add)
    );

    for bad in [
        json!({"action": "keep"}),
        json!({"action": "add", "capture_id": "c"}),
        json!({"action": "scanned", "dialog_id": "d"}),
    ] {
        let out = call(&server, "remind_me_candidates", bad.clone());
        assert_eq!(out["isError"], true, "{bad}");
    }
}

#[test]
fn test_wiki_delete_surfaces_errors() {
    let (server, root) = wiki_server("deleteerrors");

    let missing = call(&server, "remind_me_wiki_delete", json!({ "title": "nope" }));
    assert_eq!(missing["isError"], true);

    let blank = call(&server, "remind_me_wiki_delete", json!({ "title": "" }));
    assert_eq!(blank["isError"], true);

    // Writing a reserved page is refused too, not just deleting one.
    let written = call(
        &server,
        "remind_me_wiki_write",
        json!({ "title": "Index", "content": "body" }),
    );
    assert_eq!(written["isError"], true);
    assert!(text_of(&written).contains("reserved"));

    let reserved = call(
        &server,
        "remind_me_wiki_delete",
        json!({ "title": "index" }),
    );
    assert_eq!(reserved["isError"], true);
    assert!(text_of(&reserved).contains("reserved"));

    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn test_import_dbs_is_registered_and_refuses_a_path_outside_the_roots() {
    let _handlers = handler_view();
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let req = json!({ "jsonrpc": "2.0", "id": 12, "method": "tools/list" });
    let resp = server.handle_request(&req.to_string()).unwrap();
    let tool = resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "remind_me_import_dbs")
        .expect("remind_me_import_dbs not in tools/list");
    assert_eq!(tool["inputSchema"]["required"][0], "db_path");
    assert_eq!(tool["inputSchema"]["properties"]["limit"]["maximum"], 2000);

    let result = call(
        &server,
        "remind_me_import_dbs",
        json!({ "db_path": "/etc/hosts" }),
    );

    assert_eq!(result["isError"], true);
    // Refused for containment, not for existence — the message must not
    // reveal whether a path outside the roots is there.
    assert!(
        text_of(&result).contains("not in allowed import roots"),
        "got {}",
        text_of(&result)
    );
}

#[test]
fn test_import_mempalace_is_registered_and_has_no_path_field() {
    let _handlers = handler_view();
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let req = json!({ "jsonrpc": "2.0", "id": 13, "method": "tools/list" });
    let resp = server.handle_request(&req.to_string()).unwrap();
    let tool = resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "remind_me_import_mempalace")
        .expect("remind_me_import_mempalace not in tools/list");
    // Unlike remind_me_import_dbs, the store location is operator
    // configuration (REMIND_ME_MEMPALACE_PATH), not a per-call argument —
    // there is nothing required at all.
    assert!(tool["inputSchema"]["required"]
        .as_array()
        .is_none_or(|r| r.is_empty()));
    assert_eq!(tool["inputSchema"]["properties"]["limit"]["maximum"], 2000);

    // No store configured in the test environment, so this must fail —
    // as "no store found", not silently succeed with zero results, which
    // would be indistinguishable from an empty palace.
    let result = call(&server, "remind_me_import_mempalace", json!({}));
    assert_eq!(result["isError"], true);
    assert!(
        text_of(&result).contains("No MemPalace store found"),
        "got {}",
        text_of(&result)
    );
}

#[test]
fn test_webhook_status_is_registered_and_reports_disabled() {
    let _handlers = handler_view();
    // No `REMIND_ME_WEBHOOK_SECRET` in the test environment, so nothing
    // binds a port — which is the state this asserts.
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let req = json!({ "jsonrpc": "2.0", "id": 11, "method": "tools/list" });
    let resp = server.handle_request(&req.to_string()).unwrap();
    let names: Vec<&str> = resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"remind_me_webhook_status"),
        "remind_me_webhook_status not in tools/list"
    );

    let report: Value = serde_json::from_str(&text_of(&call(
        &server,
        "remind_me_webhook_status",
        json!({}),
    )))
    .unwrap();
    assert_eq!(report["enabled"], false);
    assert_eq!(report["running"], false);
    // Disabled, not broken: no bind failure to report, and a hint saying
    // what would turn it on.
    assert!(report["start_error"].is_null());
    assert!(report["hint"].as_str().unwrap().contains("SECRET"));
}

#[test]
fn test_check_update_is_registered_and_self_update_is_not() {
    let _handlers = handler_view();
    // Not invoked here: it discovers its repository from the process's
    // current working directory (docs/adr/0003-self-update-strategy.md).
    // The update itself is exercised in remind_me_core's updater.rs unit
    // tests, against disposable git repos.
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let req = json!({ "jsonrpc": "2.0", "id": 15, "method": "tools/list" });
    let resp = server.handle_request(&req.to_string()).unwrap();
    let tools = resp["result"]["tools"].as_array().unwrap();

    let check = tools
        .iter()
        .find(|t| t["name"] == "remind_me_check_update")
        .expect("remind_me_check_update not in tools/list");
    // See the note on remind_me_reindex: `response_format` is the only
    // property, and it is presentational (#206).
    let props = check["inputSchema"]["properties"].as_object().unwrap();
    assert_eq!(
        props.keys().collect::<Vec<_>>(),
        vec!["response_format"],
        "remind_me_check_update should take no operational arguments"
    );

    // Self-update is CLI-only (ADR-0030 step 2): not listed, and not a
    // handler either, so no profile can reach it.
    assert!(
        tools.iter().all(|t| t["name"] != "remind_me_self_update"),
        "remind_me_self_update must not be an MCP tool"
    );
}

#[test]
fn test_api_key_refuses_to_mint_an_admin_key() {
    // An admin key is minted on the host only (card #1696). Refused
    // before the key file is read or written, so no scratch store.
    let server = McpServer::new(Database::open_in_memory().unwrap());
    let resp = server
        .handle_request(
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
                    "name": "remind_me_api_key",
                    "arguments": { "action": "issue", "name": "ops", "scope": "admin" },
                } })
            .to_string(),
        )
        .unwrap();
    assert_eq!(resp["result"]["isError"], true, "{resp}");
    assert!(resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("only on the host"));
}

#[test]
fn test_revoke_clients_lists_by_default_and_revokes_one_client_by_id() {
    // No other test in this file touches REMIND_ME_REMOTE_OAUTH_STATE_FILE,
    // so (matching this file's existing convention, e.g. the reindex
    // test's EMBEDDING_BACKEND_ENV) this doesn't need a cross-test lock.
    let dir = std::env::temp_dir().join(format!(
        "rrm_mcp_revoke_clients_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let state_file = dir.join("oauth.json");
    crate::test_env::set_var(
        remind_me_core::remote::REMOTE_OAUTH_STATE_FILE_ENV,
        &state_file,
    );

    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let req = json!({ "jsonrpc": "2.0", "id": 16, "method": "tools/list" });
    let resp = server.handle_request(&req.to_string()).unwrap();
    let tools = resp["result"]["tools"].as_array().unwrap();
    let tool = tools
        .iter()
        .find(|t| t["name"] == "remind_me_revoke_clients")
        .expect("remind_me_revoke_clients not in tools/list");
    assert_eq!(
        tool["inputSchema"]["properties"]["client_id"]["default"],
        ""
    );

    // Empty client_id is the *list* path, not "revoke every client" --
    // this is the exact semantics #86 called out as easy to get backwards.
    let empty_state: Value = serde_json::from_str(&text_of(&call(
        &server,
        "remind_me_revoke_clients",
        json!({}),
    )))
    .unwrap();
    assert_eq!(empty_state["clients"], json!([]));
    assert!(empty_state["hint"].as_str().unwrap().contains("client_id"));

    // Register a client with tokens directly against the same state
    // file a live remote server would read, the same cross-process
    // story the reference's tool relies on.
    let store = remind_me_core::remote::OAuthStateStore::new(&state_file);
    store
            .put_client(
                "client-1",
                rusty_json::json!({ "client_name": "claude.ai", "redirect_uris": ["https://claude.ai/cb"] }),
            )
            .expect("write");
    store
        .put_token(
            remind_me_core::remote::TokenKind::Access,
            "access-tok",
            rusty_json::json!({ "client_id": "client-1" }),
        )
        .expect("write");
    store
        .put_token(
            remind_me_core::remote::TokenKind::Refresh,
            "refresh-tok",
            rusty_json::json!({ "client_id": "client-1" }),
        )
        .expect("write");

    let listed: Value = serde_json::from_str(&text_of(&call(
        &server,
        "remind_me_revoke_clients",
        json!({}),
    )))
    .unwrap();
    assert_eq!(listed["clients"][0]["client_id"], "client-1");
    assert_eq!(listed["clients"][0]["access_tokens"], 1);
    assert_eq!(listed["clients"][0]["refresh_tokens"], 1);

    // A non-empty client_id revokes that one client and its tokens.
    let revoked: Value = serde_json::from_str(&text_of(&call(
        &server,
        "remind_me_revoke_clients",
        json!({ "client_id": "client-1" }),
    )))
    .unwrap();
    assert_eq!(revoked["status"], "revoked");
    assert_eq!(revoked["access_tokens"], 1);
    assert_eq!(revoked["refresh_tokens"], 1);

    // The client is gone -- listing is empty again, not "still there".
    let after: Value = serde_json::from_str(&text_of(&call(
        &server,
        "remind_me_revoke_clients",
        json!({}),
    )))
    .unwrap();
    assert_eq!(after["clients"], json!([]));

    // Revoking an unknown client_id is an error, never silently a no-op
    // success and never "revoked everything that happened to exist".
    let unknown: Value = serde_json::from_str(&text_of(&call(
        &server,
        "remind_me_revoke_clients",
        json!({ "client_id": "no-such-client" }),
    )))
    .unwrap();
    assert_eq!(unknown["status"], "error");

    crate::test_env::remove_var(remind_me_core::remote::REMOTE_OAUTH_STATE_FILE_ENV);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn test_reindex_is_registered_and_reports_degraded_without_an_embedder() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    // No REMIND_ME_EMBEDDING_BACKEND in the test environment, so this
    // must report degraded rather than silently doing nothing.
    crate::test_env::remove_var(remind_me_core::embedder::EMBEDDING_BACKEND_ENV);
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let req = json!({ "jsonrpc": "2.0", "id": 14, "method": "tools/list" });
    let resp = server.handle_request(&req.to_string()).unwrap();
    let tool = resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "remind_me_reindex")
        .expect("remind_me_reindex not in tools/list");
    // Exactly one property, and it is presentational. The original
    // assertion was `is_empty()`, meaning "this tool takes no arguments";
    // that intent survives #206, which added `response_format` and nothing
    // else. Naming the key keeps the guard as strict as it was rather than
    // loosening it to "some properties".
    let props = tool["inputSchema"]["properties"].as_object().unwrap();
    assert_eq!(
        props.keys().collect::<Vec<_>>(),
        vec!["response_format"],
        "remind_me_reindex should take no operational arguments"
    );

    let report: Value =
        serde_json::from_str(&text_of(&call(&server, "remind_me_reindex", json!({})))).unwrap();

    assert_eq!(report["degraded"], true);
    assert_eq!(report["embedded"], 0);
}

/// The dispatch arm holds a watchdog guard for the life of the call, so a
/// tool asking for status sees itself in flight. That self-count is the
/// cheapest available proof that `tools/call` is actually armed — a guard
/// that was never taken would report zero.
#[test]
fn test_a_tool_call_is_watched_while_it_runs() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let report: Value = serde_json::from_str(&text_of(&call(
        &server,
        "remind_me_server_status",
        json!({}),
    )))
    .unwrap();

    assert_eq!(report["watchdog"]["enabled"], true);
    // `>= 1` rather than `== 1`: the suite runs tests in parallel against
    // the one process-wide watchdog, so a sibling test's call may legitimately
    // overlap this one.
    assert!(
        report["watchdog"]["calls_in_flight"].as_u64().unwrap_or(0) >= 1,
        "the in-flight status call should count itself, got: {}",
        report["watchdog"]
    );
}

/// The bug this split exists to remove: a lookup with a name that does
/// not resolve used to *create* that entity. `remind_me` returns
/// `found=false` and writes nothing, so a mistyped name silently forked
/// the two vaults.
#[test]
fn test_entity_lookup_does_not_create_the_entity_it_failed_to_find() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let lookup = |name: &str| -> Value {
        serde_json::from_str(&text_of(&call(
            &server,
            "remind_me_entity",
            json!({ "name": name }),
        )))
        .unwrap()
    };

    // A typo for an entity that does not exist.
    let first = lookup("Tsamania");
    assert_eq!(first["found"], false);
    assert_eq!(first["query"], "Tsamania");

    // Asserted through the tool rather than by counting rows: if the
    // lookup had created the entity, this second call would find it. That
    // is exactly the symptom a user would hit, and it does not depend on
    // reaching past the server for a connection.
    assert_eq!(
        lookup("Tsamania")["found"],
        false,
        "a lookup must never write -- the second call found what the first created"
    );
}

/// A miss is a valid answer, not a tool error -- the reference returns an
/// ordinary payload for it, and `isError` would make a client retry.
#[test]
fn test_an_unknown_entity_is_not_reported_as_a_tool_error() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let result = call(&server, "remind_me_entity", json!({ "name": "nobody" }));
    assert!(
        result.get("isError").is_none(),
        "a miss must not be an error, got: {}",
        result
    );
}

#[test]
fn test_entity_lookup_returns_the_profile_for_a_known_entity() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    call(
        &server,
        "remind_me_add",
        json!({ "content": "Tasmania is an island", "entities": [{ "name": "Tasmania" }] }),
    );

    let report: Value = serde_json::from_str(&text_of(&call(
        &server,
        "remind_me_entity",
        json!({
            "name": "tasmania"  // resolution is case-insensitive
        }),
    )))
    .unwrap();

    assert_eq!(report["found"], true);
    assert_eq!(report["entity"]["name"], "Tasmania");
    // Spread alongside the profile, not nested under it -- a caller
    // written against the reference reads `entity`/`memories` at the top
    // level.
    assert!(report.get("memories").is_some(), "got: {}", report);
    assert!(report.get("total_linked_memories").is_some());
}

/// The write survives the split, just under its own name.
#[test]
fn test_entity_upsert_still_creates() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    call(
        &server,
        "remind_me_entity_upsert",
        json!({ "name": "Hobart", "kind": "place" }),
    );

    let report: Value = serde_json::from_str(&text_of(&call(
        &server,
        "remind_me_entity",
        json!({
            "name": "Hobart"
        }),
    )))
    .unwrap();
    assert_eq!(report["found"], true, "the upsert should have created it");
    assert_eq!(
        report["entity"]["kind"], "place",
        "and carried the kind through"
    );
}

/// `merge_into` previews, `confirm` merges, `revert_merge` undoes, and
/// arguments that name no single action are refused (card #567).
#[test]
fn test_entity_upsert_merges_only_on_confirm_and_reverts() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    call(
        &server,
        "remind_me_entity_upsert",
        json!({ "name": "rusty_mux" }),
    );
    call(
        &server,
        "remind_me_entity_upsert",
        json!({ "name": "rusty-mux" }),
    );
    let reply = |args: Value| -> Value {
        serde_json::from_str(&text_of(&call(&server, "remind_me_entity_upsert", args))).unwrap()
    };

    let preview = reply(json!({ "name": "rusty-mux", "merge_into": "rusty_mux" }));
    assert_eq!(preview["merge"], "preview", "{preview}");
    let merged = reply(json!({ "name": "rusty-mux", "merge_into": "rusty_mux", "confirm": true }));
    assert_eq!(merged["merge"], "merged", "{merged}");
    let record = merged["record_id"].as_str().unwrap().to_string();
    let again = reply(json!({ "name": "rusty-mux", "merge_into": "rusty_mux", "confirm": true }));
    assert_eq!(again["merge"], "already_merged", "{again}");

    let reverted = reply(json!({ "name": "rusty-mux", "revert_merge": record }));
    assert_eq!(reverted["revert"], "reverted", "{reverted}");

    for bad in [
        json!({ "name": "rusty-mux", "confirm": true }),
        json!({ "name": "rusty-mux", "merge_into": "rusty_mux", "revert_merge": "x" }),
        json!({ "name": "rusty-mux", "merge_into": "rusty_mux", "kind": "crate" }),
        json!({ "name": "rusty-mux", "merge_into": "rusty_mux", "confirm": "yes" }),
    ] {
        let result = call(&server, "remind_me_entity_upsert", bad.clone());
        assert_eq!(result["isError"], true, "{bad} should be refused: {result}");
    }
}

/// An upsert names the entities it likely duplicates, a lookup lists them
/// too, and neither carries the field when there are none (card #65).
#[test]
fn test_entity_upsert_and_lookup_report_possible_duplicates() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    let upsert = |name: &str| -> Value {
        serde_json::from_str(&text_of(&call(
            &server,
            "remind_me_entity_upsert",
            json!({ "name": name }),
        )))
        .unwrap()
    };

    let first = upsert("rusty_mux");
    assert!(first.get("possible_duplicates").is_none(), "{first}");
    let second = upsert("Rusty-Mux");
    assert_eq!(
        second["name"], "Rusty-Mux",
        "the entity is still the answer"
    );
    let dupes = second["possible_duplicates"].as_array().unwrap();
    assert_eq!(dupes.len(), 1, "{second}");
    assert_eq!(dupes[0]["name"], "rusty_mux");
    assert_eq!(dupes[0]["reason"], "same_key");

    let lookup: Value = serde_json::from_str(&text_of(&call(
        &server,
        "remind_me_entity",
        json!({ "name": "rusty_mux" }),
    )))
    .unwrap();
    assert_eq!(lookup["possible_duplicates"][0]["name"], "Rusty-Mux");

    // Marking the pair reviewed hides it from both.
    call(
        &server,
        "remind_me_entity_upsert",
        json!({ "name": "rusty_mux", "aliases": ["Rusty-Mux"] }),
    );
    let lookup: Value = serde_json::from_str(&text_of(&call(
        &server,
        "remind_me_entity",
        json!({ "name": "Rusty-Mux" }),
    )))
    .unwrap();
    assert!(lookup.get("possible_duplicates").is_none(), "{lookup}");
}

/// Both halves must be declared, or a client cannot discover the write it
/// used to get from `remind_me_entity`.
#[test]
fn test_both_entity_tools_are_declared_and_the_read_one_takes_a_limit() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    let listed = server
        .handle_request(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string())
        .unwrap();
    let tools = listed["result"]["tools"].as_array().unwrap().clone();

    let read = tools
        .iter()
        .find(|t| t["name"] == "remind_me_entity")
        .expect("remind_me_entity must still be declared");
    let props = read["inputSchema"]["properties"].as_object().unwrap();
    assert!(props.contains_key("limit"), "the reference's field");
    assert!(
        !props.contains_key("kind"),
        "kind belongs to the write tool; `remind_me` rejects it here (extra=forbid)"
    );

    assert!(
        tools.iter().any(|t| t["name"] == "remind_me_entity_upsert"),
        "the write must stay reachable under its own name"
    );
}

/// Both tools defaulted to JSON; the reference defaults both to markdown
/// (`models.py:510`, `models.py:754`). A caller who omits the field must
/// get the same thing from either implementation.
#[test]
fn test_stats_defaults_to_markdown_and_honours_json() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    call(&server, "remind_me_add", json!({ "content": "a note" }));

    let markdown = text_of(&call(&server, "remind_me_stats", json!({})));
    assert!(
        markdown.starts_with("## Memory Store Statistics"),
        "the reference's heading, got: {}",
        markdown
    );
    assert!(markdown.contains("### Categories"), "got: {}", markdown);
    assert!(
        markdown.contains("### Recent Memories"),
        "got: {}",
        markdown
    );

    let raw = text_of(&call(
        &server,
        "remind_me_stats",
        json!({ "response_format": "json" }),
    ));
    let parsed: Value = serde_json::from_str(&raw).expect("json branch must parse");
    assert_eq!(parsed["total_memories"], 1);
}

#[test]
fn test_history_defaults_to_markdown_and_honours_json() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    let added: Value = serde_json::from_str(&text_of(&call(
        &server,
        "remind_me_add",
        json!({
            "content": "the original wording"
        }),
    )))
    .unwrap();
    let id = added["id"].as_str().unwrap().to_string();
    // An update is what writes a revision.
    call(
        &server,
        "remind_me_update",
        json!({ "memory_id": id, "content": "the revised wording" }),
    );

    let markdown = text_of(&call(
        &server,
        "remind_me_history",
        json!({ "memory_id": id }),
    ));
    assert!(
        markdown.contains("revision(s) for memory"),
        "the reference's header, got: {}",
        markdown
    );
    assert!(
        markdown.contains("- **Revision `"),
        "the reference's bullet, got: {}",
        markdown
    );
    // The snapshot holds the *pre-edit* content -- what the edit replaced.
    assert!(
        markdown.contains("the original wording"),
        "got: {}",
        markdown
    );

    let raw = text_of(&call(
        &server,
        "remind_me_history",
        json!({ "memory_id": id, "response_format": "json" }),
    ));
    let parsed: Value = serde_json::from_str(&raw).expect("json branch must parse");
    // An envelope, matching the reference -- not the bare array this
    // used to return.
    assert_eq!(parsed["memory_id"], id);
    assert_eq!(parsed["count"], 1);
    assert!(parsed["revisions"].is_array(), "got: {}", parsed);
}

/// The empty case has its own sentence in the reference rather than an
/// empty list, and a model reads that sentence.
/// Pins the default so the next drift is caught rather than re-derived.
/// The bounds already matched the reference; only this number had drifted
/// (#183), and nothing was asserting it.
#[test]
fn test_history_limit_defaults_to_the_references_ten() {
    let _handlers = handler_view();
    let parsed: HistoryInput = serde_json::from_value(json!({ "memory_id": "m1" })).expect("parse");
    assert_eq!(parsed.limit, 10);

    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    let listed = server
        .handle_request(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string())
        .unwrap();
    let declared = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "remind_me_history")
        .expect("remind_me_history")["inputSchema"]["properties"]["limit"]["default"]
        .clone();
    assert_eq!(
        declared, 10,
        "the declared schema must agree with the struct default"
    );
}

#[test]
fn test_history_with_no_revisions_says_so_in_markdown() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    let added: Value = serde_json::from_str(&text_of(&call(
        &server,
        "remind_me_add",
        json!({
            "content": "never edited"
        }),
    )))
    .unwrap();
    let id = added["id"].as_str().unwrap();

    let markdown = text_of(&call(
        &server,
        "remind_me_history",
        json!({ "memory_id": id }),
    ));
    assert!(
        markdown.contains("_No revision history for memory"),
        "got: {}",
        markdown
    );
}

#[test]
fn test_both_tools_declare_response_format_defaulting_to_markdown() {
    let _handlers = handler_view();
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    let listed = server
        .handle_request(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string())
        .unwrap();
    let tools = listed["result"]["tools"].as_array().unwrap().clone();

    for name in ["remind_me_stats", "remind_me_history"] {
        let tool = tools
            .iter()
            .find(|t| t["name"] == name)
            .unwrap_or_else(|| panic!("{} must be declared", name));
        let field = &tool["inputSchema"]["properties"]["response_format"];
        assert_eq!(field["default"], "markdown", "{} default", name);
        assert_eq!(field["type"], "string", "{} type", name);
    }
}

#[test]
fn test_server_status_carries_the_webhook() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    crate::test_env::remove_var(remind_me_core::embedder::EMBEDDING_BACKEND_ENV);
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let report: Value = serde_json::from_str(&text_of(&call(
        &server,
        "remind_me_server_status",
        json!({}),
    )))
    .unwrap();

    // Merged in by the MCP layer rather than gathered from the connection,
    // because that is where the endpoint's state lives.
    assert_eq!(report["webhook"]["enabled"], false);
    assert_eq!(report["schema_current"], true);
    // No REMIND_ME_REMOTE_MCP in the test environment, so the remote
    // connector (FT-05, #85) reports disabled the same way the others do.
    assert_eq!(report["remote"]["enabled"], false);
    assert_eq!(report["remote"]["host"], "127.0.0.1");
    // #90: no backend configured, so embeddings is not-implemented --
    // and an in-memory DB has no on-disk location for a dashboard PID
    // file, so dashboard reports not-implemented too (not "not running",
    // which would claim a check happened when none could).
    assert_eq!(report["embeddings"]["state"], "not_implemented");
    assert_eq!(report["dashboard"]["state"], "not_implemented");
}

#[test]
fn test_server_status_reports_embeddings_active_when_the_backend_is_configured_and_reachable() {
    // The only test that installs a live Ollama configuration. It runs
    // in a child process: `remind_me_add`, `remind_me_search` and every
    // status call reach `available_embedder`, so any test in this
    // binary could otherwise probe the fake daemon (or cache a failed
    // verdict) while these variables are set, whether or not it takes
    // `ENV_LOCK`. The parent never installs the variables; the child's
    // whole run, fake daemon join included, is bounded by the deadline.
    run_in_child(
        "test_server_status_reports_embeddings_active_when_the_backend_is_configured_and_reachable",
        std::time::Duration::from_secs(60),
        || {
            use std::net::TcpListener;
            let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());

            // A fake Ollama daemon answering the one "ping" probe
            // `available_embedder` makes.
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let handle = fake_ollama_once(listener, std::time::Duration::from_secs(20));

            crate::test_env::set_var(remind_me_core::embedder::EMBEDDING_BACKEND_ENV, "ollama");
            crate::test_env::set_var(
                remind_me_core::embedder::OLLAMA_URL_ENV,
                format!("http://127.0.0.1:{port}"),
            );
            crate::test_env::set_var(remind_me_core::embedder::EMBEDDING_DIM_ENV, "2");

            let db = Database::open_in_memory().unwrap();
            let server = McpServer::new(db);
            let report: Value = serde_json::from_str(&text_of(&call(
                &server,
                "remind_me_server_status",
                json!({}),
            )))
            .unwrap();

            crate::test_env::remove_var(remind_me_core::embedder::EMBEDDING_BACKEND_ENV);
            crate::test_env::remove_var(remind_me_core::embedder::OLLAMA_URL_ENV);
            crate::test_env::remove_var(remind_me_core::embedder::EMBEDDING_DIM_ENV);
            let served = handle.join().expect("fake daemon thread panicked");

            assert_eq!(
                report["embeddings"]["state"], "active",
                "expected active, got {:?}; fake daemon: {served:?}",
                report["embeddings"]
            );
            assert_eq!(served, Ok(()), "the fake daemon must have served the probe");
        },
    );
}

#[test]
fn test_server_status_reports_dashboard_running_from_a_live_pid_file() {
    // Calls `remind_me_server_status`, which runs the live embedding
    // probe -- see `ENV_LOCK`.
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let dir = std::env::temp_dir().join(format!(
        "rrm_mcp_dashboard_status_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("memories.db");
    let db = Database::open(&db_path).unwrap();

    // A fake dashboard answering GET /health, exactly what
    // `pid::dashboard_status`'s live check probes.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut buf = [0u8; 1024];
        let _ = stream.read(&mut buf);
        let body = r#"{"status":"ok"}"#;
        let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
        stream
            .write_all(response.as_bytes())
            .expect("write response");
    });

    let pid_path = remind_me_core::pid::pid_file_path(&db.store()).unwrap();
    let record = remind_me_core::pid::write_pid_file(&pid_path, "127.0.0.1", port).unwrap();

    let server = McpServer::new(db);
    let report: Value = serde_json::from_str(&text_of(&call(
        &server,
        "remind_me_server_status",
        json!({}),
    )))
    .unwrap();

    handle.join().unwrap();
    remind_me_core::pid::remove_pid_file(&pid_path);
    std::fs::remove_dir_all(&dir).ok();

    assert_eq!(report["dashboard"]["running"], true);
    assert_eq!(report["dashboard"]["url"], record.url);
    assert_eq!(report["dashboard"]["pid"], record.pid);
}

/// The bug this guards: `remind_me_server_status`'s Markdown renderer
/// looked for a `state` tag on every subsystem, but `dashboard`, `sync`,
/// `webhook` and `remote` are overwritten at dispatch with their own
/// untagged structs (see the JSON-mode test above) — so Markdown printed
/// `?` for all four regardless of their real state, even though the JSON
/// response for the same call carried the truth.
#[test]
fn test_server_status_markdown_reports_dashboard_state_instead_of_a_bare_question_mark() {
    // Calls `remind_me_server_status`, which runs the live embedding
    // probe -- see `ENV_LOCK`.
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let text = text_of(&call(
        &server,
        "remind_me_server_status",
        json!({"response_format": "markdown"}),
    ));

    assert!(
        text.contains("- dashboard: not running"),
        "expected a concrete dashboard line, got: {text}"
    );
    // ADR-0032: no sync, so no sync line at all.
    assert!(!text.contains("sync:"), "unexpected sync line: {text}");
    assert!(
        text.contains("- webhook: disabled"),
        "expected a concrete webhook line, got: {text}"
    );
    assert!(
        text.contains("- remote: disabled"),
        "expected a concrete remote line, got: {text}"
    );
    assert!(
        !text.contains(": ?"),
        "no subsystem line should be a bare '?': {text}"
    );
}

#[test]
fn test_stopping_the_webhook_is_safe_when_none_is_running() {
    let db = Database::open_in_memory().unwrap();
    let mut server = McpServer::new(db);

    server.stop_webhook();
    server.stop_webhook();

    assert!(!server.webhook_status().running);
}

#[test]
fn test_mcp_resources_and_prompts() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    let res_req = json!({ "jsonrpc": "2.0", "id": 2, "method": "resources/list" });
    let res_resp = server.handle_request(&res_req.to_string()).unwrap();
    assert_eq!(res_resp["result"]["resources"][0]["uri"], "memory://stats");

    let prompt_req = json!({ "jsonrpc": "2.0", "id": 3, "method": "prompts/list" });
    let prompt_resp = server.handle_request(&prompt_req.to_string()).unwrap();
    assert_eq!(
        prompt_resp["result"]["prompts"][0]["name"],
        "recall_context"
    );
}

/// `REMIND_ME_CODE_ROOTS` is process-global; distinct from `ENV_LOCK`
/// above, which serializes a different variable
/// (`REMIND_ME_EMBEDDING_BACKEND`) and would just add unrelated
/// contention if reused here.
static CODE_ROOTS_ENV_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn stale_candidates_returns_an_empty_list_when_unconfigured() {
    let _lock = CODE_ROOTS_ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    crate::test_env::remove_var(remind_me_core::code_refs::CODE_ROOTS_ENV);

    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    call(
        &server,
        "remind_me_add",
        json!({ "content": "see /tmp/whatever.rs" }),
    );

    let res = call(&server, "remind_me_stale_candidates", json!({}));
    assert!(res.get("isError").is_none());
    assert!(text_of(&res).contains("\"count\": 0"));
}

#[test]
fn stale_candidates_reports_a_deleted_anchor_end_to_end() {
    let _lock = CODE_ROOTS_ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let root = std::env::temp_dir().join(format!("rrm_mcp_coderefs_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let file = root.join("auth.rs");
    std::fs::write(&file, "fn login() {}\n").unwrap();
    crate::test_env::set_var(
        remind_me_core::code_refs::CODE_ROOTS_ENV,
        root.display().to_string(),
    );

    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    call(
        &server,
        "remind_me_add",
        json!({ "content": format!("don't touch {}", file.display()) }),
    );
    std::fs::remove_file(&file).unwrap();

    let res = call(&server, "remind_me_stale_candidates", json!({}));
    crate::test_env::remove_var(remind_me_core::code_refs::CODE_ROOTS_ENV);
    let _ = std::fs::remove_dir_all(&root);

    assert!(res.get("isError").is_none());
    let text = text_of(&res);
    assert!(text.contains("\"count\": 1"), "{text}");
    assert!(text.contains("\"deleted\""), "{text}");
}

#[test]
fn stale_candidates_response_reports_the_uncapped_total() {
    let _lock = CODE_ROOTS_ENV_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let root = std::env::temp_dir().join(format!("rrm_mcp_coderefs_total_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let file = root.join("auth.rs");
    std::fs::write(&file, "fn login() {}\n").unwrap();
    crate::test_env::set_var(
        remind_me_core::code_refs::CODE_ROOTS_ENV,
        root.display().to_string(),
    );

    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    for i in 0..5 {
        call(
            &server,
            "remind_me_add",
            json!({ "content": format!("memo {i}: don't touch {}", file.display()) }),
        );
    }
    std::fs::remove_file(&file).unwrap();

    let res = call(&server, "remind_me_stale_candidates", json!({ "limit": 2 }));
    crate::test_env::remove_var(remind_me_core::code_refs::CODE_ROOTS_ENV);
    let _ = std::fs::remove_dir_all(&root);

    assert!(res.get("isError").is_none());
    let body: Value = serde_json::from_str(&text_of(&res)).unwrap();
    assert_eq!(body["count"], 2, "the page stays capped at limit");
    assert_eq!(
        body["total_candidates"], 5,
        "total_candidates must be the real backlog, not just the page"
    );
}

#[test]
fn stale_candidates_schema_bounds_match_the_rust_side_clamp_constants() {
    let _handlers = handler_view();
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    let listed = server
        .handle_request(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string())
        .unwrap();
    let tools = listed["result"]["tools"].as_array().unwrap().clone();
    let tool = tools
        .iter()
        .find(|t| t["name"] == "remind_me_stale_candidates")
        .expect("remind_me_stale_candidates must still be declared");

    let limit_schema = &tool["inputSchema"]["properties"]["limit"];
    assert_eq!(
        limit_schema["minimum"].as_u64().unwrap() as usize,
        remind_me_core::STALE_CANDIDATES_LIMIT_MIN
    );
    assert_eq!(
        limit_schema["maximum"].as_u64().unwrap() as usize,
        remind_me_core::STALE_CANDIDATES_LIMIT_MAX
    );
}

#[test]
fn promotion_candidates_schema_bounds_match_the_rust_side_clamp_constants() {
    let _handlers = handler_view();
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);
    let listed = server
        .handle_request(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string())
        .unwrap();
    let tools = listed["result"]["tools"].as_array().unwrap().clone();
    let tool = tools
        .iter()
        .find(|t| t["name"] == "remind_me_promotion_candidates")
        .expect("remind_me_promotion_candidates must still be declared");

    let limit_schema = &tool["inputSchema"]["properties"]["limit"];
    assert_eq!(
        limit_schema["minimum"].as_u64().unwrap() as usize,
        remind_me_core::PROMOTION_LIMIT_MIN
    );
    assert_eq!(
        limit_schema["maximum"].as_u64().unwrap() as usize,
        remind_me_core::PROMOTION_LIMIT_MAX
    );
}

#[test]
fn promotion_candidates_response_reports_an_uncapped_total_candidates_field() {
    let db = Database::open_in_memory().unwrap();
    let server = McpServer::new(db);

    // A capture that has never been decomposed is a capture_to_fact
    // candidate (see promotion::capture_candidates); one is enough to
    // prove the field is present and a real count, without needing to
    // exercise the fact_to_scenario/scenario_to_persona thresholds too.
    call(
        &server,
        "remind_me_auto_capture",
        json!({ "conversation": "raw transcript", "summary": "a summary" }),
    );

    let res = call(
        &server,
        "remind_me_promotion_candidates",
        json!({ "rung": "capture_to_fact" }),
    );
    assert!(res.get("isError").is_none());
    let body: Value = serde_json::from_str(&text_of(&res)).unwrap();
    assert!(
        body.get("total_candidates").is_some(),
        "total_candidates must be present in the response: {body}"
    );
}

/// `remind_me_add` of a decision mentioning `Postgres` that claims the
/// session store uses `object`, with `extra` arguments merged in.
fn add_decision(server: &McpServer, content: &str, object: &str, extra: Value) -> Value {
    let mut args = json!({
        "content": content,
        "memory_type": "decision",
        "metadata": { "rationale": "r" },
        "subject": "session store",
        "predicate": "uses",
        "object": object,
        "entities": [{ "name": "Postgres" }],
        "extract": false,
    });
    args.as_object_mut()
        .unwrap()
        .extend(extra.as_object().cloned().unwrap_or_default());
    call(server, "remind_me_add", args)
}

#[test]
fn add_of_a_decision_returns_its_conflicts_in_json_and_markdown() {
    let server = McpServer::new(Database::open_in_memory().unwrap());
    let old: Value = serde_json::from_str(&text_of(&add_decision(
        &server,
        "Use Postgres for the session store",
        "Postgres",
        json!({}),
    )))
    .unwrap();
    assert!(old.get("contradiction_candidates").is_none(), "{old}");

    let json_reply: Value = serde_json::from_str(&text_of(&add_decision(
        &server,
        "Use Redis for the session store",
        "Redis",
        json!({}),
    )))
    .unwrap();
    let found = &json_reply["contradiction_candidates"];
    assert_eq!(found.as_array().map(Vec::len), Some(1), "{json_reply}");
    assert_eq!(found[0]["memory"]["id"], old["id"]);
    assert_eq!(found[0]["reason"], "same_claim");

    let markdown = text_of(&add_decision(
        &server,
        "Use Memcached for the session store",
        "Memcached",
        json!({ "response_format": "markdown" }),
    ));
    assert!(markdown.contains("May contradict"), "{markdown}");
    assert!(markdown.contains(old["id"].as_str().unwrap()), "{markdown}");
}

#[test]
fn sensitive_decisions_never_surface_as_conflicts() {
    let server = McpServer::new(Database::open_in_memory().unwrap());
    // One sensitive decision on the same claim, one sharing the entity
    // and the topic: both would be conflicts if they were not sensitive.
    add_decision(
        &server,
        "Use Postgres for the session store SECRETMARK",
        "Postgres",
        json!({ "sensitive": true }),
    );
    call(
        &server,
        "remind_me_add",
        json!({
            "content": "Use Valkey for the session store SECRETMARK",
            "memory_type": "decision",
            "metadata": { "rationale": "r" },
            "entities": [{ "name": "Postgres" }],
            "extract": false,
            "sensitive": true,
        }),
    );

    let json_text = text_of(&add_decision(
        &server,
        "Use Redis for the session store",
        "Redis",
        json!({}),
    ));
    let markdown = text_of(&add_decision(
        &server,
        "Use Memcached for the session store",
        "Memcached",
        json!({ "response_format": "markdown" }),
    ));

    let reply: Value = serde_json::from_str(&json_text).unwrap();
    // Only the sensitive decisions preceded it, so it has no conflicts;
    // the markdown add then conflicts with this one alone.
    assert!(reply.get("contradiction_candidates").is_none(), "{reply}");
    assert!(!json_text.contains("SECRETMARK"), "{json_text}");
    assert!(!markdown.contains("SECRETMARK"), "{markdown}");
}
