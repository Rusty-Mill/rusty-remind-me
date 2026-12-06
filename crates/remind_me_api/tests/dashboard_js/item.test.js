// Unit tests for the Item screen's pure logic (src/dashboard/item_logic.js,
// Mill Board #1691). item_logic.js reads logic.js's globals in the page, so
// they are put on globalThis first, as the page's script order does.
// Run: node --test crates/remind_me_api/tests/dashboard_js/item.test.js
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
Object.assign(globalThis, require("../../src/dashboard/logic.js"));
const I = require("../../src/dashboard/item_logic.js");

const NOW = Date.parse("2026-12-06T12:00:00Z");
const base = {
  id: "mem_1", content: "SQLite is the store", category: "decision", tags: ["store"], metadata: {}, source: "mcp",
  created_at: "2026-12-01T10:00:00Z", updated_at: "2026-12-01T10:00:00Z", vitality: 0.923, confidence: 1,
  written_by: "model:claude", client: "claude-code", memory_type: "decision", project: "rusty-remind-me", sensitive: false,
};
const row = (rows, label) => rows.find(r => r.label === label);
const texts = r => r.parts.map(p => p.text);

test("revisionChanges: each revision against the state after it", () => {
  const memory = { ...base, content: "third", tags: ["a", "b"] };
  const revisions = [
    { id: 2, content: "second", category: "decision", tags: '["a","b"]', metadata: "{}", sensitive: false, project: "rusty-remind-me" },
    { id: 1, content: "second", category: "fact", tags: '["a"]', metadata: '{"x":1}', sensitive: false, project: null },
  ];
  const out = I.revisionChanges(memory, revisions);
  assert.deepEqual(out.map(o => o.changed), [["content"], ["category", "tags", "metadata", "project"]]);
  assert.equal(out[0].revision.id, 2);
});

test("revisionChanges: metadata key order is not a change; a pre-v33 revision skips project", () => {
  const memory = { ...base, metadata: { b: 2, a: 1 } };
  const rev = { id: 1, content: base.content, category: base.category, tags: '["store"]', metadata: '{"a":1,"b":2}', sensitive: null };
  assert.deepEqual(I.revisionChanges(memory, [rev])[0].changed, []);
  assert.deepEqual(I.revisionChanges(memory, []), []);
  assert.deepEqual(I.revisionChanges(memory, undefined), []);
});

test("referenceHref: GitHub issues and PRs, http(s) URLs only, nothing else", () => {
  assert.equal(I.referenceHref({ kind: "pull", value: "Rusty-Mill/rusty-remind-me#425" }), "https://github.com/Rusty-Mill/rusty-remind-me/pull/425");
  assert.equal(I.referenceHref({ kind: "issue", value: "a/b#7" }), "https://github.com/a/b/issues/7");
  assert.equal(I.referenceHref({ kind: "issue", value: "#7" }), "");
  assert.equal(I.referenceHref({ kind: "url", value: "https://x.dev/p" }), "https://x.dev/p");
  assert.equal(I.referenceHref({ kind: "url", value: "javascript:alert(1)" }), "");
  assert.equal(I.referenceHref({ kind: "commit", value: "abc" }), "");
  assert.equal(I.referenceHref({ kind: "path", value: "src/x.rs" }), "");
});

test("referenceText: label first, commits cut to ten", () => {
  assert.equal(I.referenceText({ kind: "commit", value: "0123456789abcdef" }), "0123456789");
  assert.equal(I.referenceText({ kind: "attachment", value: "sha256:ff", label: "notes.pdf" }), "notes.pdf");
});

test("validity: always, a window, open ends, and ended", () => {
  assert.deepEqual(I.validity({}, NOW), { text: "Always", ended: false });
  assert.equal(I.validity({ valid_until: "2026-12-01T00:00:00Z" }, NOW).ended, true);
  assert.equal(I.validity({ valid_until: "2027-01-01T00:00:00Z" }, NOW).ended, false);
  assert.match(I.validity({ valid_from: "2026-01-01T00:00:00Z" }, NOW).text, /^From /);
  assert.match(I.validity({ valid_from: "2026-01-01T00:00:00Z", valid_until: "2027-01-01T00:00:00Z" }, NOW).text, / to /);
});

test("itemRows: provenance, links and scores from the memory and its trail", () => {
  const trail = {
    topics: ["Store and schema"],
    entities: [{ id: "ent_1", name: "SQLite", kind: "tool" }],
    references: [{ kind: "pull", value: "Rusty-Mill/rusty-remind-me#425" }],
  };
  const rows = I.itemRows({ ...base, source_capture_id: "cap_9" }, trail, NOW);
  assert.deepEqual(texts(row(rows, "Written by")), ["model:claude", "via claude-code"]);
  assert.deepEqual(texts(row(rows, "Rung and source")), ["fact", "source mcp", "dialog"]);
  assert.deepEqual(row(rows, "Rung and source").parts[2].route, ["sources", "cap_9"]);
  assert.deepEqual(row(rows, "Entities").parts[0].route, ["explore", "SQLite"]);
  assert.equal(row(rows, "References").parts[0].href, "https://github.com/Rusty-Mill/rusty-remind-me/pull/425");
  assert.deepEqual(texts(row(rows, "Topics")), ["Store and schema"]);
  assert.deepEqual(texts(row(rows, "Vitality")), ["0.92", "confidence 1.00"]);
  assert.deepEqual(texts(row(rows, "Sensitive")), ["No"]);
  assert.equal(row(rows, "Session"), undefined, "a row with nothing is left out");
});

test("itemRows: without a trail yet, and an unknown writer", () => {
  const rows = I.itemRows({ ...base, written_by: "unknown", client: null, project: null, sensitive: true }, null, NOW);
  assert.deepEqual(texts(row(rows, "Written by")), ["Unknown writer"]);
  assert.deepEqual(texts(row(rows, "Project")), ["None"]);
  assert.equal(row(rows, "Entities"), undefined);
  assert.deepEqual(texts(row(rows, "Sensitive")), ["Yes, hidden until revealed"]);
});

test("revertMessage: reverted, no change, a refusal and nonsense", () => {
  assert.ok(I.revertMessage({ status: "reverted", revision_id: 3 }, 3).ok);
  assert.match(I.revertMessage({ status: "no_change" }, 3).ok, /Nothing changed/);
  assert.equal(I.revertMessage({ error: "Memory m has no revision 3" }, 3).err, "Memory m has no revision 3");
  assert.ok(I.revertMessage({ status: "weird" }, 3).err);
  assert.ok(I.revertMessage(null, 3).err);
});

test("feedbackMessage: the signal and the new vitality, or the refusal", () => {
  assert.equal(I.feedbackMessage({ signal: "helpful", vitality: 1.234 }).ok, "Marked helpful. Vitality is now 1.23.");
  assert.equal(I.feedbackMessage({ error: "Not found" }).err, "Not found");
});

test("MEMORY_TYPES matches the reclassify route's kinds", () => {
  assert.equal(I.MEMORY_TYPES.length, 12);
  assert.ok(I.MEMORY_TYPES.includes("unclassified"));
});
