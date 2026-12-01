//! `POST`/`GET /api/research/distill/auto`: the dashboard starting a research
//! distill (Mill Board #1311) and watching it, with a fake distiller standing
//! in for the model.

mod common;
use common::{authed_get, authed_json, authed_server, unauthed_json, Response};
use remind_me_api::{ApiServer, Distiller};
use remind_me_core::research_distill::{DistillReport, DistilledArtifact};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PATH: &str = "/api/research/distill/auto";

/// Each run's `(limit, dry_run)`, in order.
type Asked = Arc<Mutex<Vec<(usize, bool)>>>;

/// A distiller that answers `result` once `release` sends it a go; it
/// records each run's `(limit, dry_run)`.
fn gated(result: Result<DistillReport, String>) -> (Arc<Distiller>, Sender<()>, Asked) {
    let (release, gate): (Sender<()>, Receiver<()>) = channel();
    let gate = Mutex::new(gate);
    let asked = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&asked);
    let distiller: Arc<Distiller> = Arc::new(move |_db, limit, dry_run| {
        seen.lock().unwrap().push((limit, dry_run));
        gate.lock().unwrap().recv().unwrap();
        result.clone()
    });
    (distiller, release, asked)
}

/// The status once the run has finished, polled for up to five seconds.
fn finished(server: &ApiServer) -> Response {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let status = authed_get(server, PATH);
        if status.json()["running"] == false || Instant::now() > deadline {
            return status;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_run_starts_at_once_refuses_a_second_and_reports_when_done() {
    let report = DistillReport {
        dry_run: false,
        pending: 7,
        distilled: vec![DistilledArtifact {
            artifact_id: "a1".into(),
            title: Some("Websites Should Be Printable".into()),
            memories: vec!["mem_1".into(), "mem_2".into()],
            truncated: false,
        }],
        failed: Vec::new(),
    };
    let (distiller, release, asked) = gated(Ok(report));
    let (server, root) = authed_server("distill-run");
    let server = server.with_auto_distiller(distiller);

    let idle = authed_get(&server, PATH);
    assert_eq!(idle.status, 200);
    assert_eq!(idle.json()["running"], false);
    assert_eq!(idle.json()["limit"], 0);

    let started = authed_json(&server, "POST", PATH, r#"{"limit": 3}"#);
    assert_eq!(started.status, 202);
    assert_eq!(started.json()["running"], true);
    assert_eq!(started.json()["limit"], 3);
    assert_eq!(started.json()["dry_run"], false);

    let second = authed_json(&server, "POST", PATH, "{}");
    assert_eq!(second.status, 409);
    assert!(second.json()["error"]
        .as_str()
        .unwrap()
        .contains("distill is already running"));

    // The wiki compile is a separate run: its slot is still free here.
    assert_eq!(
        authed_get(&server, "/api/wiki/compile/auto").json()["running"],
        false
    );

    release.send(()).unwrap();
    let done = finished(&server).json();
    assert_eq!(done["report"]["pending"], 7);
    assert_eq!(done["report"]["distilled"][0]["memories"][1], "mem_2");
    assert_eq!(
        *asked.lock().unwrap(),
        [(3, false)],
        "the second start never ran"
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn an_empty_start_takes_the_default_and_a_dry_run_is_passed_through() {
    let (distiller, release, asked) = gated(Err("no artifact store beside the database".into()));
    let (server, root) = authed_server("distill-defaults");
    let server = server.with_auto_distiller(distiller);

    assert_eq!(authed_json(&server, "POST", PATH, "").status, 202);
    release.send(()).unwrap();
    let done = finished(&server).json();
    assert!(done["error"].as_str().unwrap().contains("artifact store"));
    assert!(done.get("report").is_none());

    assert_eq!(
        authed_json(&server, "POST", PATH, r#"{"limit": 20, "dry_run": true}"#).status,
        202
    );
    release.send(()).unwrap();
    finished(&server);
    assert_eq!(
        *asked.lock().unwrap(),
        [
            (remind_me_core::research_distill::DEFAULT_LIMIT, false),
            (20, true)
        ]
    );
    std::fs::remove_dir_all(&root).unwrap();
}

/// The worker runs as the request's caller, so the memories it writes are
/// stamped with the requester's client, not the server's.
#[test]
fn the_run_writes_as_the_caller_that_started_it() {
    let seen = Arc::new(Mutex::new(None));
    let record = Arc::clone(&seen);
    let distiller: Arc<Distiller> = Arc::new(move |_, _, _| {
        *record.lock().unwrap() = Some(remind_me_core::sync::current_caller().credential);
        Ok(DistillReport::default())
    });
    let (server, root) = authed_server("distill-caller");
    let server = server.with_auto_distiller(distiller);

    assert_eq!(authed_json(&server, "POST", PATH, "{}").status, 202);
    finished(&server);
    let credential = seen.lock().unwrap().clone().expect("the run ran");
    assert_eq!(
        credential,
        Some(remind_me_core::clients::Credential::ApiKey(
            remind_me_core::api_keys::DEFAULT_KEY_NAME.into()
        ))
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_panicking_run_does_not_stay_running() {
    let distiller: Arc<Distiller> = Arc::new(|_, _, _| panic!("model adapter bug"));
    let (server, root) = authed_server("distill-panic");
    let server = server.with_auto_distiller(distiller);

    assert_eq!(authed_json(&server, "POST", PATH, "{}").status, 202);
    let done = finished(&server).json();
    assert_eq!(done["running"], false);
    assert!(done["error"].as_str().unwrap().contains("panicked"));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_bad_start_is_refused_before_anything_runs() {
    let (distiller, _release, asked) = gated(Ok(DistillReport::default()));
    let (server, root) = authed_server("distill-bounds");
    let server = server.with_auto_distiller(distiller);

    for body in [
        r#"{"limit": 0}"#,
        r#"{"limit": 21}"#,
        r#"{"limit": "2"}"#,
        r#"{"dry_run": "yes"}"#,
        "{",
    ] {
        assert_eq!(
            authed_json(&server, "POST", PATH, body).status,
            400,
            "{body}"
        );
    }
    assert_eq!(unauthed_json(&server, "POST", PATH, "{}").status, 401);
    assert_eq!(authed_json(&server, "DELETE", PATH, "").status, 405);
    assert!(asked.lock().unwrap().is_empty());
    std::fs::remove_dir_all(&root).unwrap();
}
