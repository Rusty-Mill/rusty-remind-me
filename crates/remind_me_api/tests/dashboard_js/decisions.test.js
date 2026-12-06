// Unit tests for the Decisions screen's pure logic (src/dashboard/decisions.js).
// Run: node --test crates/remind_me_api/tests/dashboard_js/decisions.test.js
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const D = require("../../src/dashboard/decisions.js");

test("paths carry the project and always include resolved decisions", () => {
  assert.equal(D.decisionsPath(""), "/decisions?include_resolved=1");
  assert.equal(D.decisionsPath("mill board"), "/decisions?include_resolved=1&project=mill%20board");
  assert.equal(D.actionItemsPath("x"), "/memories?memory_type=action_item&limit=100&project=x");
});

test("waitingCount adds due and contradicted only", () => {
  assert.equal(D.waitingCount({ open: 5, due: 2, contradicted: 1, resolved: 9 }), 3);
  assert.equal(D.waitingCount(null), 0);
});

test("groupDecisions sorts due by oldest review date and files unknown groups as open", () => {
  const g = D.groupDecisions([
    { id: "a", group: "due", review_due: "2026-12-03T00:00:00Z" },
    { id: "b", group: "due", review_due: "2026-11-01T00:00:00Z" },
    { id: "c", group: "contradicted" },
    { id: "d", group: "mystery" },
    { id: "e", group: "resolved" },
  ]);
  assert.deepEqual(g.due.map(d => d.id), ["b", "a"]);
  assert.deepEqual(g.contradicted.map(d => d.id), ["c"]);
  assert.deepEqual(g.open.map(d => d.id), ["d"]);
  assert.deepEqual(g.resolved.map(d => d.id), ["e"]);
});

test("reviewLabel says every state in words", () => {
  assert.equal(D.reviewLabel({ review_state: "due", review_due: "2026-12-01T12:00:00Z" }), "Review due Dec 1, 2026");
  assert.equal(D.reviewLabel({ review_state: "held" }), "Held up");
  assert.equal(D.reviewLabel({ review_state: "reverted" }), "Didn't hold up");
  assert.equal(D.reviewLabel({ review_state: "unscheduled" }), "No review date");
});

test("decisionName prefers the D-number", () => {
  assert.equal(D.decisionName({ id: "mem_1", decision_ref: "D1007" }), "D1007");
  assert.equal(D.decisionName({ id: "mem_be03c0cd4d194190" }), "mem_be03c0cd");
  assert.equal(D.decisionName(undefined), "");
});

test("writeRequest picks the route and drops a blank note", () => {
  assert.deepEqual(D.writeRequest("mem_1", "review", "held", "  "), { path: "/memories/mem_1/review", body: { review: "held" } });
  assert.deepEqual(D.writeRequest("mem_1", "outcome", "done", " shipped "), { path: "/memories/mem_1/resolve", body: { outcome: "done", note: "shipped" } });
});

test("actionItems: only action items, open first by due, overdue flagged", () => {
  const now = Date.parse("2026-12-06T00:00:00Z");
  const rows = [
    { id: "late", memory_type: "action_item", content: "late", metadata: { owner: "Nano", due: "2026-12-01", status: "open" } },
    { id: "none", memory_type: "action_item", content: "no due", metadata: {} },
    { id: "soon", memory_type: "action_item", content: "soon", metadata: { due: "2026-12-09" } },
    { id: "done", memory_type: "action_item", content: "done", outcome: "done", metadata: { due: "2026-11-01" } },
    { id: "fact", memory_type: "fact", content: "not an action" },
  ];
  const items = D.actionItems(rows, now);
  assert.deepEqual(items.map(i => i.id), ["late", "soon", "none", "done"]);
  assert.equal(items[0].owner, "Nano");
  assert.equal(items[0].overdue, true);
  assert.equal(items[1].overdue, false);
  assert.equal(items[3].status, "done");
  assert.equal(items[3].overdue, false);
});

test("actionItemsComplete: only a full, filtered page is the whole list", () => {
  const item = { memory_type: "action_item" };
  assert.equal(D.actionItemsComplete({ memories: [item], has_more: false }), true);
  assert.equal(D.actionItemsComplete({ memories: [], has_more: false }), true);
  assert.equal(D.actionItemsComplete({ memories: [item], has_more: true }), false, "more pages");
  assert.equal(D.actionItemsComplete({ memories: [item, { memory_type: "fact" }], has_more: false }), false, "filter ignored");
  assert.equal(D.actionItemsComplete(null), false);
});
