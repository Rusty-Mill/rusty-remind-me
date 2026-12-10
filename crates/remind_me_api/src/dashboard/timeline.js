// Dashboard: the Timeline screen (#1690), direction C's daily record in A's
// tokens (D220). A day rail, then one page per day (or the week before last)
// with large hanging times; a captured conversation is one entry that
// unfolds through StretchText. Filters: the shared project chip (server-side)
// and the writer (here, so the writer counts stay whole).
//
// Its own state and loaders live here, not in stores.js, so the screen is
// one file. The pure parts are timeline_logic.js (`TL`). One read only:
// GET /api/memories with since/until, the window approved on #764.
//
// Loading follows the view: rendering the screen asks for what the route and
// the chip name (`timelineWant`), and a load runs only when that changed. So
// the route, the chip and the focus reload need no hook in the shell.
"use strict";

/** Rows read for one page at most; a busier page says it stops there. */
const TIMELINE_MAX_ROWS = 1000;
const TIMELINE_PAGE = 100;
/** Characters of each row the Timeline reads: a title (140) and a summary (240). */
const TIMELINE_CHARS = 400;

const TLS = {
  key: "",          // the project and period loaded (or loading); "" after a write
  shown: "",        // the key of the entries on screen
  ticket: 0,        // the latest page load; only it may land
  period: null,
  entries: [],
  capped: false,
  loading: false,
  error: null,
  writer: "",       // the writer filter, "" for everyone
  countsKey: "",    // the project and day the rail counts are for
  counts: {},       // periodArg -> rows in that period
  countsTicket: 0,  // the latest counts read; only it may land
  countsShown: "",  // the project and day of the counts on screen
  open: {},         // entry key -> { found, level, error } for an unfolded conversation
};

const timelineToday = () => TL.dayKey(new Date());

/** The query for a period's window under the project chip. */
function timelineQuery(period, extra) {
  const { since, until } = TL.periodWindow(period);
  const qs = new URLSearchParams({ since, until, ...extra });
  if (S.project) qs.set("project", S.project);
  return qs.toString();
}

/** Start whatever the route and chip now name and is not loaded yet. */
function timelineWant() {
  const today = timelineToday();
  const period = TL.parsePeriod(S.arg, today);
  const key = S.project + "|" + TL.periodArg(period);
  if (key !== TLS.key) loadTimeline(period, key);
  const countsKey = S.project + "|" + today;
  if (countsKey !== TLS.countsKey) loadTimelineCounts(today, countsKey);
  return period;
}

/** A memory was added, edited or deleted (stores.js calls this after every
 * write, whether it took or not): what is loaded may be out of date, so the
 * next render of the screen reads the page and the counts again. */
function timelineStale() {
  TLS.key = "";
  TLS.countsKey = "";
  if (S.view === "timeline") render();
}

/** Every row of a period, newest first, read a page at a time up to
 * TIMELINE_MAX_ROWS. Only the latest request lands, so a read started
 * before a write cannot land after the one started after it. */
async function loadTimeline(period, key) {
  const ticket = ++TLS.ticket;
  // The same page again (after a write) keeps its entries and what is
  // unfolded until the fresh rows land. Another day or project drops them
  // rather than show them under the new heading.
  const fresh = key === TLS.shown ? {} : { entries: [], capped: false, open: {} };
  Object.assign(TLS, { key, period, loading: true, error: null, ...fresh });
  queueMicrotask(render);
  const rows = [];
  let capped = false;
  try {
    for (let offset = 0; ; offset += TIMELINE_PAGE) {
      const page = await api("/memories?" + timelineQuery(period, { limit: String(TIMELINE_PAGE), offset: String(offset), content_max: String(TIMELINE_CHARS) }));
      if (ticket !== TLS.ticket) return;
      if (page.error) throw new Error(page.error);
      rows.push(...(page.memories || []));
      if (!page.has_more) break;
      if (rows.length >= TIMELINE_MAX_ROWS) { capped = true; break; }
    }
    const entries = TL.journalEntries(rows);
    const open = keepOpen(TLS.open, entries);
    Object.assign(TLS, { entries, open, capped, shown: key, loading: false });
    for (const e of entries) if (open[e.key]) readSlot(e, open[e.key]);
  } catch (e) {
    if (ticket !== TLS.ticket) return;
    Object.assign(TLS, { entries: [], capped: false, shown: "", open: {}, loading: false, error: "Could not load this day: " + e.message });
  }
  render();
}

/** The unfolded conversations still on the page, at the depth they were
 * read to, each to be read again: a write may have changed its rows. */
function keepOpen(open, entries) {
  const keys = new Set(entries.map(e => e.key));
  return Object.fromEntries(Object.keys(open).filter(k => keys.has(k)).map(k => [k, { found: null, level: open[k].level, error: null }]));
}

/** How many rows each rail period holds, one small read each. A failed
 * count is left out rather than shown as zero. A refresh of the same
 * project and day keeps the counts on screen until the new set lands whole;
 * another project or day hides them at once, so no count is shown under
 * the wrong chip. Only the latest set may land. */
async function loadTimelineCounts(today, countsKey) {
  const ticket = ++TLS.countsTicket;
  TLS.countsKey = countsKey;
  if (countsKey !== TLS.countsShown) Object.assign(TLS, { counts: {}, countsShown: "" });
  const counts = {};
  await Promise.all(TL.railPeriods(today).map(async p => {
    try {
      const page = await api("/memories?" + timelineQuery(p, { limit: "1" }));
      if (!page.error) counts[TL.periodArg(p)] = page.total;
    } catch (_) { /* the rail shows no count for it */ }
  }));
  if (ticket !== TLS.countsTicket) return;
  Object.assign(TLS, { counts, countsShown: countsKey });
  render();
}

/** Open or fold a conversation's ladder; opening reads its dialog. */
async function toggleTimelineEntry(entry) {
  if (TLS.open[entry.key]) { delete TLS.open[entry.key]; render(); return; }
  const slot = { found: null, level: undefined, error: null };
  TLS.open[entry.key] = slot; render();
  await readSlot(entry, slot);
}

/** Read an unfolded conversation's ladder into its slot. */
async function readSlot(entry, slot) {
  try { slot.found = await readLadder(entry.lead); } catch (e) { slot.error = "Could not load the conversation: " + e.message; slot.found = {}; }
  if (slot.level === undefined) slot.level = ladderStart(memoryLadder(entry.lead, slot.found));
  render();
}

/** Go a day (or a week) older (-1) or newer (+1). */
function stepTimeline(step) {
  const today = timelineToday();
  const next = TL.stepPeriod(TL.parsePeriod(S.arg, today), step, today);
  if (next) go("timeline", next.start === today && next.days === 1 ? "" : TL.periodArg(next));
}

// --- Views --------------------------------------------------------------------

/** The day rail: the last seven days and the week before, with counts. */
function timelineSide() {
  const today = timelineToday();
  const current = TL.parsePeriod(S.arg, today);
  return h("aside", { class: "side tl-days" },
    h("span", { class: "lbl", id: "tl-days" }, "Days"),
    h("nav", { "aria-labelledby": "tl-days" }, TL.railPeriods(today).map(p => {
      const n = TLS.counts[TL.periodArg(p)];
      const arg = p.start === today && p.days === 1 ? "" : TL.periodArg(p);
      return h("a", { class: "sidebtn", href: routeHash("timeline", arg), "aria-current": TL.samePeriod(p, current) ? "page" : null },
        TL.periodLabel(p, today), n !== undefined && h("span", { class: "n" }, n));
    })),
    h("label", { class: "tl-go" }, h("span", { class: "lbl" }, "Any day"),
      h("input", { type: "date", k: "tl-go", max: today, value: current.days === 1 ? current.start : "",
        onchange: e => { if (TL.isDay(e.target.value)) go("timeline", e.target.value === today ? "" : e.target.value); } })));
}

/** Writer chips: everyone, then each writer on this page with a count. */
function timelineWriters() {
  const writers = TL.writerCounts(TLS.entries);
  if (writers.length < 2 && !TLS.writer) return null;
  const chip = (writer, label, n) => h("button", { class: "pchip", type: "button", "aria-pressed": String(TLS.writer === writer),
    onclick: () => { TLS.writer = writer; render(); } }, label, n !== undefined && h("span", { class: "tl-n" }, " " + n));
  return h("div", { class: "chips tl-writers", role: "group", "aria-label": "Writer" },
    chip("", "Everyone"), writers.map(w => chip(w.writer, TL.writerLabel(w.writer), w.n)));
}

/** One entry: the hanging time, then kind, title, summary and who wrote it. */
function timelineEntry(e) {
  const slot = TLS.open[e.key];
  const conversation = e.kind === "conversation";
  const who = [TL.writerLabel(e.writer), e.surface, e.project].filter(Boolean).join(" · ");
  return h("article", { class: "tl-e" + (e.kind === "decision" ? " decision" : "") },
    h("time", { class: "tl-t", datetime: e.at }, TL.hangTime(e.at)),
    h("div", { class: "tl-b" },
      h("div", { class: "tl-k" }, e.kind, conversation && e.rows.length > 1 && h("span", { class: "meta" }, " · " + plural(e.rows.length, "row"))),
      h("h3", null, e.title),
      e.summary && h("p", { class: "tl-s" }, e.summary),
      h("div", { class: "row tl-who" },
        h("span", { class: "meta" }, who),
        conversation
          ? h("button", { type: "button", k: "tl-u-" + e.key, "aria-expanded": String(!!slot), onclick: () => toggleTimelineEntry(e) }, slot ? "Fold" : "Unfold")
          : h("a", { class: "btn", href: routeHash("item", e.lead.id), "aria-label": "Open " + e.title }, "Open")),
      slot && h("div", { class: "tl-ladder" },
        slot.error && note("err", slot.error),
        slot.found
          ? stretchText(memoryLadder(e.lead, slot.found), { level: slot.level, key: "tl-" + e.key, label: "Reading depth", onLevel: n => { slot.level = n; } })
          : h("div", { class: "meta", role: "status" }, spinner(), " Loading the conversation…"))));
}

function timelineView() {
  const today = timelineToday();
  const period = timelineWant();
  const older = TL.stepPeriod(period, -1, today), newer = TL.stepPeriod(period, 1, today);
  const shown = TL.byWriter(TLS.entries, TLS.writer);
  const unit = period.days === 7 ? "week" : "day";
  const heading = TL.periodLabel(period, today);
  const sub = period.days === 7
    ? TL.longDay(period.start, today) + " to " + TL.longDay(TL.addDays(period.start, 6), today)
    : TL.longDay(period.start, today);
  return h("div", { class: "tl" },
    h("div", { class: "head tl-head" },
      h("div", null, h("h2", null, heading), heading !== sub && h("div", { class: "meta tl-date" }, sub)),
      h("div", { class: "row" },
        h("button", { type: "button", onclick: () => stepTimeline(-1), "aria-keyshortcuts": "ArrowLeft", title: "Older (←)" }, "← Older " + unit),
        h("button", { type: "button", disabled: !newer, onclick: () => stepTimeline(1), "aria-keyshortcuts": "ArrowRight", title: "Newer (→)" }, "Newer " + unit + " →"))),
    timelineWriters(),
    TLS.error && note("err", TLS.error),
    TLS.loading && h("div", { class: "meta", role: "status" }, spinner(), " Loading…"),
    TLS.capped && note("warn", "Showing the newest " + TIMELINE_MAX_ROWS + " rows of this " + unit + "."),
    !TLS.loading && !TLS.error && shown.length === 0 && empty("Nothing saved",
      (S.project ? "Nothing in " + S.project + " " : "Nothing ") + "on this " + unit + (TLS.writer ? " by " + TL.writerLabel(TLS.writer) : "") + "."),
    period.days === 7
      ? TL.dayGroups(shown).map(g => h("section", { class: "tl-day" }, h("h3", { class: "tl-dh" }, TL.longDay(g.day, today)), g.entries.map(timelineEntry)))
      : h("div", { class: "tl-j" }, shown.map(timelineEntry)),
    older && h("p", { class: "hint" }, "← and → step a " + unit + " when nothing else has the keyboard."));
}

// ← and → step day to day, unless the keyboard is busy: typing, a modal or
// the palette, or a control that uses arrows itself (StretchText's picker).
window.addEventListener("keydown", e => {
  if (S.view !== "timeline" || S.modal || S.palette || S.keyAsk) return;
  if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
  if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
  const t = e.target;
  if (t && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName) || (t.closest && t.closest(".st")))) return;
  e.preventDefault();
  stepTimeline(e.key === "ArrowLeft" ? -1 : 1);
});
