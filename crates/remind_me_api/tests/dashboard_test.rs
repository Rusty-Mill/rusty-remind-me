//! Coverage for `GET /` (the vendored dashboard) and the CORS policy
//! (`#78`) — confirmed against the reference's own `CORSMiddleware` setup
//! (`allow_origin_regex=r"http://(localhost|127\.0\.0\.1)(:\d+)?"`,
//! `allow_methods=["*"]`, `allow_headers=["*"]`) rather than assumed.

mod common;
use common::{
    authed_get, authed_json, authed_server, call, call_full, call_with_origin, get, server, KEY,
};

#[test]
fn the_dashboard_route_serves_a_self_contained_page() {
    let (server, root) = server("dashboard");
    let response = get(&server, "/");
    assert_eq!(response.status, 200);
    assert!(response.content_type.starts_with("text/html"));
    assert!(response.body.contains("<div id=\"app\"></div>"));
    assert!(response.body.contains("<div id=\"modal\"></div>"));
    std::fs::remove_dir_all(&root).unwrap();
}

/// The page works offline (ADR-0042, D221): no script, stylesheet, font or
/// import from any other origin, and no in-browser compile step.
#[test]
fn the_dashboard_page_asks_no_other_host_for_anything() {
    let (server, root) = server("dashboard-offline");
    let page = get(&server, "/").body;
    for banned in [
        "src=\"http",
        "href=\"http",
        "url(http",
        "url('http",
        "url(\"http",
        "@import",
        "unpkg",
        "text/babel",
        "React",
    ] {
        assert!(!page.contains(banned), "the page still holds {banned:?}");
    }
    std::fs::remove_dir_all(&root).unwrap();
}

/// Every font the page's CSS asks for is one the binary serves, as woff2,
/// cacheable, without a key; anything else under the path is a 404.
#[test]
fn the_dashboard_fonts_are_served_from_the_binary() {
    let (server, root) = server("dashboard-fonts");
    let server = server.with_api_key(Some("s3cret".to_string()));
    let page = get(&server, "/").body;
    let fonts: Vec<&str> = page
        .split("url(/ui/fonts/")
        .skip(1)
        .map(|rest| rest.split(')').next().unwrap())
        .collect();
    assert_eq!(
        fonts,
        ["hanken-grotesk.woff2", "barlow-condensed-700.woff2"]
    );
    for font in fonts {
        let response = get(&server, &format!("/ui/fonts/{font}"));
        assert_eq!(response.status, 200, "{font}");
        assert_eq!(response.content_type, "font/woff2");
        assert!(
            response.raw_body.starts_with(b"wOF2"),
            "{font} is not woff2"
        );
        assert!(response
            .header("cache-control")
            .is_some_and(|v| v.contains("max-age")));
    }
    assert_eq!(get(&server, "/ui/fonts/missing.woff2").status, 404);
    std::fs::remove_dir_all(&root).unwrap();
}

/// The dashboard's source files are all served, in dependency order.
///
/// There is no bundler: each file is its own `<script>` block, and those
/// share one global scope and run in document order. Reordering them would
/// leave every Rust test green and the page blank, because the failure is a
/// `ReferenceError` in a browser this suite never opens.
#[test]
fn the_dashboard_sources_are_served_in_dependency_order() {
    let (server, root) = server("dashboard-source-order");
    // A Windows checkout embeds the sources with CRLF line ends.
    let page = get(&server, "/").body.replace("\r\n", "\n");

    // The standalone component and pure logic first, the shell (which boots
    // the page) last.
    let expected = [
        "stretchtext.js",
        "logic.js",
        "markdown_logic.js",
        "timeline_logic.js",
        "today_logic.js",
        "search_logic.js",
        "dom.js",
        "api.js",
        "panels.js",
        "stores.js",
        "views.js",
        "item_logic.js",
        "item.js",
        "search.js",
        "timeline.js",
        "forms.js",
        "wiki.js",
        "admin.js",
        "palette.js",
        "today.js",
        "candidates.js",
        "app.js",
    ];

    let mut previous = 0;
    for name in expected {
        let marker = format!("data-file=\"{}\"", name);
        let at = page.find(&marker).unwrap_or_else(|| {
            panic!("the dashboard no longer serves {name}");
        });
        assert!(
            at > previous,
            "{name} is served out of dependency order — a file can only \
             use at load time what loaded before it"
        );
        previous = at;
    }

    // The boot is what turns the definitions into a page, so it has to be in
    // the last block rather than merely present somewhere.
    let boot_at = page
        .find("\nrender();\nloadVersion();")
        .expect("the dashboard still boots itself");
    let shell_at = page.find("data-file=\"app.js\"").expect("the shell block");
    assert!(
        boot_at > shell_at,
        "the boot must live in the last block, after every definition"
    );

    std::fs::remove_dir_all(&root).unwrap();
}

/// Every command endpoint the dashboard drives is both named in the page it
/// serves and answered by the route table behind it.
///
/// The JSX is a string constant to the Rust build: nothing type-checks that a
/// path the page fetches is a path this server routes, so a renamed route
/// would break the dashboard silently and no Rust test would notice. This
/// walks both halves — the literal appears in the served page, and a real
/// request to it is not a 404 — which is the cheapest thing that actually
/// fails when the two drift apart.
#[test]
fn every_command_endpoint_the_dashboard_calls_is_a_real_route() {
    let (server, root) = server("dashboard-endpoints");
    let page = get(&server, "/").body;

    for path in [
        "/reminders",
        "/saved-searches",
        "/digest",
        "/status",
        "/memories",
        "/stats",
        "/vitality",
        "/wiki",
        "/wiki/schema",
        "/projects",
    ] {
        assert!(
            page.contains(&format!("\"{}", path)),
            "the dashboard no longer references {:?}",
            path
        );
        let response = get(&server, &format!("/api{}", path));
        assert_ne!(
            response.status, 404,
            "the dashboard calls /api{} but nothing routes it",
            path
        );
    }

    // The one path built by concatenation rather than written whole, so the
    // literal check above cannot see it.
    assert!(
        page.contains("\"/saved-searches/\""),
        "the dashboard no longer builds the run-a-saved-search path"
    );
    assert_eq!(
        get(&server, "/api/saved-searches/nothing-saved/run").status,
        404,
        "404 for the absent search, not for an absent route"
    );

    std::fs::remove_dir_all(&root).unwrap();
}

/// As above, for the endpoints the dashboard only ever reaches with a write.
///
/// A `GET` cannot stand in for these: an unrouted `/api/*` path answers 401 on
/// a keyed server and falls through to the page lookup on an unkeyed one, so
/// neither status would distinguish "routed" from "not routed". Each is
/// therefore driven with the method it actually uses, against an authenticated
/// server, and asserted on a response only its own handler produces.
#[test]
fn every_wiki_write_endpoint_the_dashboard_calls_is_a_real_route() {
    let (server, root) = authed_server("dashboard-write-endpoints");
    // A Windows checkout embeds the sources with CRLF line ends.
    let page = get(&server, "/").body.replace("\r\n", "\n");

    for literal in [
        "\"/wiki\"",
        "\"/wiki/compile\"",
        "\"/wiki/compile/since\"",
        "\"/wiki/compile/log\"",
        "\"/wiki/\"",
    ] {
        assert!(
            page.contains(literal),
            "the dashboard no longer references {}",
            literal
        );
    }

    // Marking integrated acknowledges the brief it was shown, not whatever a
    // recomputed batch would hold by then (card #743 review).
    assert!(
        page.contains("mark_integrated: true, through"),
        "the dashboard marks without the brief's `through`"
    );

    // The local-model run: started and watched on its own path, which only
    // its handler answers with a run status (card #747 follow-up).
    assert!(
        page.contains("\"/wiki/compile/auto\""),
        "the dashboard no longer starts local-model runs"
    );
    let run = authed_get(&server, "/api/wiki/compile/auto");
    assert_eq!(run.status, 200);
    assert_eq!(run.json()["running"], false);

    // The research distill run, beside the import (Mill Board #1311).
    assert!(
        page.contains("\"/research/distill/auto\""),
        "the dashboard no longer starts research distills"
    );
    // A finished run that failed answers 200 with `running` and `error`; the
    // panels must take it as a status so the run can be retried (#468 review).
    assert!(
        page.contains("isRunStatus")
            && !page.contains("if (s.error) { setError(s.error); return; }"),
        "a failed run's status is treated as a failed request"
    );
    let distill = authed_get(&server, "/api/research/distill/auto");
    assert_eq!(distill.status, 200);
    assert_eq!(distill.json()["running"], false);

    // The compile dialog follows the store, not the moment it opened: a batch
    // marked elsewhere (MCP, another tab) must not linger as the current
    // brief, and a mark the server declines is reported as such rather than
    // as "nothing pending" (card #761).
    for literal in [
        "window.addEventListener(\"focus\"",
        "S.modal.kind === \"compile\") compileRun(S.modal, false)",
        "\"Refresh\"",
        "watermarkTime(o.watermark)",
        "already integrated elsewhere",
        // The page list and pending count follow the store the same way.
        "loadWiki();\n  if (S.modal",
    ] {
        assert!(page.contains(literal), "the compile dialog lost {literal}");
    }

    // POST /api/wiki reaches the write handler: only that handler answers 400
    // naming the missing field. An absent route would be 405.
    let write = authed_json(&server, "POST", "/api/wiki", "{}");
    assert_eq!(write.status, 400);
    assert!(write.json()["error"].as_str().unwrap().contains("title"));

    // POST /api/wiki/compile reaches the compile handler, which reports a
    // tagged status no other route produces.
    let compile = authed_json(&server, "POST", "/api/wiki/compile", "{}");
    assert_eq!(compile.status, 200);
    assert!(compile.json()["status"].is_string());

    // DELETE /api/wiki/{slug} reaches the delete handler: 404 for the absent
    // page, which is the handler's own answer rather than the router's.
    let delete = call(
        &server,
        "DELETE",
        "/api/wiki/nothing-written-here",
        Some(&format!("Bearer {}", KEY)),
        Some("application/json"),
        "",
    );
    assert_eq!(delete.status, 404);
    assert!(delete.json()["error"]
        .as_str()
        .unwrap()
        .contains("Wiki page not found"));

    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn the_dashboard_is_unauthenticated_even_when_an_api_key_is_configured() {
    // The reference's own Route("/", index) isn't under
    // protect_prefix="/api/" -- serving the dashboard page itself never
    // requires the API key the /api/* routes need.
    let (server, root) = server("dashboard-authed");
    let server = server.with_api_key(Some("s3cret".to_string()));
    let response = get(&server, "/");
    assert_eq!(response.status, 200);
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_localhost_origin_gets_reflected_cors_headers() {
    let (server, root) = server("cors-localhost");
    let response = call_with_origin(&server, "GET", "/api/stats", "http://localhost:5173");
    assert_eq!(
        response.header("access-control-allow-origin"),
        Some("http://localhost:5173")
    );
    assert_eq!(response.header("access-control-allow-methods"), Some("*"));
    assert_eq!(response.header("access-control-allow-headers"), Some("*"));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_127_0_0_1_origin_with_no_port_is_also_allowed() {
    let (server, root) = server("cors-loopback");
    let response = call_with_origin(&server, "GET", "/health", "http://127.0.0.1");
    assert_eq!(
        response.header("access-control-allow-origin"),
        Some("http://127.0.0.1")
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_foreign_origin_gets_no_cors_headers_at_all() {
    let (server, root) = server("cors-foreign");
    let response = call_with_origin(&server, "GET", "/health", "http://evil.example");
    assert!(response.header("access-control-allow-origin").is_none());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn an_https_origin_is_rejected_even_on_localhost() {
    // The reference's regex is anchored to the http:// scheme literally.
    let (server, root) = server("cors-https");
    let response = call_with_origin(&server, "GET", "/health", "https://localhost:5173");
    assert!(response.header("access-control-allow-origin").is_none());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_request_with_no_origin_header_gets_no_cors_headers() {
    // The ordinary script/curl case -- CORS is a browser-enforced policy,
    // and nothing here needs it to work non-interactively.
    let (server, root) = server("cors-no-origin");
    let response = get(&server, "/health");
    assert!(response.header("access-control-allow-origin").is_none());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn an_options_preflight_from_an_allowed_origin_gets_cors_headers_with_no_route_dispatch() {
    let (server, root) = server("cors-preflight");
    let response = call_with_origin(&server, "OPTIONS", "/api/memories", "http://localhost:3000");
    assert_eq!(response.status, 200);
    assert_eq!(
        response.header("access-control-allow-origin"),
        Some("http://localhost:3000")
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn an_options_preflight_from_a_foreign_origin_gets_no_cors_headers() {
    let (server, root) = server("cors-preflight-foreign");
    let response = call_with_origin(&server, "OPTIONS", "/api/memories", "http://evil.example");
    assert!(response.header("access-control-allow-origin").is_none());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn cors_headers_are_added_to_error_responses_too() {
    // The reference's CORSMiddleware wraps the whole app, including a 404 --
    // a browser reading a failed request's error still needs the header.
    let (server, root) = server("cors-on-404");
    let response = call_with_origin(&server, "GET", "/not-a-real-path", "http://localhost:1234");
    assert_eq!(response.status, 404);
    assert_eq!(
        response.header("access-control-allow-origin"),
        Some("http://localhost:1234")
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn cors_headers_are_added_to_a_401_from_a_missing_api_key_too() {
    let (server, root) = server("cors-on-401");
    let server = server.with_api_key(Some("s3cret".to_string()));
    let response = call_full(
        &server,
        "POST",
        "/api/memories",
        Some("http://localhost:1234"),
        None,
        Some("application/json"),
        "{}",
    );
    assert_eq!(response.status, 401);
    assert_eq!(
        response.header("access-control-allow-origin"),
        Some("http://localhost:1234")
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn the_dashboard_route_still_works_when_called_through_the_normal_call_helper() {
    let (server, root) = server("dashboard-via-call");
    let response = call(&server, "GET", "/", None, None, "");
    assert_eq!(response.status, 200);
    std::fs::remove_dir_all(&root).unwrap();
}
