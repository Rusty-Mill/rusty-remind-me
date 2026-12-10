//! End-to-end coverage for the store daemon (ADR-0023 phase 2).
//!
//! These run the real binary with `REMIND_ME_DAEMON=1` (and `0` for the
//! in-process comparison), so the first client starts a real detached daemon and every later one talks to it over
//! loopback. Each test has its own database directory, so its own daemon,
//! and stops it on the way out, pass or fail.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_rusty-remind-me");

/// A scratch store whose daemon is stopped on drop.
struct Scratch {
    db: PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "rrm-daemon-test-{}-{}-{}",
            name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self {
            db: dir.join("remind_me.db"),
        }
    }

    fn command(&self, daemon: bool) -> Command {
        let mut command = Command::new(BIN);
        command
            .env("REMIND_ME_DB_PATH", &self.db)
            .env("REMIND_ME_AUTO_UPDATE_CHECK", "0");
        if daemon {
            command.env("REMIND_ME_DAEMON", "1");
        } else {
            command.env("REMIND_ME_DAEMON", "0");
        }
        command
    }

    fn run(&self, daemon: bool, args: &[&str]) -> Output {
        self.command(daemon).args(args).output().unwrap()
    }

    fn run_ok(&self, daemon: bool, args: &[&str]) -> String {
        let out = self.run(daemon, args);
        assert!(
            out.status.success(),
            "{args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        if daemon {
            assert!(
                !stderr.contains("not using the store daemon"),
                "{args:?} fell back: {stderr}"
            );
        }
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    fn daemon_status(&self) -> Option<Value> {
        let out = self.run(false, &["daemon", "status"]);
        out.status
            .success()
            .then(|| serde_json::from_slice(&out.stdout).unwrap())
    }

    fn dir(&self) -> &Path {
        self.db.parent().unwrap()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = self.run(false, &["daemon", "stop"]);
    }
}

#[test]
fn stop_does_not_report_not_running_while_the_daemon_lock_is_held() {
    let store = Scratch::new("stopping");
    let endpoint = remind_me_core::daemon::endpoint::Endpoint::for_db(&store.db);
    let lock = endpoint.try_lock().unwrap().unwrap();
    let out = store.run(false, &["daemon", "stop"]);
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("shutdown is not confirmed"));
    drop(lock);
    assert_eq!(
        store.run_ok(false, &["daemon", "stop"]).trim(),
        "not running"
    );
}

#[test]
fn cli_commands_through_the_daemon_print_what_they_print_in_process() {
    let store = Scratch::new("cli");
    assert!(
        store.daemon_status().is_none(),
        "nothing runs before a client"
    );

    let added = store.run_ok(
        true,
        &["add", "the daemon keeps the store", "--tags", "phase2"],
    );
    assert!(added.starts_with("Added memory: "), "{added}");
    let status = store
        .daemon_status()
        .expect("the first client started a daemon");
    assert_ne!(status["pid"], std::process::id());

    // The same bytes either way. The engine store has one opener, so the
    // daemon lets go of it before the in-process runs.
    let commands = [
        &["list", "--json"][..],
        &["list"][..],
        &["search", "store", "--json"][..],
        &["get", added.trim().trim_start_matches("Added memory: ")][..],
    ];
    let through_daemon: Vec<String> = commands.iter().map(|a| store.run_ok(true, a)).collect();
    assert_eq!(store.run_ok(false, &["daemon", "stop"]).trim(), "stopped");
    for (args, via_daemon) in commands.iter().zip(&through_daemon) {
        assert_eq!(
            via_daemon,
            &store.run_ok(false, args),
            "{args:?} differs through the daemon"
        );
    }

    store.run_ok(true, &["wiki-write", "p2", "Phase 2", "The daemon."]);
    let page: Value = serde_json::from_str(&store.run_ok(true, &["wiki-read", "p2"])).unwrap();
    assert_eq!(page["title"], "Phase 2");
    let stats: Value = serde_json::from_str(&store.run_ok(true, &["stats"])).unwrap();
    assert_eq!(stats["total_memories"], 1);

    assert_eq!(store.run_ok(false, &["daemon", "stop"]).trim(), "stopped");
    assert!(store.daemon_status().is_none());
}

#[test]
fn a_client_with_other_settings_falls_back_and_says_why() {
    let store = Scratch::new("mismatch");
    store.run_ok(true, &["add", "started under the default settings"]);

    let out = store
        .command(true)
        .env("REMIND_ME_OUTBOX_RETENTION_DAYS", "3")
        .args(["list", "--json"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("not using the store daemon"), "{stderr}");
    assert!(
        stderr.contains("REMIND_ME_OUTBOX_RETENTION_DAYS"),
        "{stderr}"
    );
    // The daemon holds the engine store, so the fallback cannot open it
    // beside the daemon: it fails, and says how to release it.
    assert!(!out.status.success());
    assert!(stderr.contains("rusty-remind-me daemon stop"), "{stderr}");
    // The error that ends the run names the root cause, not only the lock
    // (card #755): the fallback notice above it is easy to miss in a log.
    let last = stderr
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("");
    assert!(
        last.contains("REMIND_ME_OUTBOX_RETENTION_DAYS"),
        "the final error should name the differing setting: {stderr}"
    );

    // A per-session setting is not a mismatch.
    let out = store
        .command(true)
        .env("REMIND_ME_CLIENT", "someone-else")
        .args(["list"])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("not using the store daemon"), "{stderr}");
}

#[test]
fn mcp_over_stdio_relays_to_the_daemon_with_its_own_session() {
    let store = Scratch::new("mcp");
    let mut server = store
        .command(true)
        .arg("server")
        .env("REMIND_ME_CLIENT", "from-env")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = server.stdin.take().unwrap();
    let mut stdout = BufReader::new(server.stdout.take().unwrap());
    let mut ask = |request: Value| -> Value {
        writeln!(stdin, "{request}").unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };

    let init = ask(json!({
        "jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": { "protocolVersion": "2025-06-18",
                    "clientInfo": { "name": "daemon-test", "version": "1" } }
    }));
    assert_eq!(init["result"]["serverInfo"]["name"], "rusty_remind_me");
    let added = ask(json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": { "name": "remind_me_add",
                    "arguments": { "content": "written over MCP through the daemon" } }
    }));
    assert!(added.get("error").is_none(), "{added}");

    assert!(
        store.daemon_status().is_some(),
        "the MCP client started a daemon"
    );
    drop(stdin);
    assert!(server.wait().unwrap().success());

    let listed: Value = serde_json::from_str(&store.run_ok(true, &["list", "--json"])).unwrap();
    let memory = &listed["memories"][0];
    assert_eq!(memory["content"], "written over MCP through the daemon");
    // The handshake identity of this session, not the daemon's environment
    // and not whichever client shook hands last.
    assert_eq!(memory["client"], "daemon-test/1");
}

#[test]
fn the_dashboard_api_is_relayed_to_the_daemon() {
    let store = Scratch::new("api");
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let mut api = store
        .command(true)
        .args(["api", &port.to_string()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut banner = String::new();
    BufReader::new(api.stdout.take().unwrap())
        .read_line(&mut banner)
        .unwrap();
    assert!(banner.contains("via the store daemon"), "{banner}");

    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(
        stream,
        "GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");

    api.kill().unwrap();
    let _ = api.wait();
    assert!(store.dir().join("remind_me.db.daemon.json").exists());
}

/// Every file under `dir`: relative name, size and a hash of its bytes.
fn fingerprint(dir: &Path) -> Vec<String> {
    use std::hash::{Hash, Hasher};
    fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path, root, out);
                continue;
            }
            let bytes = std::fs::read(&path).unwrap();
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            bytes.hash(&mut hasher);
            let name = path.strip_prefix(root).unwrap().display().to_string();
            out.push(format!("{name} {} {:x}", bytes.len(), hasher.finish()));
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

/// A real daemon on a fenced SQLite store (R4 write fence): reads answer,
/// writes are refused, and the store directory is byte-identical afterwards.
#[test]
fn a_read_only_daemon_serves_reads_and_leaves_the_store_untouched() {
    let store = Scratch::new("read-only");
    {
        let db = remind_me_core::Database::create_sqlite(&store.db).unwrap();
        remind_me_core::db::queries::add_memory(
            &db.store(),
            remind_me_core::MemoryAddInput {
                content: "quokka sighting at the lake".into(),
                category: "fact".into(),
                source: "manual".into(),
                metadata: json!({}),
                ..Default::default()
            },
        )
        .unwrap();
    }
    let store_dir = store.dir().join("remind_me.sqlite");
    let before = fingerprint(&store_dir);
    assert!(!before.iter().any(|f| f.contains("-wal")), "{before:?}");

    // Side stores pointed inside the scratch directory, so a write that got
    // past the fence would land where this test can see it, not in the
    // developer's real wiki or archive.
    let wiki = store.dir().join("wiki");
    let archive = store.dir().join("archive");
    let fenced = |args: &[&str]| {
        store
            .command(true)
            .env("REMIND_ME_WIKI_DIR", &wiki)
            .env("REMIND_ME_ARCHIVE_DIR", &archive)
            .env("REMIND_ME_STORE", "sqlite")
            .env("REMIND_ME_READ_ONLY", "1")
            .args(args)
            .output()
            .unwrap()
    };

    let found = fenced(&["search", "quokka", "--json"]);
    assert!(
        found.status.success(),
        "{}",
        String::from_utf8_lossy(&found.stderr)
    );
    assert!(String::from_utf8_lossy(&found.stdout).contains("quokka"));
    assert!(store.daemon_status().is_some(), "a daemon is serving");

    for refused in [
        &["add", "never lands"][..],
        &["wiki-write", "p", "Page", "never lands"][..],
    ] {
        let out = fenced(refused);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success(), "{refused:?} succeeded");
        assert!(stderr.contains("read-only"), "{refused:?}: {stderr}");
    }
    // Give any (wrongly started) background worker a chance to write.
    std::thread::sleep(std::time::Duration::from_millis(1500));

    assert_eq!(store.run_ok(false, &["daemon", "stop"]).trim(), "stopped");
    assert_eq!(
        fingerprint(&store_dir),
        before,
        "the store directory changed under a read-only daemon"
    );
    for side in [&wiki, &archive] {
        let files = if side.exists() {
            fingerprint(side)
        } else {
            Vec::new()
        };
        assert!(files.is_empty(), "{} written: {files:?}", side.display());
    }
    let siblings: Vec<_> = std::fs::read_dir(store.dir())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains("wiki") || n.contains("blobs") || n.contains("archive"))
        .collect();
    assert!(siblings.is_empty(), "side stores created: {siblings:?}");
}
