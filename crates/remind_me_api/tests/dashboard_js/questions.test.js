// Unit tests for the Questions screen's pure logic (src/dashboard/questions.js).
// Run: node --test crates/remind_me_api/tests/dashboard_js/questions.test.js
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const Q = require("../../src/dashboard/questions.js");

test("the path carries the project only when one is picked", () => {
  assert.equal(Q.questionsPath(""), "/questions");
  assert.equal(Q.questionsPath("mill board"), "/questions?project=mill%20board");
});

test("groups come blocking first and only blocking waits on Nano", () => {
  assert.deepEqual(Q.QUESTION_GROUPS.map(g => g.id), ["blocking", "open", "answered", "abandoned"]);
  assert.deepEqual(Q.QUESTION_GROUPS.filter(g => g.waits).map(g => g.id), ["blocking"]);
});

test("groupQuestions keeps the API's order and files unknown groups as open", () => {
  const g = Q.groupQuestions([
    { id: "a", group: "blocking" }, { id: "b", group: "blocking" },
    { id: "c", group: "mystery" }, { id: "d", group: "answered" },
  ]);
  assert.deepEqual(g.blocking.map(q => q.id), ["a", "b"]);
  assert.deepEqual(g.open.map(q => q.id), ["c"]);
  assert.deepEqual(g.answered.map(q => q.id), ["d"]);
  assert.deepEqual(g.abandoned, []);
  assert.deepEqual(Q.groupQuestions(null).open, []);
});

test("refName prefers the number, then the start of the id", () => {
  assert.equal(Q.refName({ id: "x", question_ref: "Q1004" }), "Q1004");
  assert.equal(Q.refName({ id: "d", ref: "D244" }), "D244");
  assert.equal(Q.refName({ id: "mem_0123456789abcdef" }), "mem_01234567");
  assert.equal(Q.refName(null), "");
});

test("questionAge counts whole days from the question's day", () => {
  const now = Date.parse("2026-12-07T15:00:00Z");
  assert.equal(Q.questionAge({ date: "2026-12-07" }, now), "today");
  assert.equal(Q.questionAge({ date: "2026-12-06" }, now), "1 day ago");
  assert.equal(Q.questionAge({ created_at: "2026-12-01T10:00:00Z" }, now), "6 days ago");
  assert.equal(Q.questionAge({ created_at: "not a date" }, now), "");
});

test("blockingLabel says the flag in words and nothing for legacy rows", () => {
  assert.equal(Q.blockingLabel({ blocking: "y" }), "Blocking");
  assert.equal(Q.blockingLabel({ blocking: "n" }), "Not blocking");
  assert.equal(Q.blockingLabel({}), "");
});
