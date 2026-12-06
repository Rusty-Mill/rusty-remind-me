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
  const path = SL.request("", SL.withChip(F({ writer: "human", type: "decision", tags: ["a", "b"] }), "when", "last-week"), "", -5);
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
  assert.equal(SL.whenPhrase("someday"), "");
  assert.deepEqual(SL.withChip(F({ until: "2026-01-01" }), "when", "7d"), F({ since: "past 7 days" }), "a date chip replaces the window");
  assert.deepEqual(SL.withChip(F(), "when", "someday"), F());
  assert.deepEqual(SL.withoutChip(F({ since: "2d", until: "today" }), "when", "2d"), F());
});

test("windowLabel: the chip's label when one names it, else the bounds", () => {
  assert.equal(SL.windowLabel("past 7 days", ""), "past 7 days");
  assert.equal(SL.windowLabel("past 7 days", "today"), "past 7 days to today");
  assert.equal(SL.windowLabel("2d", ""), "since 2d");
  assert.equal(SL.windowLabel("", "2026-01-01T00:00:00Z"), "until 2026-01-01T00:00:00Z");
  assert.equal(SL.windowLabel("", ""), "");
});

test("request: a window no chip names goes as stored", () => {
  const p = params(SL.request("", F({ since: "2026-01-01T00:00:00Z", until: "yesterday" }), "", 0));
  assert.deepEqual([p.since, p.until], ["2026-01-01T00:00:00Z", "yesterday"]);
});

test("chips: every set filter, project first, readable labels", () => {
  const chips = SL.chips(F({ category: "fact", tags: ["a"], entity: "E", type: "decision", writer: "model:claude-code", since: "past 7 days" }), "p");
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
  const f = F({ category: "decision", tags: ["r3"], entity: "SQLite", writer: "human", type: "decision", since: "past 30 days" });
  const body = SL.savedInput(" store ", " backend ", f, "remind-me", true);
  assert.deepEqual(body, {
    name: "store", query: "backend", category: "decision", tags: ["r3"], entity: "SQLite", project: "remind-me",
    written_by: "human", memory_type: "decision", since: "past 30 days", until: null, watch: true,
  });
  // As GET /api/saved-searches returns it: the chips sit in `filters`.
  const { name, query, watch, ...filters } = body;
  assert.deepEqual(SL.fromSaved({ name, query, watch, filters }), { q: "backend", project: "remind-me", filters: f });
});

test("fromSaved: old saved searches, and windows no date chip names kept as stored", () => {
  assert.deepEqual(SL.fromSaved({ query: "x" }), { q: "x", project: "", filters: F() });
  const run = filters => SL.fromSaved({ query: "x", filters }).filters;
  assert.deepEqual(run({ since: "2d" }), F({ since: "2d" }));
  assert.deepEqual(run({ since: "2026-01-01T00:00:00Z", until: "today" }), F({ since: "2026-01-01T00:00:00Z", until: "today" }));
  // Run again and saved again, the window is the same.
  const again = SL.savedInput("n", "x", run({ since: "2d", until: "today" }), "", false);
  assert.deepEqual([again.since, again.until], ["2d", "today"]);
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
