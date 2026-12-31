use super::*;

fn server() -> McpServer {
    McpServer::new(Database::open_in_memory().unwrap())
}

fn call(server: &McpServer, name: &str, args: Value) -> Value {
    let req = json!({
        "jsonrpc": "2.0", "id": 9, "method": "tools/call",
        "params": { "name": name, "arguments": args }
    });
    server.handle_request(&req.to_string()).unwrap()["result"].clone()
}

fn text(result: &Value) -> String {
    result["content"][0]["text"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

fn is_error(result: &Value) -> bool {
    result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn stored_id(result: &Value) -> String {
    let memory: Value = serde_json::from_str(&text(result)).unwrap();
    memory["id"].as_str().unwrap().to_string()
}

fn tool(server: &McpServer, name: &str) -> Value {
    let req = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
    let listed = server.handle_request(&req.to_string()).unwrap();
    listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == name)
        .unwrap_or_else(|| panic!("{name} not in tools/list"))
        .clone()
}

#[test]
fn initialize_carries_short_instructions() {
    let req = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} });
    let resp = server().handle_request(&req.to_string()).unwrap();
    let text = resp["result"]["instructions"].as_str().unwrap();
    assert!(text.len() < 600, "{} chars", text.len());
    for tool in [
        "remind_me_auto_capture",
        "remind_me_add",
        "remind_me_search",
    ] {
        assert!(text.contains(tool), "instructions should name {tool}");
    }
    assert!(text.contains("memory_type") && text.contains("confidence"));
}

#[test]
fn add_advertises_every_field_the_input_accepts() {
    let s = server();
    let schema = tool(&s, "remind_me_add");
    let props = schema["inputSchema"]["properties"].as_object().unwrap();
    for field in [
        "metadata",
        "subject",
        "predicate",
        "object",
        "entities",
        "memory_type",
        "confidence",
        "valid_from",
        "valid_until",
        "outcome",
    ] {
        assert!(props.contains_key(field), "add should advertise {field}");
    }
    assert!(props["entities"]["items"]["properties"]["name"].is_object());
    let update = tool(&s, "remind_me_update");
    for field in [
        "memory_type",
        "confidence",
        "valid_from",
        "valid_until",
        "outcome",
    ] {
        assert!(
            update["inputSchema"]["properties"][field].is_object(),
            "{field}"
        );
    }
    let search = tool(&s, "remind_me_search");
    assert_eq!(
        search["inputSchema"]["properties"]["include_expired"]["default"],
        true
    );
    assert!(search["inputSchema"]["properties"]["min_confidence"].is_object());
}

#[test]
fn search_narrows_by_tags_and_advertises_its_filters() {
    let s = server();
    let props = &tool(&s, "remind_me_search")["inputSchema"]["properties"];
    for field in ["tags", "tag_mode", "entity", "topic", "repo"] {
        assert!(props[field].is_object(), "search should advertise {field}");
    }
    call(
        &s,
        "remind_me_add",
        json!({ "content": "mux pane layout", "tags": ["mux"] }),
    );
    call(
        &s,
        "remind_me_add",
        json!({ "content": "mux in the terminal", "tags": ["term"] }),
    );

    let found = call(
        &s,
        "remind_me_search",
        json!({ "query": "mux", "tags": ["mux"], "response_format": "json" }),
    );
    let md = text(&found);
    assert!(md.contains("mux pane layout"), "{md}");
    assert!(!md.contains("mux in the terminal"), "{md}");

    let bad = call(
        &s,
        "remind_me_search",
        json!({ "query": "mux", "tag_mode": "some" }),
    );
    assert!(is_error(&bad), "{bad}");
}

#[test]
fn a_decision_without_a_rationale_is_rejected_with_the_field_named() {
    let s = server();
    let bad = call(
        &s,
        "remind_me_add",
        json!({ "content": "use X", "memory_type": "decision" }),
    );
    assert!(is_error(&bad));
    assert!(text(&bad).contains("rationale"), "{}", text(&bad));

    let ok = call(
        &s,
        "remind_me_add",
        json!({ "content": "use X", "memory_type": "decision",
                    "metadata": { "rationale": "cheaper" }, "confidence": 0.8 }),
    );
    assert!(!is_error(&ok), "{}", text(&ok));
    let stored: Value = serde_json::from_str(&text(&ok)).unwrap();
    assert_eq!(stored["memory_type"], "decision");
    assert_eq!(stored["confidence"], 0.8);

    let out_of_range = call(
        &s,
        "remind_me_add",
        json!({ "content": "x", "confidence": 2 }),
    );
    assert!(is_error(&out_of_range) && text(&out_of_range).contains("confidence"));
}

#[test]
fn update_sets_kind_fields_and_refuses_a_bad_outcome() {
    let s = server();
    let id = stored_id(&call(&s, "remind_me_add", json!({ "content": "a note" })));
    let bad = call(
        &s,
        "remind_me_update",
        json!({ "memory_id": id, "outcome": "done" }),
    );
    assert!(is_error(&bad) && text(&bad).contains("outcome"));

    let ok = call(
        &s,
        "remind_me_update",
        json!({ "memory_id": id, "memory_type": "action_item",
                    "metadata": { "due": "2026-10-05T09:00:00Z" }, "outcome": "done" }),
    );
    assert!(!is_error(&ok), "{}", text(&ok));
}

#[test]
fn reclassify_and_decompose_refuse_a_malformed_kind() {
    let s = server();
    let id = stored_id(&call(&s, "remind_me_add", json!({ "content": "a note" })));
    let bad = call(
        &s,
        "remind_me_reclassify",
        json!({ "classifications": [{ "memory_id": id, "memory_type": "decision" }] }),
    );
    assert!(
        is_error(&bad) && text(&bad).contains("rationale"),
        "{}",
        text(&bad)
    );

    let cap = call(
        &s,
        "remind_me_auto_capture",
        json!({ "conversation": "u: hi", "summary": "greeting" }),
    );
    let capture: Value = serde_json::from_str(&text(&cap)).unwrap();
    let bad = call(
        &s,
        "remind_me_decompose",
        json!({ "capture_id": capture["capture_id"],
                    "facts": [{ "content": "use X", "memory_type": "decision" }] }),
    );
    assert!(
        is_error(&bad) && text(&bad).contains("rationale"),
        "{}",
        text(&bad)
    );
    let good = call(
        &s,
        "remind_me_decompose",
        json!({ "capture_id": capture["capture_id"],
                    "facts": [{ "content": "use X", "memory_type": "decision",
                                "metadata": { "rationale": "r" } }] }),
    );
    assert!(!is_error(&good), "{}", text(&good));
}

#[test]
fn resolve_is_listed_and_demotes_a_reverted_decision() {
    let s = server();
    let schema = &tool(&s, "remind_me_resolve")["inputSchema"];
    assert_eq!(schema["required"], json!(["memory_id"]));
    assert_eq!(
        schema["properties"]["review"]["enum"],
        json!(["held", "revised", "reverted"])
    );
    let id = stored_id(&call(
        &s,
        "remind_me_add",
        json!({ "content": "adopt X", "memory_type": "decision",
                    "metadata": { "rationale": "r" } }),
    ));
    let resolved = call(
        &s,
        "remind_me_resolve",
        json!({ "memory_id": id, "outcome": "reverted", "note": "broke CI" }),
    );
    assert!(!is_error(&resolved), "{}", text(&resolved));
    let m: Value = serde_json::from_str(&text(&resolved)).unwrap();
    assert_eq!(m["outcome"], "reverted");
    assert_eq!(m["metadata"]["outcome_note"], "broke CI");

    let missing = call(
        &s,
        "remind_me_resolve",
        json!({ "memory_id": "mem_x", "outcome": "done" }),
    );
    assert!(is_error(&missing));
    let bad = call(
        &s,
        "remind_me_resolve",
        json!({ "memory_id": id, "outcome": "meh" }),
    );
    assert!(is_error(&bad) && text(&bad).contains("outcome"));
}

#[test]
fn resolve_superseded_by_links_a_repeat_to_its_replacement() {
    let s = server();
    let schema = &tool(&s, "remind_me_resolve")["inputSchema"];
    assert_eq!(schema["properties"]["superseded_by"]["type"], "string");
    let add = |content: &str| {
        stored_id(&call(
            &s,
            "remind_me_add",
            json!({ "content": content, "memory_type": "decision",
                        "project": "p", "metadata": { "rationale": "r" } }),
        ))
    };
    let kept = add("adopt X, the numbered row");
    let repeat = add("adopt X, said again");

    let with_review = call(
        &s,
        "remind_me_resolve",
        json!({ "memory_id": repeat, "review": "held", "superseded_by": kept }),
    );
    assert!(is_error(&with_review), "{}", text(&with_review));

    for bad in [
        json!(""),
        json!("  "),
        json!(null),
        json!(7),
        json!([kept.clone()]),
    ] {
        let refused = call(
            &s,
            "remind_me_resolve",
            json!({ "memory_id": repeat, "outcome": "superseded", "superseded_by": bad }),
        );
        assert!(is_error(&refused), "{bad}: {}", text(&refused));
    }
    let untouched = call(
        &s,
        "remind_me_get",
        json!({ "memory_id": repeat, "response_format": "json" }),
    );
    assert!(
        !text(&untouched).contains("\"outcome\": \"superseded\""),
        "{}",
        text(&untouched)
    );

    let resolved = call(
        &s,
        "remind_me_resolve",
        json!({ "memory_id": repeat, "outcome": "superseded", "superseded_by": kept }),
    );
    assert!(!is_error(&resolved), "{}", text(&resolved));
    let m: Value = serde_json::from_str(&text(&resolved)).unwrap();
    assert_eq!(m["outcome"], "superseded");
    assert_eq!(m["superseded_by"], json!(kept));
}

#[test]
fn resolve_records_a_review_separately_from_the_outcome() {
    let s = server();
    let id = stored_id(&call(
        &s,
        "remind_me_add",
        json!({ "content": "adopt Y", "memory_type": "decision",
                    "metadata": { "rationale": "r" } }),
    ));
    call(
        &s,
        "remind_me_resolve",
        json!({ "memory_id": id, "outcome": "done" }),
    );
    let reviewed = call(
        &s,
        "remind_me_resolve",
        json!({ "memory_id": id, "review": "held", "note": "fewer pages" }),
    );
    assert!(!is_error(&reviewed), "{}", text(&reviewed));
    let m: Value = serde_json::from_str(&text(&reviewed)).unwrap();
    assert_eq!(m["outcome"], "done");
    assert_eq!(m["metadata"]["review"]["outcome"], "held");
    assert_eq!(m["metadata"]["review"]["note"], "fewer pages");

    for args in [
        json!({ "memory_id": id }),
        json!({ "memory_id": id, "outcome": "done", "review": "held" }),
    ] {
        let both = call(&s, "remind_me_resolve", args);
        assert!(
            is_error(&both) && text(&both).contains("exactly one"),
            "{}",
            text(&both)
        );
    }
    let bad = call(
        &s,
        "remind_me_resolve",
        json!({ "memory_id": id, "review": "fine" }),
    );
    assert!(
        is_error(&bad) && text(&bad).contains("review"),
        "{}",
        text(&bad)
    );
}

#[test]
fn markdown_shows_kind_extras_and_the_expired_mark() {
    let s = server();
    call(
        &s,
        "remind_me_add",
        json!({ "content": "quokka policy", "memory_type": "decision",
                    "metadata": { "rationale": "one store", "alternatives": ["sqlite"] },
                    "confidence": 0.5, "valid_until": "2020-01-01T00:00:00Z" }),
    );
    let compact = text(&call(
        &s,
        "remind_me_search",
        json!({ "query": "quokka policy" }),
    ));
    assert!(
        compact.contains("expired"),
        "a compact hit keeps its marks: {compact}"
    );
    let json = text(&call(
        &s,
        "remind_me_search",
        json!({ "query": "quokka policy", "response_format": "json" }),
    ));
    let hit = &serde_json::from_str::<Value>(&json).unwrap()["memories"][0];
    assert_eq!(hit["expired"], true, "{hit}");
    assert_eq!(hit["valid_until"], "2020-01-01T00:00:00Z", "{hit}");
    assert_eq!(hit["confidence"], 0.5, "{hit}");
    let found = call(
        &s,
        "remind_me_search",
        json!({ "query": "quokka policy", "detail": "full" }),
    );
    let md = text(&found);
    assert!(md.contains("**Rationale:** one store"), "{md}");
    assert!(md.contains("**Alternatives:** sqlite"), "{md}");
    assert!(
        md.contains("expired") && md.contains("confidence 0.50"),
        "{md}"
    );

    let hidden = call(
        &s,
        "remind_me_search",
        json!({ "query": "quokka policy", "include_expired": false }),
    );
    assert!(text(&hidden).contains("No memories"), "{}", text(&hidden));
}

#[test]
fn a_queryless_window_search_is_narrowed_ranked_by_validity_and_limited() {
    let s = server();
    call(
        &s,
        "remind_me_add",
        json!({ "content": "solid mux note", "tags": ["mux"] }),
    );
    call(
        &s,
        "remind_me_add",
        json!({ "content": "shaky mux note", "tags": ["mux"], "confidence": 0.2 }),
    );
    call(
        &s,
        "remind_me_add",
        json!({ "content": "term pane note", "tags": ["term"] }),
    );

    let search = |args: Value| text(&call(&s, "remind_me_search", args));
    // Newest first would put the shaky note on top; low confidence
    // demotes it, and the limit keeps one.
    let top = search(json!({ "query": "", "since": "1h", "tags": ["mux"], "limit": 1 }));
    assert!(top.contains("solid mux note"), "{top}");
    assert!(
        !top.contains("shaky mux note") && !top.contains("term pane note"),
        "{top}"
    );

    let both = search(json!({ "query": "", "since": "1h", "tags": ["mux"], "limit": 5 }));
    assert!(
        both.contains("shaky mux note") && !both.contains("term pane note"),
        "{both}"
    );

    let none = search(json!({ "query": "", "since": "1h", "repo": "github.com/acme/none" }));
    assert!(none.contains("No memories"), "{none}");
}

#[test]
fn search_takes_a_time_window_and_lists_it_without_a_query() {
    let s = server();
    let search = tool(&s, "remind_me_search");
    for field in ["since", "until", "time_field"] {
        assert!(
            search["inputSchema"]["properties"][field].is_object(),
            "{field}"
        );
    }
    call(
        &s,
        "remind_me_add",
        json!({ "content": "wombat burrow note" }),
    );

    let listed = call(
        &s,
        "remind_me_search",
        json!({ "query": "", "since": "1h", "response_format": "json" }),
    );
    assert!(!is_error(&listed), "{}", text(&listed));
    assert!(
        text(&listed).contains("wombat burrow note"),
        "{}",
        text(&listed)
    );

    let future = call(
        &s,
        "remind_me_search",
        json!({ "query": "wombat", "since": "2999-01-01T00:00:00Z" }),
    );
    assert!(text(&future).contains("No memories"), "{}", text(&future));

    let bad = call(
        &s,
        "remind_me_search",
        json!({ "query": "", "since": "soon" }),
    );
    assert!(
        is_error(&bad) && text(&bad).contains("`since`"),
        "{}",
        text(&bad)
    );
    let backwards = call(
        &s,
        "remind_me_search",
        json!({ "query": "", "since": "1d", "until": "2d" }),
    );
    assert!(is_error(&backwards) && text(&backwards).contains("must be after"));
}
#[test]
fn links_travel_through_add_update_get_and_search() {
    let server = server();
    let fact = stored_id(&call(
        &server,
        "remind_me_add",
        json!({ "content": "zebra base fact" }),
    ));
    let note = call(
        &server,
        "remind_me_add",
        json!({ "content": "zebra note", "links": [{ "rel": "relates_to", "to": fact }] }),
    );
    assert!(!is_error(&note), "{}", text(&note));
    let note = stored_id(&note);

    // get shows both directions, by the name each end reads.
    let got: Value = serde_json::from_str(&text(&call(
        &server,
        "remind_me_get",
        json!({ "memory_id": note }),
    )))
    .unwrap();
    assert_eq!(got["links"][0]["id"], fact.as_str());
    assert_eq!(got["links"][0]["rel"], "relates_to");
    let base: Value = serde_json::from_str(&text(&call(
        &server,
        "remind_me_get",
        json!({ "memory_id": fact }),
    )))
    .unwrap();
    assert_eq!(base["linked_from"][0]["id"], note.as_str());

    // search filters by either end; an unknown record matches nothing.
    let ids = |args: Value| -> Vec<String> {
        let res: Value =
            serde_json::from_str(&text(&call(&server, "remind_me_search", args))).unwrap();
        res["memories"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap().to_string())
            .collect()
    };
    let q = |extra: Value| {
        let mut a = json!({ "query": "zebra", "response_format": "json" });
        a.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        a
    };
    assert_eq!(ids(q(json!({}))).len(), 2);
    assert_eq!(ids(q(json!({ "linked_from": fact }))), vec![note.clone()]);
    assert_eq!(
        ids(q(json!({ "linked_to": note, "link_rel": "relates_to" }))),
        vec![fact.clone()]
    );
    assert!(ids(q(json!({ "linked_to": "nope" }))).is_empty());

    // update replaces only the relation it names.
    let other = stored_id(&call(
        &server,
        "remind_me_add",
        json!({ "content": "zebra other" }),
    ));
    let done = call(
        &server,
        "remind_me_update",
        json!({ "memory_id": note, "links": [{ "rel": "relates_to", "to": other }] }),
    );
    assert!(!is_error(&done), "{}", text(&done));
    let got: Value = serde_json::from_str(&text(&call(
        &server,
        "remind_me_get",
        json!({ "memory_id": note }),
    )))
    .unwrap();
    assert_eq!(got["links"].as_array().unwrap().len(), 1);
    assert_eq!(got["links"][0]["id"], other.as_str());
}

#[test]
fn a_bad_link_refuses_the_add_and_stores_nothing() {
    let server = server();
    for args in [
        json!({ "content": "a", "answers": ["Q1048"], "memory_type": "decision", "metadata": { "rationale": "r" } }),
        json!({ "content": "a", "answers": ["Q1048"] }),
        json!({ "content": "a", "source_dialog": "nope" }),
        json!({ "content": "a", "links": [{ "rel": "likes", "to": "x" }] }),
    ] {
        let r = call(&server, "remind_me_add", args.clone());
        assert!(is_error(&r), "{args}: {}", text(&r));
    }
    let all = call(
        &server,
        "remind_me_search",
        json!({ "query": "", "since": "1d", "response_format": "json" }),
    );
    assert!(text(&all).contains("\"returned\": 0"), "{}", text(&all));
}
/// What a caller sees of `id`'s links, and its version.
fn linked(server: &McpServer, id: &str) -> (Value, String) {
    let got: Value = serde_json::from_str(&text(&call(
        server,
        "remind_me_get",
        json!({ "memory_id": id }),
    )))
    .unwrap();
    (
        got["links"].clone(),
        got["version"].as_str().unwrap().to_string(),
    )
}

#[test]
fn a_link_that_fails_late_leaves_no_memory_edge_or_mirror() {
    let server = server();
    let fact = stored_id(&call(
        &server,
        "remind_me_add",
        json!({ "content": "kiwi base" }),
    ));

    // Add: a valid first link, then a raw id that names nothing.
    let r = call(
        &server,
        "remind_me_add",
        json!({ "content": "kiwi new", "links": [
                { "rel": "relates_to", "to": fact }, { "rel": "relates_to", "to": "ghost" }] }),
    );
    assert!(is_error(&r), "{}", text(&r));
    let found = text(&call(
        &server,
        "remind_me_search",
        json!({ "query": "kiwi", "response_format": "json" }),
    ));
    assert!(found.contains("\"returned\": 1"), "{found}");
    assert_eq!(linked(&server, &fact).0, json!([]));
    let base: Value = serde_json::from_str(&text(&call(
        &server,
        "remind_me_get",
        json!({ "memory_id": fact }),
    )))
    .unwrap();
    assert_eq!(base["linked_from"], json!([]));

    // A link the relation refuses (answers needs a question), after a valid one.
    let r = call(
        &server,
        "remind_me_add",
        json!({ "content": "kiwi decision", "memory_type": "decision",
                    "metadata": { "rationale": "r" },
                    "links": [{ "rel": "relates_to", "to": fact }, { "rel": "answers", "to": fact }] }),
    );
    assert!(is_error(&r), "{}", text(&r));
    assert_eq!(linked(&server, &fact).0, json!([]));
    let found = text(&call(
        &server,
        "remind_me_search",
        json!({ "query": "kiwi", "response_format": "json" }),
    ));
    assert!(found.contains("\"returned\": 1"), "{found}");
}

#[test]
fn a_failed_update_keeps_every_old_edge_and_the_memory() {
    let server = server();
    let a = stored_id(&call(
        &server,
        "remind_me_add",
        json!({ "content": "plum a" }),
    ));
    let b = stored_id(&call(
        &server,
        "remind_me_add",
        json!({ "content": "plum b" }),
    ));
    let note = stored_id(&call(
        &server,
        "remind_me_add",
        json!({ "content": "plum note", "links": [{ "rel": "relates_to", "to": a }] }),
    ));
    let before = linked(&server, &note);
    for bad in [
        // a valid new target, then a ghost: the old edge must survive
        json!({ "links": [{ "rel": "relates_to", "to": b }, { "rel": "relates_to", "to": "ghost" }] }),
        // a self link
        json!({ "links": [{ "rel": "relates_to", "to": note }] }),
        // content changes with a bad link: the content must not land
        json!({ "content": "plum CHANGED", "links": [{ "rel": "relates_to", "to": "ghost" }] }),
    ] {
        let mut args = json!({ "memory_id": note });
        args.as_object_mut()
            .unwrap()
            .extend(bad.as_object().unwrap().clone());
        let r = call(&server, "remind_me_update", args);
        assert!(is_error(&r), "{}", text(&r));
        assert_eq!(linked(&server, &note), before);
    }
    let got = text(&call(
        &server,
        "remind_me_get",
        json!({ "memory_id": note }),
    ));
    assert!(
        got.contains("plum note") && !got.contains("CHANGED"),
        "{got}"
    );
}

#[test]
fn a_stale_version_refuses_a_links_only_update() {
    let server = server();
    let a = stored_id(&call(
        &server,
        "remind_me_add",
        json!({ "content": "fig a" }),
    ));
    let note = stored_id(&call(
        &server,
        "remind_me_add",
        json!({ "content": "fig note" }),
    ));
    let (_, version) = linked(&server, &note);
    let ok = call(
        &server,
        "remind_me_update",
        json!({ "memory_id": note, "if_version": version, "links": [{ "rel": "relates_to", "to": a }] }),
    );
    assert!(!is_error(&ok), "{}", text(&ok));
    // The same, now stale, version.
    let stale = call(
        &server,
        "remind_me_update",
        json!({ "memory_id": note, "if_version": version, "links": [{ "rel": "relates_to", "to": a }] }),
    );
    assert!(is_error(&stale), "{}", text(&stale));
    let (links, _) = linked(&server, &note);
    assert_eq!(links.as_array().unwrap().len(), 1);
}
#[test]
fn two_replacements_from_one_version_conflict_and_keep_the_first() {
    let server = server();
    let a = stored_id(&call(
        &server,
        "remind_me_add",
        json!({ "content": "date a" }),
    ));
    let b = stored_id(&call(
        &server,
        "remind_me_add",
        json!({ "content": "date b" }),
    ));
    let note = stored_id(&call(
        &server,
        "remind_me_add",
        json!({ "content": "date note" }),
    ));
    let (_, read) = linked(&server, &note);
    let set = |to: &str| {
        call(
            &server,
            "remind_me_update",
            json!({ "memory_id": note, "if_version": read, "links": [{ "rel": "relates_to", "to": to }] }),
        )
    };
    let first = set(&a);
    assert!(!is_error(&first), "{}", text(&first));
    let second = set(&b);
    assert!(is_error(&second), "{}", text(&second));
    assert!(
        text(&second).contains("current_version"),
        "{}",
        text(&second)
    );
    let (links, _) = linked(&server, &note);
    assert_eq!(links.as_array().unwrap().len(), 1);
    assert_eq!(links[0]["id"], a.as_str());
}

#[test]
fn an_explicit_from_dialog_must_name_a_dialog() {
    let server = server();
    let fact = stored_id(&call(
        &server,
        "remind_me_add",
        json!({ "content": "pear fact" }),
    ));
    let note = stored_id(&call(
        &server,
        "remind_me_add",
        json!({ "content": "pear note" }),
    ));
    for args in [
        json!({ "content": "x", "links": [{ "rel": "from_dialog", "to": fact }] }),
        json!({ "memory_id": note, "links": [{ "rel": "from_dialog", "to": fact }] }),
    ] {
        let tool = if args.get("memory_id").is_some() {
            "remind_me_update"
        } else {
            "remind_me_add"
        };
        let r = call(&server, tool, args.clone());
        assert!(is_error(&r), "{args}: {}", text(&r));
    }
    assert_eq!(linked(&server, &note).0, json!([]));
}
#[test]
fn the_link_filter_applies_before_the_limit() {
    let server = server();
    let anchor = stored_id(&call(
        &server,
        "remind_me_add",
        json!({ "content": "quince anchor" }),
    ));
    for n in 0..5 {
        call(
            &server,
            "remind_me_add",
            json!({ "content": format!("quince filler {n}") }),
        );
    }
    let linked_one = stored_id(&call(
        &server,
        "remind_me_add",
        json!({ "content": "quince linked", "links": [{ "rel": "relates_to", "to": anchor }] }),
    ));
    let res: Value = serde_json::from_str(&text(&call(
            &server,
            "remind_me_search",
            json!({ "query": "quince", "limit": 1, "linked_to": linked_one, "response_format": "json" }),
        )))
        .unwrap();
    assert_eq!(res["memories"][0]["id"], anchor.as_str(), "{res}");
    let res: Value = serde_json::from_str(&text(&call(
        &server,
        "remind_me_search",
        json!({ "query": "quince", "limit": 1, "linked_from": anchor, "response_format": "json" }),
    )))
    .unwrap();
    assert_eq!(res["memories"][0]["id"], linked_one.as_str(), "{res}");
}
/// A server whose store already holds synthetic numbered records.
fn seeded(rows: &[(&str, &str, &str, bool)]) -> McpServer {
    use remind_me_core::db::memories::{Memories, NewMemory};
    let db = Database::open_in_memory().unwrap();
    {
        let store = db.store();
        for (id, kind, reference, sensitive) in rows {
            let mut row = NewMemory::new(*id, format!("{id} seeded"), "2026-12-28T00:00:00+00:00");
            row.memory_type = (*kind).to_string();
            row.sensitive = *sensitive;
            let key = if *kind == "question" {
                "question_ref"
            } else {
                "decision_ref"
            };
            row.metadata = json!({ key: reference });
            Memories::new(&store).insert(&row).unwrap();
        }
    }
    McpServer::new(db)
}

#[test]
fn a_hidden_number_refuses_exactly_like_an_absent_one() {
    let server = seeded(&[
        ("qh", "question", "Q1048", true),
        ("dh", "decision", "D1300", true),
        ("qv", "question", "Q1050", false),
        ("qd1", "question", "Q1060", false),
        ("qd2", "question", "Q1060", true),
    ]);
    let refusal = |args: Value| {
        let r = call(&server, "remind_me_add", args);
        assert!(is_error(&r), "{}", text(&r));
        text(&r)
    };
    let add_links =
        |to: &str| json!({ "content": "probe", "links": [{ "rel": "relates_to", "to": to }] });
    // Hidden and absent numbers read alike, naming only what was written.
    for (hidden, absent) in [("Q1048", "Q1999"), ("D1300", "D1999")] {
        let h = refusal(add_links(hidden));
        let a = refusal(add_links(absent));
        assert_eq!(h.replace(hidden, "X"), a.replace(absent, "X"));
        assert!(!h.contains("qh") && !h.contains("dh"), "{h}");
    }
    let h = refusal(
        json!({ "content": "probe", "memory_type": "decision", "metadata": { "rationale": "r" }, "answers": ["Q1048"] }),
    );
    assert!(h.contains("Q1048") && !h.contains("qh"), "{h}");
    // One readable holder and one hidden holder: the readable one answers.
    let ok = call(&server, "remind_me_add", add_links("Q1060"));
    assert!(!is_error(&ok), "{}", text(&ok));
    // A visible one is fine, and nothing was stored by the refusals.
    let found = text(&call(
        &server,
        "remind_me_search",
        json!({ "query": "probe", "response_format": "json" }),
    ));
    assert!(found.contains("\"returned\": 1"), "{found}");
    // Only the result set is compared: the response also carries timings.
    let search = |to: &str| {
        let res: Value = serde_json::from_str(&text(&call(
                &server,
                "remind_me_search",
                json!({ "query": "seeded", "linked_from": to, "include_sensitive": false, "response_format": "json" }),
            )))
            .unwrap();
        (res["memories"].clone(), res["total_candidates"].clone())
    };
    assert_eq!(search("Q1048"), search("Q1999"));
}

#[test]
fn a_superseded_record_cannot_supersede_back() {
    let server = server();
    let a = stored_id(&call(
        &server,
        "remind_me_add",
        json!({ "content": "cycle a" }),
    ));
    let b = stored_id(&call(
        &server,
        "remind_me_add",
        json!({ "content": "cycle b", "links": [{ "rel": "supersedes", "to": a }] }),
    ));
    let r = call(
        &server,
        "remind_me_update",
        json!({ "memory_id": a, "links": [{ "rel": "supersedes", "to": b }] }),
    );
    assert!(is_error(&r), "{}", text(&r));
    assert_eq!(linked(&server, &a).0, json!([]));
}
#[test]
fn a_link_filter_is_refused_with_a_historical_search() {
    let server = server();
    let a = stored_id(&call(
        &server,
        "remind_me_add",
        json!({ "content": "mango a" }),
    ));
    stored_id(&call(
        &server,
        "remind_me_add",
        json!({ "content": "mango b", "links": [{ "rel": "relates_to", "to": a }] }),
    ));
    for filter in [json!({ "linked_from": a }), json!({ "linked_to": a })] {
        for when in [
            json!({ "as_of": "1h" }),
            json!({ "valid_at": "2026-01-01T00:00:00Z" }),
        ] {
            let mut args = json!({ "query": "mango" });
            let o = args.as_object_mut().unwrap();
            o.extend(filter.as_object().unwrap().clone());
            o.extend(when.as_object().unwrap().clone());
            let r = call(&server, "remind_me_search", args);
            assert!(is_error(&r), "{}", text(&r));
            assert!(text(&r).contains("current links"), "{}", text(&r));
        }
    }
    // Without a time argument the same filter works.
    let ok = call(
        &server,
        "remind_me_search",
        json!({ "query": "mango", "linked_from": a }),
    );
    assert!(!is_error(&ok), "{}", text(&ok));
}
