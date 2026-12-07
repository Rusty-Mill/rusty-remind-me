// Unit tests for Explore's constellation logic (src/dashboard/sky_logic.js, #1315).
// Run: node --test crates/remind_me_api/tests/dashboard_js/sky.test.js
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const K = require("../../src/dashboard/sky_logic.js");

const topic = (id, count) => ({ id, kind: "topic", label: id.replace("topic:", ""), count, depth: 1 });
const mem = i => ({ id: "m" + i, kind: "memory", label: "memory " + i, count: 1, depth: 1 });

test("skyQuery: root has no id, filters only when set, cap and depth always", () => {
  const root = new URLSearchParams(K.skyQuery({ kind: "root", id: "" }).split("?")[1]);
  assert.equal(root.get("kind"), "root");
  assert.equal(root.has("id"), false);
  assert.equal(root.get("depth"), "1");
  assert.equal(root.get("cap"), String(K.SKY_CAP));
  const q = new URLSearchParams(K.skyQuery({ kind: "topic", id: "topic:Rust" }, { project: "rm", category: "", source: "chat", since: "7d" }).split("?")[1]);
  assert.equal(q.get("id"), "topic:Rust");
  assert.equal(q.get("project"), "rm");
  assert.equal(q.has("category"), false);
  assert.equal(q.get("source"), "chat");
  assert.equal(q.get("since"), "7d");
});

test("skyStars: drops the focus; a cut topic gets one cluster star for the rest", () => {
  assert.deepEqual(K.skyStars(null), []);
  const focus = topic("topic:Rust", 900);
  const nodes = [focus, topic("topic:Async", 40), mem(1), mem(2)];
  const whole = K.skyStars({ focus: focus.id, nodes, truncated: false });
  assert.deepEqual(whole.map(s => s.id), ["topic:Async", "m1", "m2"]);
  // The rest is the filtered direct-member total less the members shown,
  // never the focus's own count (its whole subtree, unfiltered).
  const cut = K.skyStars({ focus: focus.id, nodes, truncated: true, memberTotal: 103 });
  const more = cut.find(s => s.kind === "more");
  assert.equal(more.count, 101);
  assert.equal(more.label, "101 more");
  assert.equal(more.topic, "topic:Rust");
  // No total (the count failed), or none left (subtopics filled the cap): no cluster.
  assert.ok(!K.skyStars({ focus: focus.id, nodes, truncated: true }).some(s => s.kind === "more"));
  assert.ok(!K.skyStars({ focus: focus.id, nodes, truncated: true, memberTotal: 2 }).some(s => s.kind === "more"));
  // At the root a cut adds nothing: there is no member list to page.
  const root = { id: "root", kind: "root", label: "All topics", count: 2 };
  assert.ok(!K.skyStars({ focus: "root", nodes: [root, topic("topic:A", 5)], truncated: true }).some(s => s.kind === "more"));
});

test("skyLayout: deterministic, inside the box, bigger topics bigger", () => {
  const stars = [topic("topic:A", 1000), topic("topic:B", 10), ...Array.from({ length: 500 }, (_, i) => mem(i))];
  const a = K.skyLayout(stars, 1200, 700), b = K.skyLayout(stars, 1200, 700);
  assert.deepEqual(a, b);
  assert.equal(a.length, stars.length);
  for (const s of a) {
    assert.ok(s.x > 0 && s.x < 1200 && s.y > 0 && s.y < 700, `${s.id} at ${s.x},${s.y}`);
  }
  const r = id => a.find(s => s.id === id).r;
  assert.ok(r("topic:A") > r("topic:B"));
  assert.ok(r("topic:B") > r("m0"));
});

test("skyLabelled: topics biggest first and more as it zooms; memories only when few or zoomed in", () => {
  const topics = Array.from({ length: 40 }, (_, i) => topic("topic:T" + i, 1000 - i));
  const dense = K.skyLayout([...topics, ...Array.from({ length: 200 }, (_, i) => mem(i))], 1000, 700);
  const at1 = K.skyLabelled(dense, 1), at2 = K.skyLabelled(dense, 1.5);
  assert.ok(at1.has("topic:T0"));
  assert.equal(at1.size, K.SKY_LABELS);
  assert.ok([...at1].every(id => id.startsWith("topic:")), "no memory label in a dense level");
  assert.ok(at2.size > at1.size);
  assert.equal(K.skyLabelled(dense, K.SKY_ALL_LABELS).size, dense.length);
  assert.ok(K.skyLabelled(dense, 0.5).size >= 6);
  const sparse = K.skyLayout([topic("topic:A", 5), mem(1), mem(2)], 1000, 700);
  assert.equal(K.skyLabelled(sparse, 1).size, 3, "a few memories keep their labels");
});

test("skyHit: the smallest star under the point, or -1", () => {
  const stars = [{ id: "big", x: 100, y: 100, r: 40 }, { id: "small", x: 110, y: 100, r: 4 }];
  assert.equal(K.skyHit(stars, 110, 100), 1);
  assert.equal(K.skyHit(stars, 80, 100), 0);
  assert.equal(K.skyHit(stars, 400, 400), -1);
});

test("skyAction: topic focuses, memory opens its item, entity its page, cluster lists", () => {
  assert.deepEqual(K.skyAction(topic("topic:Rust", 3)), { type: "focus", focus: { kind: "topic", id: "topic:Rust", label: "Rust" } });
  assert.deepEqual(K.skyAction(mem(7)), { type: "item", id: "m7" });
  assert.deepEqual(K.skyAction({ id: "e1", kind: "entity", label: "SQLite" }), { type: "entity", name: "SQLite" });
  assert.deepEqual(K.skyAction({ id: "more:topic:Rust", kind: "more", topic: "topic:Rust" }), { type: "members", topic: "topic:Rust" });
  assert.equal(K.skyAction(undefined), null);
});

test("skySummary counts what the level shows", () => {
  const graph = { focus: "x" };
  assert.equal(K.skySummary(graph, [topic("topic:A", 1), mem(1), mem(2)]), "1 topic · 2 memories");
  assert.equal(K.skySummary(graph, []), "Nothing here.");
  assert.equal(K.skySummary(graph, [], true), "Nothing here under these filters.");
  // An empty root with nothing filtered: no topic tree, not hidden by filters.
  assert.equal(K.skySummary({ focus: "root" }, []), "No topics yet: this server's topic tree has not been built.");
  assert.equal(K.skySummary({ focus: "root" }, [], true), "Nothing here under these filters.");
  assert.equal(K.skySummary(null, []), "");
});

test("skyStatusLine: only a current, settled, successful graph speaks", () => {
  const emptyRoot = { focus: "root", nodes: [{ id: "root", kind: "root", label: "All topics", count: 0 }], key: "k-filtered" };
  // A filtered empty root, read for the filtered state: the filter message.
  assert.equal(K.skyStatusLine({ graph: emptyRoot, loading: false, error: null }, "k-filtered", true), "Nothing here under these filters.");
  // The last filter cleared: the old graph is kept while the new read runs,
  // and must not claim the tree is unbuilt, during the read or after a failure.
  assert.equal(K.skyStatusLine({ graph: emptyRoot, loading: true, error: null }, "k-clear", false), "");
  assert.equal(K.skyStatusLine({ graph: emptyRoot, loading: false, error: null }, "k-clear", false), "");
  assert.equal(K.skyStatusLine({ graph: emptyRoot, loading: false, error: "Could not read the graph" }, "k-filtered", true), "");
  assert.equal(K.skyStatusLine({ graph: null, loading: false, error: null }, "k-clear", false), "");
  // The same empty root read for the unfiltered state: the tree is unbuilt.
  assert.equal(K.skyStatusLine({ graph: { ...emptyRoot, key: "k-clear" }, loading: false, error: null }, "k-clear", false),
    "No topics yet: this server's topic tree has not been built.");
});

test("skyHash is stable and skyHue in range", () => {
  assert.equal(K.skyHash("topic:Rust"), K.skyHash("topic:Rust"));
  assert.notEqual(K.skyHash("a"), K.skyHash("b"));
  const hue = K.skyHue("topic:Rust");
  assert.ok(hue >= 0 && hue < 360);
});
