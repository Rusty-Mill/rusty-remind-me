// Unit tests for the Candidates screen's pure logic (src/dashboard/candidates.js).
// Run: node --test crates/remind_me_api/tests/dashboard_js/candidates.test.js
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const C = require("../../src/dashboard/candidates.js");

test("the path carries the project only when one is picked", () => {
  assert.equal(C.candidatesPath(""), "/candidates");
  assert.equal(C.candidatesPath("mill board"), "/candidates?project=mill%20board");
});

test("stated candidates come first and only they wait on Nano", () => {
  assert.deepEqual(C.CANDIDATE_GROUPS.map(g => g.id), ["stated", "inferred"]);
  assert.deepEqual(C.CANDIDATE_GROUPS.filter(g => g.waits).map(g => g.id), ["stated"]);
});

test("groupCandidates keeps the API's order and files anything not stated as inferred", () => {
  const g = C.groupCandidates([
    { id: "a", basis: "stated" }, { id: "b", basis: "inferred" },
    { id: "c", basis: "stated" }, { id: "d" },
  ]);
  assert.deepEqual(g.stated.map(c => c.id), ["a", "c"]);
  assert.deepEqual(g.inferred.map(c => c.id), ["b", "d"]);
  assert.deepEqual(C.groupCandidates(null), { stated: [], inferred: [] });
});

test("the commands quote the id so a stray quote cannot break out", () => {
  assert.equal(C.keepCommand({ id: "mem_1" }), "rusty-remind-me candidates keep mem_1 'where you decided it'");
  assert.equal(C.dropCommand({ id: "mem_1" }), "rusty-remind-me candidates drop mem_1 'why'");
  assert.equal(C.keepCommand({ id: "a'b" }), "rusty-remind-me candidates keep 'a'\\''b' 'where you decided it'");
});

test("candidateKind names the record keeping would make", () => {
  assert.equal(C.candidateKind({ kind: "question" }), "Question");
  assert.equal(C.candidateKind({ kind: "decision" }), "Decision");
  assert.equal(C.candidateKind({}), "Decision");
});

test("candidateAge counts whole days from when the run found it", () => {
  const now = Date.parse("2026-12-20T15:00:00Z");
  assert.equal(C.candidateAge({ found_at: "2026-12-20T01:00:00Z" }, now), "today");
  assert.equal(C.candidateAge({ found_at: "2026-12-19T01:00:00Z" }, now), "1 day ago");
  assert.equal(C.candidateAge({ found_at: "nope" }, now), "");
});

test("a payload shows only for the project it was loaded for", () => {
  const cs = { data: { counts: {} }, dataKey: "mill", key: "mill", error: "boom" };
  assert.ok(C.shownCandidates(cs, "mill"));
  assert.equal(C.shownCandidates(cs, ""), null);
  assert.equal(C.candidatesError(cs, "mill"), "boom");
  assert.equal(C.candidatesError(cs, ""), null);
});
