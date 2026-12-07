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

// A project switch (PR #503 review): the screen shows only a payload loaded
// for the project now picked, so project A's rows and blocking count never
// appear under B while B loads, after B loads, or after B fails.
test("a project switch never shows the previous project's questions or count", async () => {
  const A = { counts: { blocking: 2, open: 0, answered: 0, abandoned: 0 }, questions: [{ id: "a1", group: "blocking" }, { id: "a2", group: "blocking" }] };
  const B = { counts: { blocking: 0, open: 1, answered: 0, abandoned: 0 }, questions: [{ id: "b1", group: "open" }] };
  const pending = [];
  globalThis.render = () => {};
  globalThis.api = path => new Promise((resolve, reject) => pending.push({ path, resolve, reject }));
  globalThis.S = { project: "A" };

  const a = Q.loadQuestions();
  pending.shift().resolve(A);
  await a;
  assert.equal(Q.shownQuestions(Q.QS, "A"), A);

  // B pending: nothing of A's shows under B, and there is no error yet.
  S.project = "B";
  const b = Q.loadQuestions();
  assert.equal(Q.shownQuestions(Q.QS, "B"), null);
  assert.equal(Q.questionsError(Q.QS, "B"), null);

  // B succeeds: B's own rows and count.
  pending.shift().resolve(B);
  await b;
  assert.deepEqual(Q.shownQuestions(Q.QS, "B").questions.map(q => q.id), ["b1"]);
  assert.equal(Q.shownQuestions(Q.QS, "B").counts.blocking, 0);

  // Back to A, then B fails: the error shows and neither A's nor B's old payload does.
  S.project = "A";
  const a2 = Q.loadQuestions(true);
  pending.shift().resolve(A);
  await a2;
  S.project = "B";
  const failed = Q.loadQuestions(true);
  pending.shift().reject(new Error("offline"));
  await failed;
  assert.equal(Q.shownQuestions(Q.QS, "B"), null);
  assert.match(Q.questionsError(Q.QS, "B"), /offline/);
  assert.equal(Q.shownQuestions(Q.QS, "A"), null, "A's payload is not kept as B's either");

  // The all-projects sentinel is a project of its own.
  S.project = "";
  const all = Q.loadQuestions();
  assert.equal(Q.shownQuestions(Q.QS, ""), null);
  pending.shift().resolve(A);
  await all;
  assert.equal(Q.shownQuestions(Q.QS, ""), A);
  assert.equal(Q.shownQuestions(Q.QS, "B"), null);
});

test("only the latest request lands", async () => {
  const pending = [];
  globalThis.render = () => {};
  globalThis.api = () => new Promise(resolve => pending.push(resolve));
  globalThis.S = { project: "X" };
  const first = Q.loadQuestions(true);
  S.project = "Y";
  const second = Q.loadQuestions(true);
  pending[1]({ counts: { blocking: 0, open: 0, answered: 0, abandoned: 0 }, questions: [] });
  await second;
  pending[0]({ counts: { blocking: 9, open: 0, answered: 0, abandoned: 0 }, questions: [] });
  await first;
  assert.equal(Q.shownQuestions(Q.QS, "Y").counts.blocking, 0);
  assert.equal(Q.shownQuestions(Q.QS, "X"), null);
});
