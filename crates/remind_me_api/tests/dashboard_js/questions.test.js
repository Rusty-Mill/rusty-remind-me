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

// A project switch (PR #503 review): the rendered screen, header and rows,
// shows only a payload loaded for the project now picked, so project A's
// rows and blocking count never appear under B while B loads, after B
// loads, or after B fails; the all-projects sentinel likewise.

/** Plain-object stand-ins for the page's DOM helpers, so the real view
 * functions render under Node. */
function stubDom() {
  globalThis.h = (tag, attrs, ...children) => ({ tag, attrs: attrs || {}, children });
  globalThis.spinner = () => h("i", null);
  globalThis.note = (kind, text) => h("div", { class: "note " + kind }, text);
  globalThis.empty = (title, text) => h("div", { class: "empty" }, title, text);
  globalThis.routeHash = (view, arg = "") => "#" + view + (arg ? "-" + arg : "");
  globalThis.render = () => {};
}

/** All the text a rendered node holds. */
function textOf(node) {
  if (node === null || node === undefined || node === false) return "";
  if (Array.isArray(node)) return node.map(textOf).join(" ");
  if (typeof node !== "object") return String(node);
  return node.children.map(textOf).join(" ");
}

/** The question numbers a rendered node lists. */
function refsOf(node, out = []) {
  if (Array.isArray(node)) node.forEach(n => refsOf(n, out));
  else if (node && typeof node === "object") {
    if (node.attrs.class === "dec-ref") out.push(textOf(node));
    node.children.forEach(c => refsOf(c, out));
  }
  return out;
}

const counts = (blocking, open) => ({ blocking, open, answered: 0, abandoned: 0 });
const row = (id, ref, group) => ({ id, question_ref: ref, group, project: "", content: id, created_at: "2026-12-01T10:00:00Z", answered_by: [] });

test("a project switch never shows the previous project's questions or count", async () => {
  stubDom();
  const A = { counts: counts(2, 0), questions: [row("a1", "Q1001", "blocking"), row("a2", "Q1002", "blocking")] };
  const B = { counts: counts(0, 1), questions: [row("b1", "Q1003", "open")] };
  const pending = [];
  globalThis.api = path => new Promise((resolve, reject) => pending.push({ path, resolve, reject }));
  const settle = async (how, value) => { const p = pending.shift(); p[how](value); await new Promise(r => setImmediate(r)); };

  globalThis.S = { project: "A" };
  Q.questionsView(); // starts A's load
  await settle("resolve", A);
  let screen = Q.questionsView();
  assert.match(textOf(screen), /2 blocking questions waiting on you/);
  assert.deepEqual(refsOf(screen), ["Q1001", "Q1002"]);

  // B pending: the view starts B's load; nothing of A's shows.
  S.project = "B";
  screen = Q.questionsView();
  assert.equal(pending[0].path, "/questions?project=B");
  assert.doesNotMatch(textOf(screen), /waiting on you|Nothing blocks/);
  assert.deepEqual(refsOf(screen), []);
  assert.match(textOf(screen), /Loading questions/);

  // B succeeds: B's own count and rows.
  await settle("resolve", B);
  screen = Q.questionsView();
  assert.match(textOf(screen), /Nothing blocks on you/);
  assert.deepEqual(refsOf(screen), ["Q1003"]);

  // Back to A, then B fails: the error shows, with neither A's nor B's rows or count.
  S.project = "A";
  Q.questionsView();
  await settle("resolve", A);
  S.project = "B";
  screen = Q.questionsView();
  assert.deepEqual(refsOf(screen), []);
  await settle("reject", new Error("offline"));
  screen = Q.questionsView();
  assert.match(textOf(screen), /Could not load questions: offline/);
  assert.doesNotMatch(textOf(screen), /waiting on you|Nothing blocks/);
  assert.deepEqual(refsOf(screen), []);

  // All projects is a project of its own, both ways.
  S.project = "";
  screen = Q.questionsView();
  assert.equal(pending[0].path, "/questions");
  assert.deepEqual(refsOf(screen), []);
  assert.doesNotMatch(textOf(screen), /offline|waiting on you/);
  await settle("resolve", A);
  screen = Q.questionsView();
  assert.deepEqual(refsOf(screen), ["Q1001", "Q1002"]);
  S.project = "B";
  screen = Q.questionsView();
  assert.deepEqual(refsOf(screen), []);
  assert.doesNotMatch(textOf(screen), /waiting on you/);
  await settle("resolve", B);
  assert.deepEqual(refsOf(Q.questionsView()), ["Q1003"]);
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
