// Unit tests for the Timeline's pure logic (src/dashboard/timeline_logic.js).
// Run: node --test crates/remind_me_api/tests/dashboard_js/timeline.test.js
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const TL = require("../../src/dashboard/timeline_logic.js");

const TODAY = "2026-12-05"; // a Saturday

/** A local instant on `day` at `hh:mm`, as the API would send it (UTC). */
const at = (day, hh, mm = 0) => {
  const [y, m, d] = day.split("-").map(Number);
  return new Date(y, m - 1, d, hh, mm).toISOString();
};

test("parsePeriod: a day, a week, and today for nothing, garbage or the future", () => {
  assert.deepEqual(TL.parsePeriod("", TODAY), { start: TODAY, days: 1 });
  assert.deepEqual(TL.parsePeriod("2026-12-03", TODAY), { start: "2026-12-03", days: 1 });
  assert.deepEqual(TL.parsePeriod("2026-11-22+7", TODAY), { start: "2026-11-22", days: 7 });
  assert.deepEqual(TL.parsePeriod("2026-11-22+3", TODAY), { start: "2026-11-22", days: 1 }, "only a week spans");
  assert.deepEqual(TL.parsePeriod("2026-02-30", TODAY), { start: TODAY, days: 1 }, "not a real day");
  assert.deepEqual(TL.parsePeriod("yesterday", TODAY), { start: TODAY, days: 1 });
  assert.deepEqual(TL.parsePeriod("2026-12-06", TODAY), { start: TODAY, days: 1 }, "nothing after today");
});

test("periodArg is parsePeriod's inverse", () => {
  for (const p of [{ start: "2026-12-03", days: 1 }, { start: "2026-11-22", days: 7 }]) {
    assert.deepEqual(TL.parsePeriod(TL.periodArg(p), TODAY), p);
  }
});

test("periodWindow: local midnight to the next, until exclusive", () => {
  const w = TL.periodWindow({ start: "2026-12-03", days: 1 });
  assert.equal(w.since, new Date(2026, 11, 3).toISOString());
  assert.equal(w.until, new Date(2026, 11, 4).toISOString());
  const week = TL.periodWindow({ start: "2026-11-30", days: 7 });
  assert.equal(week.until, new Date(2026, 11, 7).toISOString(), "a week crosses the month");
});

test("periodLabel: Today, Yesterday, weekdays, Last week, then dates", () => {
  const label = (start, days = 1) => TL.periodLabel({ start, days }, TODAY);
  assert.equal(label("2026-12-05"), "Today");
  assert.equal(label("2026-12-04"), "Yesterday");
  assert.equal(label("2026-12-03"), "Thursday");
  assert.equal(label("2026-11-29"), "Sunday", "six days ago is still a weekday name");
  assert.equal(label("2026-11-28"), "Saturday 28 November", "a week ago is a date");
  assert.equal(label("2025-12-31"), "Wednesday 31 December 2025", "another year names it");
  assert.equal(label("2026-11-22", 7), "Last week");
  assert.equal(label("2026-11-01", 7), "Week of Sunday 1 November");
});

test("railPeriods: the last seven days one by one, then the week before", () => {
  const rail = TL.railPeriods(TODAY);
  assert.deepEqual(rail.map(TL.periodArg), [
    "2026-12-05", "2026-12-04", "2026-12-03", "2026-12-02", "2026-12-01", "2026-11-30", "2026-11-29", "2026-11-22+7",
  ]);
  assert.equal(TL.periodLabel(rail[7], TODAY), "Last week");
});

test("stepPeriod: a day or a week at a time, never past today", () => {
  assert.deepEqual(TL.stepPeriod({ start: "2026-12-01", days: 1 }, -1, TODAY), { start: "2026-11-30", days: 1 });
  assert.deepEqual(TL.stepPeriod({ start: "2026-12-04", days: 1 }, 1, TODAY), { start: TODAY, days: 1 });
  assert.equal(TL.stepPeriod({ start: TODAY, days: 1 }, 1, TODAY), null);
  assert.deepEqual(TL.stepPeriod({ start: "2026-11-22", days: 7 }, -1, TODAY), { start: "2026-11-15", days: 7 });
  assert.deepEqual(TL.stepPeriod({ start: "2026-11-22", days: 7 }, 1, TODAY), { start: "2026-11-29", days: 7 });
});

test("hangTime: local 24-hour HH:MM, and a placeholder for garbage", () => {
  assert.equal(TL.hangTime(at(TODAY, 9, 5)), "09:05");
  assert.equal(TL.hangTime(at(TODAY, 23, 59)), "23:59");
  assert.equal(TL.hangTime("nope"), "--:--");
});

test("writerLabel: You, a model's id, an importer, the rest as stored", () => {
  assert.equal(TL.writerLabel("human"), "You");
  assert.equal(TL.writerLabel("model:claude-x"), "claude-x");
  assert.equal(TL.writerLabel("importer:raindrop"), "import: raindrop");
  assert.equal(TL.writerLabel("hook"), "hook");
  assert.equal(TL.writerLabel(""), "unknown");
});

const mem = (id, hh, extra = {}) => ({ id, content: "line one of " + id + "\nmore of " + id, created_at: at(TODAY, hh), written_by: "human", source: "manual", metadata: {}, ...extra });

test("journalEntries: a conversation's rows collapse into one entry led by its summary", () => {
  const rows = [
    mem("fact", 15, { source_capture_id: "cap1", memory_type: "fact", written_by: "model:m" }),
    mem("plain", 14, { memory_type: "decision", project: "Remindme", client: "claude-code" }),
    mem("dialog", 13, { capture_id: "cap1", category: "dialog", written_by: "hook" }),
    mem("summary", 12, { capture_id: "cap1", metadata: { type: "summary", title: "Talked about SQLite" }, written_by: "hook", client: "claude.ai" }),
  ];
  const entries = TL.journalEntries(rows);
  assert.equal(entries.length, 2);
  const [conv, plain] = entries;
  assert.equal(conv.kind, "conversation");
  assert.equal(conv.key, "c:cap1");
  assert.equal(conv.lead.id, "summary", "the summary leads");
  assert.equal(conv.title, "Talked about SQLite");
  assert.equal(conv.at, rows[0].created_at, "placed at its newest row");
  assert.equal(conv.rows.length, 3);
  assert.equal(conv.writer, "hook");
  assert.equal(conv.surface, "claude.ai");
  assert.equal(plain.kind, "decision");
  assert.equal(plain.title, "line one of plain");
  assert.equal(plain.summary, "more of plain");
  assert.equal(plain.surface, "claude-code");
  assert.equal(plain.project, "Remindme");
});

test("journalEntries: a capture with no summary is led by its dialog; an artifact stands alone", () => {
  const entries = TL.journalEntries([
    mem("d2", 11, { capture_id: "cap2", category: "dialog" }),
    mem("f2", 10, { source_capture_id: "cap2" }),
    mem("art", 9, { capture_id: "cap3", metadata: { source_artifact: { store: "s", id: "a" } } }),
  ]);
  assert.deepEqual(entries.map(e => [e.key, e.lead.id]), [["c:cap2", "d2"], ["m:art", "art"]]);
  assert.equal(entries[1].kind, "memory", "an untyped plain row is a memory");
});

test("writerCounts and byWriter", () => {
  const entries = TL.journalEntries([
    mem("a", 3, { written_by: "hook" }), mem("b", 2, { written_by: "human" }), mem("c", 1, { written_by: "hook" }),
  ]);
  assert.deepEqual(TL.writerCounts(entries), [{ writer: "hook", n: 2 }, { writer: "human", n: 1 }]);
  assert.deepEqual(TL.byWriter(entries, "human").map(e => e.lead.id), ["b"]);
  assert.equal(TL.byWriter(entries, "").length, 3);
});

test("dayGroups: one heading per local day, newest first", () => {
  const entries = TL.journalEntries([
    { ...mem("a", 9), created_at: at("2026-12-04", 9) },
    { ...mem("b", 8), created_at: at("2026-12-04", 1) },
    { ...mem("c", 7), created_at: at("2026-12-02", 23) },
  ]);
  assert.deepEqual(TL.dayGroups(entries).map(g => [g.day, g.entries.length]), [["2026-12-04", 2], ["2026-12-02", 1]]);
});
