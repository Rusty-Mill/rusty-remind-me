//! Coverage for `GET /api/dialogs` and `GET /api/dialogs/{capture_id}`
//! (#1651, D214, D215): read-only dialog browse and reader.

mod common;
use common::{authed_get, KEY};
use remind_me_api::ApiServer;
use remind_me_core::capture::auto_capture;
use remind_me_core::db::memories::{Memories, NewMemory};
use remind_me_core::db::Store;
use remind_me_core::{AutoCaptureInput, DIALOG_CATEGORY};
use serde_json::json;

fn seeded(name: &str, seed: impl FnOnce(&Store<'_>)) -> (ApiServer, std::path::PathBuf) {
    let (server, root) = common::seeded_server(name, seed);
    (server.with_api_key(Some(KEY.to_string())), root)
}

fn capture(store: &Store<'_>, conversation: &str, title: &str) -> String {
    let input = AutoCaptureInput {
        conversation: conversation.to_string(),
        summary: format!("summary of {title}"),
        title: title.to_string(),
        tags: Vec::new(),
        category: "conversation".to_string(),
        metadata: json!({}),
        project: None,
    };
    auto_capture(store, &input).unwrap().capture_id
}

/// A dialog row written directly, for dates, chunks and flags a capture
/// cannot set.
fn dialog_row(
    store: &Store<'_>,
    id: &str,
    body: &str,
    at: &str,
    edit: impl FnOnce(&mut NewMemory),
) {
    let mut row = NewMemory::new(id, body, at);
    row.category = DIALOG_CATEGORY.to_string();
    edit(&mut row);
    Memories::new(store).insert(&row).unwrap();
}

fn done(root: std::path::PathBuf) {
    std::fs::remove_dir_all(root).unwrap();
}

// ---------------------------------------------------------------------------
// GET /api/dialogs
// ---------------------------------------------------------------------------

#[test]
fn an_empty_store_lists_no_dialogs() {
    let (server, root) = seeded("dialogs-empty", |_| {});
    let body = authed_get(&server, "/api/dialogs").json();
    assert_eq!(body["items"], json!([]));
    assert_eq!(body["total"], 0);
    assert_eq!(body["has_more"], false);
    let dated = authed_get(&server, "/api/dialogs?since=2026-01-01T00:00:00Z").json();
    assert_eq!(dated["items"], json!([]));
    done(root);
}

#[test]
fn dialogs_list_newest_first_with_source_time_and_title_only() {
    let (server, root) = seeded("dialogs-list", |store| {
        capture(store, "first exchange", "First");
        capture(store, "second exchange", "Second");
    });
    let body = authed_get(&server, "/api/dialogs").json();
    let items = body["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "summaries are not dialogs: {body}");
    assert_eq!(body["total"], 2);
    assert_eq!(items[0]["preview"], "second exchange");
    assert_eq!(items[0]["title"], "Second");
    assert!(items[0]["source"].is_string());
    assert!(items[0]["created_at"].is_string());
    assert!(items[0]["capture_id"].is_string());
    assert!(
        items[0].get("content").is_none(),
        "a list item carries no body"
    );
    done(root);
}

#[test]
fn a_window_bounds_the_list_and_until_is_exclusive() {
    let (server, root) = seeded("dialogs-window", |store| {
        dialog_row(
            store,
            "d-nov",
            "november",
            "2026-11-15T12:00:00+00:00",
            |_| {},
        );
        dialog_row(
            store,
            "d-dec",
            "december",
            "2026-12-01T00:00:00+00:00",
            |_| {},
        );
    });
    let nov = authed_get(
        &server,
        "/api/dialogs?since=2026-11-01T00:00:00Z&until=2026-12-01T00:00:00Z",
    )
    .json();
    let ids: Vec<&str> = nov["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["d-nov"], "until is exclusive: {nov}");
    assert_eq!(nov["total"], 1);

    let from_dec = authed_get(&server, "/api/dialogs?since=2026-12-01T00:00:00Z").json();
    assert_eq!(from_dec["items"][0]["id"], "d-dec", "since is inclusive");
    assert_eq!(from_dec["items"].as_array().unwrap().len(), 1);
    done(root);
}

/// Search ranks a dated listing by confidence and trust; browsing is by time.
#[test]
fn a_dated_window_lists_newest_first_whatever_the_confidence() {
    let (server, root) = seeded("dialogs-window-order", |store| {
        dialog_row(store, "old", "older", "2026-11-10T00:00:00+00:00", |_| {});
        dialog_row(store, "new", "newer", "2026-11-20T00:00:00+00:00", |r| {
            r.confidence = 0.1
        });
        dialog_row(store, "mid", "middle", "2026-11-15T00:00:00+01:00", |_| {});
    });
    let body = authed_get(&server, "/api/dialogs?since=2026-11-01T00:00:00Z&limit=2").json();
    let ids: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["new", "mid"], "{body}");
    assert_eq!(body["total"], 3);
    assert_eq!(body["has_more"], true);
    let rest = authed_get(
        &server,
        "/api/dialogs?since=2026-11-01T00:00:00Z&limit=2&offset=2",
    )
    .json();
    assert_eq!(rest["items"][0]["id"], "old");
    assert_eq!(rest["has_more"], false);
    done(root);
}

/// The contract for mixed UTC offsets: a dated window is in exact time order;
/// the unbounded list keeps the `memories` list order, exactly as
/// `GET /api/memories` pages it.
#[test]
fn mixed_offsets_are_exact_in_a_window_and_match_memories_unbounded() {
    let (server, root) = seeded("dialogs-mixed-offsets", |store| {
        // Instants: a 08:00Z, b 09:00Z, c 10:00Z; stored text sorts b, a, c.
        dialog_row(store, "a", "a", "2026-11-15T10:00:00+02:00", |_| {});
        dialog_row(store, "b", "b", "2026-11-15T09:00:00+00:00", |_| {});
        dialog_row(store, "c", "c", "2026-11-15T11:00:00+01:00", |_| {});
    });
    let ids = |path: &str, key: &str| -> Vec<String> {
        let mut out = Vec::new();
        for offset in [0, 2] {
            let body = authed_get(&server, &format!("{path}&limit=2&offset={offset}")).json();
            for item in body[key].as_array().unwrap() {
                out.push(item["id"].as_str().unwrap().to_string());
            }
        }
        out
    };
    let dated = ids("/api/dialogs?since=2026-11-01T00:00:00Z", "items");
    assert_eq!(dated, ["c", "b", "a"], "exact across the page boundary");
    let unbounded = ids("/api/dialogs?x=1", "items");
    let memories = ids("/api/memories?category=dialog", "memories");
    assert_eq!(
        unbounded, memories,
        "the unbounded list pages as /api/memories does"
    );
    assert_eq!(unbounded.len(), 3);
    done(root);
}

#[test]
fn an_empty_range_lists_nothing() {
    let (server, root) = seeded("dialogs-empty-range", |store| {
        dialog_row(store, "d1", "body", "2026-11-15T12:00:00+00:00", |_| {});
    });
    let body = authed_get(
        &server,
        "/api/dialogs?since=2025-01-01T00:00:00Z&until=2025-02-01T00:00:00Z",
    )
    .json();
    assert_eq!(body["items"], json!([]));
    assert_eq!(body["has_more"], false);
    done(root);
}

#[test]
fn a_bad_bound_or_a_backwards_window_is_a_400() {
    let (server, root) = seeded("dialogs-bad-window", |_| {});
    assert_eq!(
        authed_get(&server, "/api/dialogs?since=not-a-date").status,
        400
    );
    let backwards = authed_get(
        &server,
        "/api/dialogs?since=2026-02-01T00:00:00Z&until=2026-01-01T00:00:00Z",
    );
    assert_eq!(backwards.status, 400);
    assert!(backwards.json()["error"]
        .as_str()
        .unwrap()
        .contains("until"));
    done(root);
}

#[test]
fn a_dated_window_pages_with_has_more() {
    let (server, root) = seeded("dialogs-page", |store| {
        for day in 1..=3 {
            let at = format!("2026-11-0{day}T00:00:00+00:00");
            dialog_row(store, &format!("d{day}"), "body", &at, |_| {});
        }
    });
    let path = "/api/dialogs?since=2026-11-01T00:00:00Z&limit=2";
    let first = authed_get(&server, path).json();
    assert_eq!(first["items"][0]["id"], "d3");
    assert_eq!(first["has_more"], true);
    let second = authed_get(&server, &format!("{path}&offset=2")).json();
    assert_eq!(second["items"][0]["id"], "d1");
    assert_eq!(second["has_more"], false);
    done(root);
}

#[test]
fn a_sensitive_dialog_is_listed_only_on_request() {
    let (server, root) = seeded("dialogs-sensitive-list", |store| {
        dialog_row(
            store,
            "d-secret",
            "secret",
            "2026-11-15T12:00:00+00:00",
            |r| r.sensitive = true,
        );
    });
    for window in ["", "&since=2026-11-01T00:00:00Z"] {
        let hidden = authed_get(&server, &format!("/api/dialogs?limit=10{window}")).json();
        assert_eq!(hidden["items"], json!([]), "hidden by default ({window})");
        let shown = authed_get(
            &server,
            &format!("/api/dialogs?include_sensitive=1{window}"),
        )
        .json();
        assert_eq!(shown["items"][0]["id"], "d-secret");
    }
    done(root);
}

#[test]
fn a_long_dialog_lists_a_short_preview() {
    let long = "é".repeat(200_000);
    let (server, root) = seeded("dialogs-long-list", |store| {
        capture(store, &long, "Long");
    });
    let item = &authed_get(&server, "/api/dialogs").json()["items"][0];
    assert_eq!(item["chars"], 200_000);
    assert_eq!(item["preview"].as_str().unwrap().chars().count(), 280);
    done(root);
}

// ---------------------------------------------------------------------------
// GET /api/dialogs/{capture_id}
// ---------------------------------------------------------------------------

#[test]
fn a_capture_reads_its_whole_dialog_and_links_its_summary() {
    let long = "line of a long dialog\n".repeat(20_000);
    let mut id = String::new();
    let (server, root) = seeded("dialogs-read-long", |store| {
        id = capture(store, &long, "Long read");
    });
    let response = authed_get(&server, &format!("/api/dialogs/{id}"));
    assert_eq!(response.status, 200);
    let body = response.json();
    assert_eq!(body["capture_id"], id);
    assert_eq!(body["title"], "Long read");
    assert_eq!(body["parts"].as_array().unwrap().len(), 1);
    assert_eq!(body["parts"][0]["content"], long, "the whole verbatim text");
    assert!(body["summary"]["id"].is_string());
    done(root);
}

#[test]
fn a_chunked_dialog_reads_in_chunk_order() {
    let (server, root) = seeded("dialogs-chunks", |store| {
        for (id, chunk) in [("c-b", 1), ("c-a", 2), ("c-c", 0)] {
            dialog_row(
                store,
                id,
                &format!("part {chunk}"),
                "2026-11-15T12:00:00+00:00",
                |r| {
                    r.capture_id = Some("cap-1".into());
                    r.chunk_index = Some(chunk);
                },
            );
        }
    });
    let body = authed_get(&server, "/api/dialogs/cap-1").json();
    let parts: Vec<&str> = body["parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["content"].as_str().unwrap())
        .collect();
    assert_eq!(parts, ["part 0", "part 1", "part 2"]);
    assert!(body["summary"].is_null());
    done(root);
}

#[test]
fn an_unknown_capture_is_a_404() {
    let (server, root) = seeded("dialogs-404", |_| {});
    assert_eq!(
        authed_get(&server, "/api/dialogs/no-such-capture").status,
        404
    );
    done(root);
}

/// Visibility is per row, as on every `memories` read: a sensitive part is
/// left out of both the list and the reader unless asked for, and the
/// visible part the list shows can be opened.
#[test]
fn a_sensitive_part_is_left_out_of_list_and_reader_unless_asked() {
    let (server, root) = seeded("dialogs-sensitive-read", |store| {
        dialog_row(store, "s-0", "open", "2026-11-15T12:00:00+00:00", |r| {
            r.capture_id = Some("cap-s".into());
            r.chunk_index = Some(0);
        });
        dialog_row(store, "s-1", "secret", "2026-11-15T12:00:00+00:00", |r| {
            r.capture_id = Some("cap-s".into());
            r.chunk_index = Some(1);
            r.sensitive = true;
        });
    });
    let listed = authed_get(&server, "/api/dialogs").json();
    let ids: Vec<&str> = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["s-0"]);

    let read = authed_get(&server, "/api/dialogs/cap-s").json();
    let parts: Vec<&str> = read["parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["content"].as_str().unwrap())
        .collect();
    assert_eq!(parts, ["open"], "the secret part never shows: {read}");
    assert!(!read.to_string().contains("secret"));

    let shown = authed_get(&server, "/api/dialogs/cap-s?include_sensitive=1").json();
    assert_eq!(shown["parts"].as_array().unwrap().len(), 2);
    done(root);
}

#[test]
fn a_capture_with_only_hidden_dialog_rows_is_a_404() {
    let (server, root) = seeded("dialogs-all-hidden", |store| {
        dialog_row(store, "h-0", "secret", "2026-11-15T12:00:00+00:00", |r| {
            r.capture_id = Some("cap-h".into());
            r.sensitive = true;
        });
        dialog_row(store, "q-0", "held", "2026-11-15T12:00:00+00:00", |r| {
            r.capture_id = Some("cap-q".into());
            r.metadata = json!({ "quarantined": true });
        });
    });
    assert_eq!(authed_get(&server, "/api/dialogs/cap-h").status, 404);
    assert_eq!(authed_get(&server, "/api/dialogs/cap-q").status, 404);
    assert_eq!(
        authed_get(&server, "/api/dialogs/cap-q?include_sensitive=1").status,
        404
    );
    let listed = authed_get(&server, "/api/dialogs?include_sensitive=1").json();
    let ids: Vec<&str> = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["h-0"], "quarantined rows stay out of the list too");
    done(root);
}

#[test]
fn dialog_routes_are_read_only() {
    let (server, root) = seeded("dialogs-read-only", |_| {});
    for method in ["POST", "PUT", "DELETE"] {
        let response = common::authed_json(&server, method, "/api/dialogs/x", "{}");
        assert_eq!(response.status, 405, "{method} must not be routed");
    }
    done(root);
}
