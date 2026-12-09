// Dashboard: the Today screen's pure logic (#1687). No DOM, no fetch, no
// state: values in, values out, so it is unit-tested under Node
// (tests/dashboard_js/today.test.js) and today.js stays rendering and loading.
"use strict";

const HOUR_MS = 3600 * 1000;
/** How far back "Decisions, 48 h" looks, and so how far the feed pages. */
const DECISION_WINDOW_MS = 48 * HOUR_MS;

/** Local midnight today and yesterday, as epoch ms, for `now`. */
function dayStarts(now) {
  const today = new Date(now);
  today.setHours(0, 0, 0, 0);
  const yesterday = new Date(today);
  yesterday.setDate(yesterday.getDate() - 1);
  return { today: today.getTime(), yesterday: yesterday.getTime() };
}

/** Rows of each day Today lists; the day's count is the server's total. */
const FEED_ROWS = 20;
/** Characters of a row's content Today reads: a title needs a line. */
const TITLE_CHARS = 240;

/** The three windowed reads of GET /api/memories behind Today's counts and
 * feed (query strings, no project): today, yesterday, and decisions in 48 h.
 * `limit` is how many rows come back; `total` counts the whole window. */
function todayQueries(now) {
  const { today, yesterday } = dayStarts(now);
  const at = ms => new Date(ms).toISOString();
  const rows = { limit: String(FEED_ROWS), content_max: String(TITLE_CHARS) };
  return {
    today: { ...rows, since: at(today) },
    yesterday: { ...rows, since: at(yesterday), until: at(today) },
    decisions: { limit: "1", content_max: "1", memory_type: "decision", since: at(now - DECISION_WINDOW_MS) },
  };
}

/** What a memory is, for the swatch and its label: its memory_type, else
 * its category. */
function kindOf(m) {
  const t = m.memory_type;
  return t && t !== "unclassified" ? t : m.category || "memory";
}

/** A kind's label in plain words ("action_item" reads "action item"). */
const kindLabel = kind => String(kind).replace(/_/g, " ");

/** Which swatch colour class a kind takes. The kind is always written out
 * beside it too, so the colour is never the only signal. */
function swatchOf(kind) {
  if (kind === "decision") return "decision";
  if (kind === "action_item") return "action";
  if (kind === "dialog" || kind === "summary") return "conversation";
  return "other";
}

/** A memory's first line, cut to `n` characters: the ticket's title. */
function titleOf(m, n = 110) {
  const line = String(m.content || "").split("\n").find(l => l.trim()) || "";
  const t = line.trim().replace(/^#+\s*/, "");
  return t.length > n ? t.slice(0, n - 1) + "…" : t || "(empty)";
}

/** Who wrote it: the client when known, else the writer. */
function writerOf(m) {
  if (m.client && m.client !== "unknown") return m.client;
  return m.written_by && m.written_by !== "unknown" ? m.written_by : "";
}

/** A local clock time, "14:05". */
function clock(iso) {
  const d = new Date(iso);
  if (isNaN(d.getTime())) return "";
  const p = v => String(v).padStart(2, "0");
  return `${p(d.getHours())}:${p(d.getMinutes())}`;
}

/** A local day and time, "6 Dec 03:00"; empty for garbage. */
function shortWhen(iso) {
  const d = new Date(iso);
  if (isNaN(d.getTime())) return "";
  return d.toLocaleDateString("en-GB", { day: "numeric", month: "short" }) + " " + clock(iso);
}

/** One feed ticket. */
function ticketOf(m) {
  const kind = kindOf(m);
  return {
    id: m.id, kind, label: kindLabel(kind), swatch: swatchOf(kind), title: titleOf(m),
    writer: writerOf(m), surface: m.project || m.source || "", time: clock(m.created_at),
  };
}

/** The strip's counts and the day feed, from the answers to todayQueries:
 * each a `{total, memories}` page (newest first). The feed holds at most
 * FEED_ROWS a day; the counts are exact. */
function summarizeToday({ today, yesterday, decisions }) {
  return {
    today: today.total, yesterday: yesterday.total, decisions48: decisions.total,
    feed: { today: today.memories.map(ticketOf), yesterday: yesterday.memories.map(ticketOf) },
    more: { today: today.total - today.memories.length, yesterday: yesterday.total - yesterday.memories.length },
  };
}

/** "+12", "−3" or "same" against yesterday. */
function changeText(today, yesterday) {
  const d = today - yesterday;
  if (d === 0) return "same as yesterday";
  return (d > 0 ? "+" : "−") + Math.abs(d) + " vs yesterday";
}

/** An action item still to do: no outcome, and not marked done or dropped
 * (the session brief's rule, context_brief.rs). */
function isOpenAction(m) {
  if (m.outcome) return false;
  const status = m.metadata && m.metadata.status;
  return status !== "done" && status !== "dropped";
}

/** What waits on Nano, in the order he should take it: decisions due for
 * review, possible contradictions, then overdue reminders. Each carries the
 * one action its row offers. `decisions` is GET /api/decisions's list, or
 * null while that route does not exist. */
function waitingItems({ reviews = [], decisions = null, overdue = [] } = {}) {
  const items = [];
  for (const r of reviews) {
    items.push({ kind: "review", id: r.id, heading: "Review due", text: r.content, detail: r.due ? "Review date " + r.due.slice(0, 10) : "", action: "open" });
  }
  for (const d of decisions || []) {
    if (!Array.isArray(d.conflicts) || !d.conflicts.length) continue;
    items.push({ kind: "contradiction", id: d.id, heading: "Possible contradiction", text: d.content || "", detail: "Conflicts with " + d.conflicts.join(", "), action: "compare" });
  }
  for (const m of overdue) {
    items.push({ kind: "reminder", id: m.id, heading: "Overdue reminder", text: m.content || "", detail: m.remind_at ? "Was due " + shortWhen(m.remind_at) : "", action: "done" });
  }
  return items;
}

/** Most reviews `/api/digest` lists (core MAX_DIGEST_REMINDERS), and most
 * overdue reminders one `/api/reminders` read returns. */
const REVIEWS_CAP = 10;
const OVERDUE_CAP = 100;

/** Whether either waiting source may have held more than it returned, so
 * the waiting count is a lower bound. */
const waitingCapped = (reviews, overdue) => reviews.length >= REVIEWS_CAP || overdue.length >= OVERDUE_CAP;

/** Why clearing a reminder did not happen, or "" when it did: a refused
 * write (a read-only key's 403) or an outcome other than "cleared". */
function reminderRefusal(o) {
  if (!o) return "No answer from the server.";
  if (o.error) return o.error;
  if (o.outcome === "cleared") return "";
  if (o.outcome === "not_found") return "That memory no longer exists.";
  return o.reason || "The server did not clear the reminder.";
}

/** "Wednesday 9 December": the headline's day. */
const dayHeading = now => new Date(now).toLocaleDateString("en-GB", { weekday: "long", day: "numeric", month: "long" });

/** The page's one-line headline: the day, what is new, what needs Nano. */
function headline(now, { captured, capturedCapped = false, waiting, waitingCapped = false }) {
  const day = dayHeading(now);
  const c = captured + (capturedCapped ? "+" : "");
  const news = captured === 0 && !capturedCapped ? "nothing new yet" : c + (captured === 1 && !capturedCapped ? " new memory" : " new memories");
  const n = waiting + (waitingCapped ? "+" : "");
  const needs = waiting === 0 ? "nothing needs you" : n + (waiting === 1 && !waitingCapped ? " thing needs you" : " things need you");
  return `${day}: ${news}, ${needs}`;
}

/** The health line from GET /api/status: whether all is well, and the
 * facts worth a glance. Missing pieces are left out, not guessed. */
function healthOf(status, pendingCompile = 0) {
  if (!status) return null;
  const problems = [];
  if (status.schema_current === false) problems.push("schema out of date");
  if (status.database_exists === false) problems.push("database missing");
  const parts = [];
  if (status.version) parts.push("v" + status.version);
  const count = status.memory_count || 0;
  parts.push(count.toLocaleString("en-US") + (count === 1 ? " memory" : " memories"));
  const backup = status.latest_backup;
  if (backup && shortWhen(backup.created_at)) parts.push("last backup " + shortWhen(backup.created_at));
  else if (status.backup_count === 0) parts.push("no backups yet");
  if (pendingCompile > 0) parts.push("wiki " + pendingCompile + " pending");
  return { ok: problems.length === 0, problems, parts };
}

if (typeof module !== "undefined") {
  module.exports = {
    DECISION_WINDOW_MS, FEED_ROWS, TITLE_CHARS, dayStarts, todayQueries, kindOf, kindLabel, swatchOf, titleOf, writerOf,
    clock, shortWhen, ticketOf, summarizeToday, changeText, isOpenAction, waitingItems, REVIEWS_CAP, OVERDUE_CAP, waitingCapped, reminderRefusal, headline, dayHeading, healthOf,
  };
}
