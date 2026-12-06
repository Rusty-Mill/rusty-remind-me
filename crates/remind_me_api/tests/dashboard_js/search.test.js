// Unit tests for the Search screen's pure logic (src/dashboard/search_logic.js).
// Run: node --test crates/remind_me_api/tests/dashboard_js/search.test.js
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const SL = require("../../src/dashboard/search_logic.js");

const F = (over = {}) => ({ ...SL.emptyFilters(), ...over });
const params = path => Object.fromEntries(new URLSearchParams(path.split("?")[1]));

test("request: nothing set lists every memory, newest first", () => {
  const path = SL.request("  ", F(), "", 0);
  assert.ok(path.startsWith("/memories?"));
  assert.deepEqual(params(path), { limit: "20", offset: "0" });
});

test("request: a query with two chips is one paged search", () => {
  const path = SL.request("store backend", F({ category: "decision", tags: ["r3"] }), "remind-me", 40);
  assert.ok(path.startsWith("/memories/search?"));
  assert.deepEqual(params(path), { q: "store backend", project: "remind-me", category: "decision", tags: "r3", limit: "20", offset: "40" });
});

test("request: every chip is a search parameter, even with no query", () => {
  const path = SL.request("", F({ writer: "human", type: "decision", when: "last-week", tags: ["a", "b"] }), "", -5);
  assert.ok(path.startsWith("/memories/search?"));
  assert.deepEqual(params(path), {
    tags: "a,b", memory_type: "decision", written_by: "human", since: "last week", limit: "20", offset: "0",
  });
  assert.ok(SL.request("", F(), "p", 0).startsWith("/memories/search?"), "the project chip alone searches");
});

test("request: the entity rides in q as its token, quoted when it has a space", () => {
  assert.equal(params(SL.request("", F({ entity: "SQLite" }), "", 0)).q, "entity:SQLite");
  assert.equal(params(SL.request("bench", F({ entity: "R3 benchmark" }), "", 0)).q, 'bench entity:"R3 benchmark"');
  assert.equal(SL.entityToken(' "x" '), "entity:x");
});

test("date chips are plain English phrases the server resolves", () => {
  assert.deepEqual(SL.WHEN.map(([id]) => SL.whenPhrase(id)), ["today", "yesterday", "past 7 days", "last week", "past 30 days"]);
  assert.equal(SL.whenLabel("7d"), "Past 7 days");
  assert.equal(SL.whenPhrase("someday"), "");
});

test("chips: every set filter, project first, readable labels", () => {
  const chips = SL.chips(F({ category: "fact", tags: ["a"], entity: "E", type: "decision", writer: "model:claude-code", when: "7d" }), "p");
  assert.deepEqual(chips.map(c => [c.key, c.label]), [
    ["project", "project: p"], ["category", "category: fact"], ["tags", "#a"], ["entity", "entity: E"],
    ["type", "type: decision"], ["writer", "writer: claude-code"], ["when", "when: past 7 days"],
  ]);
  assert.deepEqual(SL.chips(F(), ""), []);
});

test("withChip and withoutChip: chips add and come off cleanly", () => {
  let f = SL.withChip(F(), "tags", " Alpha ");
  f = SL.withChip(f, "tags", "alpha");
  f = SL.withChip(f, "tags", "beta");
  f = SL.withChip(f, "writer", "human");
  f = SL.withChip(f, "entity", "   ");
  assert.deepEqual(f, F({ tags: ["alpha", "beta"], writer: "human" }));
  assert.deepEqual(SL.withoutChip(f, "tags", "alpha"), F({ tags: ["beta"], writer: "human" }));
  assert.deepEqual(SL.withoutChip(f, "writer", "human"), F({ tags: ["alpha", "beta"] }));
  assert.deepEqual(f.tags, ["alpha", "beta"], "the old filters are not changed");
});

test("savedInput and fromSaved round-trip the query, chips and project", () => {
  const f = F({ category: "decision", tags: ["r3"], entity: "SQLite", writer: "human", type: "decision", when: "30d" });
  const body = SL.savedInput(" store ", " backend ", f, "remind-me", true);
  assert.deepEqual(body, {
    name: "store", query: "backend", category: "decision", tags: ["r3"], entity: "SQLite", project: "remind-me",
    written_by: "human", memory_type: "decision", since: "past 30 days", watch: true,
  });
  // As GET /api/saved-searches returns it: the chips sit in `filters`.
  const { name, query, watch, ...filters } = body;
  assert.deepEqual(SL.fromSaved({ name, query, watch, filters }), { q: "backend", project: "remind-me", filters: f });
});

test("fromSaved: old saved searches and unknown windows", () => {
  assert.deepEqual(SL.fromSaved({ query: "x" }), { q: "x", project: "", filters: F() });
  assert.equal(SL.fromSaved({ query: "x", filters: { since: "2026-01-01" } }).filters.when, "");
  assert.equal(SL.fromSaved({ query: "x", filters: { since: "yesterday", until: "today" } }).filters.when, "");
});

test("pageLabel", () => {
  assert.equal(SL.pageLabel(57, 20, 20), "21–40 of 57");
  assert.equal(SL.pageLabel(0, 0, 0), "No results");
});

test("resultMeta and facets: writer, surface and type", () => {
  const rows = [
    { written_by: "human", source: "manual", memory_type: "decision", metadata: {} },
    { written_by: "model:claude-code", client: "claude-code", source: "auto_capture", memory_type: "fact", metadata: {} },
    { written_by: "model:claude-code", client: "unknown", source: "unknown", capture_id: "c1", metadata: { type: "summary" } },
  ];
  assert.deepEqual(SL.resultMeta({ ...rows[1], created_at: "t" }), { kind: "memory", writer: "claude-code", surface: "claude-code", at: "t" });
  const fc = SL.facets(rows);
  assert.deepEqual(fc.writer, [["model:claude-code", "claude-code", 2], ["human", "You", 1]]);
  assert.deepEqual(fc.type, [["decision", "decision", 1], ["fact", "fact", 1]]);
  assert.deepEqual(fc.surface, [["claude-code", "claude-code", 1], ["manual", "manual", 1]]);
});
