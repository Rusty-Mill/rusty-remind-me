// Unit tests for the Today screen's pure logic (src/dashboard/today_logic.js).
// Run: node --test crates/remind_me_api/tests/dashboard_js/today.test.js
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const T = require("../../src/dashboard/today_logic.js");

// A local-time instant, so the day boundaries hold in any runner's zone.
const at = (d, hh, mm = 0) => new Date(2026, 11, d, hh, mm).getTime();
const iso = ms => new Date(ms).toISOString();
const NOW = at(6, 10);
const mem = (id, ms, extra = {}) => ({ id, content: "content " + id, category: "fact", created_at: iso(ms), ...extra });

test("dayStarts: local midnight today and yesterday", () => {
  assert.deepEqual(T.dayStarts(NOW), { today: at(6, 0), yesterday: at(5, 0) });
  assert.deepEqual(T.dayStarts(new Date(2027, 0, 1, 0, 30).getTime()).yesterday, new Date(2026, 11, 31).getTime(), "across a year");
});

test("windowStart: whichever of yesterday's start and 48 h back is earlier", () => {
  assert.equal(T.windowStart(NOW), NOW - T.DECISION_WINDOW_MS);
  const late = at(6, 23, 59);
  assert.equal(T.windowStart(late), Math.min(at(5, 0), late - T.DECISION_WINDOW_MS));
});

test("pageReachedStart: stops once the oldest on the page is before the start", () => {
  assert.equal(T.pageReachedStart([], NOW), true, "an empty page ends paging");
  assert.equal(T.pageReachedStart([mem("a", at(6, 9)), mem("b", at(5, 9))], at(6, 0)), true);
  assert.equal(T.pageReachedStart([mem("a", at(6, 9)), mem("b", at(6, 1))], at(6, 0)), false);
});

test("summarizeRecent: counts by local day, decisions in 48 h, feed newest first", () => {
  const list = [
    mem("t1", at(6, 9), { memory_type: "decision" }),
    mem("t2", at(6, 0)),
    mem("y1", at(5, 23, 59), { memory_type: "action_item" }),
    mem("y2", at(5, 0), { memory_type: "decision" }),
    mem("old", at(4, 11), { memory_type: "decision" }),
    mem("older", at(4, 9), { memory_type: "decision" }),
    { id: "bad", content: "x", created_at: "not a time" },
  ];
  const s = T.summarizeRecent(list, NOW);
  assert.equal(s.today, 2);
  assert.equal(s.yesterday, 2);
  assert.equal(s.decisions48, 3, "48 h back from 10:00 on the 6th is 10:00 on the 4th");
  assert.deepEqual(s.feed.today.map(t => t.id), ["t1", "t2"]);
  assert.deepEqual(s.feed.yesterday.map(t => t.id), ["y1", "y2"]);
});

test("ticketOf: kind, label, swatch, title, writer, surface and time", () => {
  const tk = T.ticketOf(mem("a", at(6, 9, 5), { memory_type: "action_item", content: "\n# Ship the strip\nmore", client: "claude-code", project: "remind-me" }));
  assert.deepEqual(tk, { id: "a", kind: "action_item", label: "action item", swatch: "action", title: "Ship the strip", writer: "claude-code", surface: "remind-me", time: "09:05" });
  const plain = T.ticketOf(mem("b", at(6, 9), { memory_type: "unclassified", category: "dialog", client: "unknown", written_by: "hook", source: "capture" }));
  assert.equal(plain.kind, "dialog", "unclassified falls back to the category");
  assert.equal(plain.swatch, "conversation");
  assert.equal(plain.writer, "hook", "an unknown client falls back to the writer");
  assert.equal(plain.surface, "capture", "no project falls back to the source");
});

test("titleOf cuts long first lines and names an empty memory", () => {
  assert.equal(T.titleOf({ content: "x".repeat(200) }, 10), "xxxxxxxxx…");
  assert.equal(T.titleOf({ content: "   \n  " }), "(empty)");
});

test("changeText: up, down and level", () => {
  assert.equal(T.changeText(38, 26), "+12 vs yesterday");
  assert.equal(T.changeText(3, 5), "−2 vs yesterday");
  assert.equal(T.changeText(4, 4), "same as yesterday");
});

test("isOpenAction: an outcome or a done/dropped status closes it", () => {
  assert.equal(T.isOpenAction({ metadata: {} }), true);
  assert.equal(T.isOpenAction({ metadata: null }), true);
  assert.equal(T.isOpenAction({ outcome: "done", metadata: {} }), false);
  assert.equal(T.isOpenAction({ metadata: { status: "done" } }), false);
  assert.equal(T.isOpenAction({ metadata: { status: "dropped" } }), false);
  assert.equal(T.isOpenAction({ metadata: { status: "in_progress" } }), true);
});

test("waitingItems: reviews, then contradictions, then overdue reminders, each with one action", () => {
  const items = T.waitingItems({
    reviews: [{ id: "d1", due: "2026-12-01T00:00:00Z", content: "SQLite as store" }],
    decisions: [{ id: "d2", content: "keep sync", conflicts: ["d9"] }, { id: "d3", content: "fine", conflicts: [] }],
    overdue: [{ id: "r1", content: "Re-enable the routine", remind_at: iso(at(5, 8)) }],
  });
  assert.deepEqual(items.map(i => [i.kind, i.id, i.action]), [["review", "d1", "open"], ["contradiction", "d2", "compare"], ["reminder", "r1", "done"]]);
  assert.equal(items[0].detail, "Review date 2026-12-01");
  assert.equal(items[1].detail, "Conflicts with d9");
  assert.match(items[2].detail, /^Was due 5 Dec 08:00$/);
  assert.deepEqual(T.waitingItems(), [], "nothing given, nothing waits");
  assert.deepEqual(T.waitingItems({ decisions: null }), [], "no decisions route yet");
});

test("headline: the day, what is new, what needs Nano, in words", () => {
  assert.equal(T.headline(NOW, { captured: 38, waiting: 3 }), "Sunday 6 December: 38 new memories, 3 things need you");
  assert.equal(T.headline(NOW, { captured: 1, waiting: 1 }), "Sunday 6 December: 1 new memory, 1 thing needs you");
  assert.equal(T.headline(NOW, { captured: 0, waiting: 0 }), "Sunday 6 December: nothing new yet, nothing needs you");
});

test("healthOf: healthy with facts, problems named, nothing for no status", () => {
  assert.equal(T.healthOf(null), null);
  const ok = T.healthOf({ version: "0.5.0", memory_count: 12345, schema_current: true, database_exists: true, backup_count: 0 }, 7);
  assert.deepEqual(ok, { ok: true, problems: [], parts: ["v0.5.0", "12,345 memories", "no backups yet", "wiki 7 pending"] });
  const bad = T.healthOf({ memory_count: 1, schema_current: false, database_exists: true, backup_count: 2, latest_backup: { created_at: iso(at(6, 3)) } });
  assert.equal(bad.ok, false);
  assert.deepEqual(bad.problems, ["schema out of date"]);
  assert.deepEqual(bad.parts, ["1 memory", "last backup 6 Dec 03:00"]);
});

test("waitingCapped: a full page from either source makes the count a lower bound", () => {
  const n = k => Array.from({ length: k }, (_, i) => ({ id: "m" + i }));
  assert.equal(T.waitingCapped(n(9), n(99)), false);
  assert.equal(T.waitingCapped(n(T.REVIEWS_CAP), []), true, "the digest lists at most 10 reviews");
  assert.equal(T.waitingCapped([], n(T.OVERDUE_CAP)), true, "one reminders read returns at most 100");
  assert.equal(T.headline(NOW, { captured: 2, waiting: 10, waitingCapped: true }), "Sunday 6 December: 2 new memories, 10+ things need you");
  assert.equal(T.headline(NOW, { captured: 1000, capturedCapped: true, waiting: 0 }), "Sunday 6 December: 1000+ new memories, nothing needs you", "a capped count stays a lower bound");
});

test("reminderRefusal: only a cleared outcome is success", () => {
  assert.equal(T.reminderRefusal({ outcome: "cleared", memory_id: "m" }), "");
  assert.equal(T.reminderRefusal({ error: "This key is read-only" }), "This key is read-only", "a 403 is shown, not swallowed");
  assert.equal(T.reminderRefusal({ outcome: "not_found" }), "That memory no longer exists.");
  assert.equal(T.reminderRefusal({ outcome: "rejected", reason: "bad time" }), "bad time");
  assert.equal(T.reminderRefusal(null), "No answer from the server.");
});
