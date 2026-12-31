//! Coverage for `GET /api/memories?since=&until=` (#1690, the dated list
//! approved on #764): the Timeline's one read.

mod common;
use common::{authed_get, KEY};
use remind_me_api::ApiServer;
use remind_me_core::db::memories::{Memories, NewMemory};
use remind_me_core::db::Store;
use remind_me_core::DIALOG_CATEGORY;
use serde_json::Value;

fn seeded(name: &str, seed: impl FnOnce(&Store<'_>)) -> (ApiServer, std::path::PathBuf) {
    let (server, root) = common::seeded_server(name, seed);
    (server.with_api_key(Some(KEY.to_string())), root)
}

fn row(store: &Store<'_>, id: &str, at: &str, edit: impl FnOnce(&mut NewMemory)) {
    let mut row = NewMemory::new(id, format!("memory {id}"), at);
    // Keep fixed calendar fixtures above the search vitality floor as they age.
    row.decay_rate = 0.0;
    edit(&mut row);
    Memories::new(store).insert(&row).unwrap();
}

fn ids(body: &Value) -> Vec<String> {
    body["memories"]
        .as_array()
        .unwrap_or_else(|| panic!("no memories: {body}"))
        .iter()
        .map(|m| m["id"].as_str().unwrap().to_string())
        .collect()
}

/// Three days around 2 December, one row of them a dialog, one in a project.
fn three_days(store: &Store<'_>) {
    row(store, "nov30", "2026-11-30T23:59:59+00:00", |_| {});
    row(store, "dec01-early", "2026-12-01T00:00:00+00:00", |_| {});
    row(store, "dec01-late", "2026-12-01T22:00:00+00:00", |m| {
        m.project = Some("Remindme".into());
    });
    row(store, "dec01-dialog", "2026-12-01T12:00:00+00:00", |m| {
        m.category = DIALOG_CATEGORY.into();
        m.capture_id = Some("cap-1".into());
    });
    row(store, "dec02", "2026-12-02T00:00:00+00:00", |_| {});
}

const DEC_1: &str = "since=2026-12-01T00:00:00Z&until=2026-12-02T00:00:00Z";

#[test]
fn a_day_window_lists_that_day_newest_first_with_dialogs() {
    let (server, root) = seeded("mem-window-day", three_days);
    let body = authed_get(&server, &format!("/api/memories?{DEC_1}")).json();
    assert_eq!(
        ids(&body),
        ["dec01-late", "dec01-dialog", "dec01-early"],
        "since inclusive, until exclusive, raw dialogs kept: {body}"
    );
    assert_eq!(body["total"], 3);
    assert_eq!(body["has_more"], false);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_project_chip_narrows_a_window() {
    let (server, root) = seeded("mem-window-project", three_days);
    let body = authed_get(&server, &format!("/api/memories?{DEC_1}&project=remindme")).json();
    assert_eq!(
        ids(&body),
        ["dec01-late"],
        "case-insensitive project: {body}"
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_window_pages_with_a_total_for_the_whole_window() {
    let (server, root) = seeded("mem-window-page", three_days);
    let first = authed_get(&server, &format!("/api/memories?{DEC_1}&limit=2")).json();
    assert_eq!(ids(&first), ["dec01-late", "dec01-dialog"]);
    assert_eq!(first["total"], 3);
    assert_eq!(first["has_more"], true);
    let rest = authed_get(&server, &format!("/api/memories?{DEC_1}&limit=2&offset=2")).json();
    assert_eq!(ids(&rest), ["dec01-early"]);
    assert_eq!(rest["has_more"], false);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn source_and_category_still_filter_inside_a_window() {
    let (server, root) = seeded("mem-window-filters", |store| {
        row(store, "a", "2026-12-01T01:00:00+00:00", |m| {
            m.source = "voice".into()
        });
        row(store, "b", "2026-12-01T02:00:00+00:00", |m| {
            m.source = "manual".into()
        });
    });
    let voice = authed_get(&server, &format!("/api/memories?{DEC_1}&source=voice")).json();
    assert_eq!(ids(&voice), ["a"]);
    let dialogs = authed_get(&server, &format!("/api/memories?{DEC_1}&category=dialog")).json();
    assert_eq!(ids(&dialogs), Vec::<String>::new());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn sensitive_rows_stay_hidden_in_a_window_unless_asked() {
    let (server, root) = seeded("mem-window-sensitive", |store| {
        row(store, "secret", "2026-12-01T01:00:00+00:00", |m| {
            m.sensitive = true
        });
    });
    let hidden = authed_get(&server, &format!("/api/memories?{DEC_1}")).json();
    assert_eq!(ids(&hidden), Vec::<String>::new());
    let shown = authed_get(
        &server,
        &format!("/api/memories?{DEC_1}&include_sensitive=1"),
    )
    .json();
    assert_eq!(ids(&shown), ["secret"]);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_bad_bound_is_a_400_and_no_window_is_the_plain_list() {
    let (server, root) = seeded("mem-window-bad", three_days);
    assert_eq!(
        authed_get(&server, "/api/memories?since=not-a-date").status,
        400
    );
    assert_eq!(
        authed_get(
            &server,
            "/api/memories?since=2026-12-02T00:00:00Z&until=2026-12-01T00:00:00Z"
        )
        .status,
        400,
        "a window that ends before it starts"
    );
    let all = authed_get(&server, "/api/memories?limit=100").json();
    assert_eq!(all["total"], 5);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn memory_type_still_filters_inside_a_window() {
    let (server, root) = seeded("mem-window-type", |store| {
        row(store, "dec", "2026-12-01T01:00:00+00:00", |m| {
            m.memory_type = "decision".into()
        });
        row(store, "fact", "2026-12-01T02:00:00+00:00", |m| {
            m.memory_type = "fact".into()
        });
    });
    let decisions = authed_get(
        &server,
        &format!("/api/memories?{DEC_1}&memory_type=decision"),
    )
    .json();
    assert_eq!(ids(&decisions), ["dec"]);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn content_max_clips_each_rows_content_and_keeps_the_total() {
    let (server, root) = seeded("mem-window-clip", |store| {
        row(store, "long", "2026-12-01T10:00:00+00:00", |m| {
            m.content = "é".repeat(50)
        });
        row(store, "short", "2026-12-01T09:00:00+00:00", |m| {
            m.content = "abc".into()
        });
    });
    let body = authed_get(
        &server,
        &format!("/api/memories?{DEC_1}&limit=1&content_max=5"),
    )
    .json();
    assert_eq!(body["total"], 2, "the count is not clipped: {body}");
    assert_eq!(
        body["memories"][0]["content"], "ééééé",
        "cut on characters, not bytes"
    );
    let all = authed_get(&server, &format!("/api/memories?{DEC_1}&content_max=5")).json();
    assert_eq!(
        all["memories"][1]["content"], "abc",
        "short content is left alone"
    );
    let bad = authed_get(&server, "/api/memories?content_max=x");
    assert_eq!(bad.status, 400);
    std::fs::remove_dir_all(root).unwrap();
}
