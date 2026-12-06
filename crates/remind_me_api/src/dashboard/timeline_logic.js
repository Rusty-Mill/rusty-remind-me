// Dashboard: the Timeline's pure logic (#1690). No DOM, no fetch, no state,
// like logic.js, and unit-tested under Node (tests/dashboard_js/
// timeline.test.js). Uses memoryKind and captureOf from logic.js, which loads
// first.
//
// A period is what one Timeline page shows: `{ start, days }`, `start` a local
// day `YYYY-MM-DD` and `days` 1 (one day) or 7 (a week). Its route argument
// is the day, with "+7" for a week: `#timeline-2026-12-04`,
// `#timeline-2026-11-24+7`. No argument is today.
"use strict";

const TL = (() => {
  const L = typeof module !== "undefined" ? require("./logic.js") : { memoryKind, captureOf, truncate };
  const WEEKDAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
  const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
  const DAY_RE = /^(\d{4})-(\d{2})-(\d{2})$/;

  const pad = n => String(n).padStart(2, "0");

  /** The local day of a Date (or an instant), `YYYY-MM-DD`. */
  function dayKey(date) {
    const d = new Date(date);
    return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
  }

  /** The local Date of a `YYYY-MM-DD` day, at midnight, moved by `plus` days. */
  function dayDate(day, plus = 0) {
    const [, y, m, d] = DAY_RE.exec(day);
    return new Date(Number(y), Number(m) - 1, Number(d) + plus);
  }

  const addDays = (day, plus) => dayKey(dayDate(day, plus));

  /** Whether `day` names a real calendar day (not 2026-02-30). */
  function isDay(day) {
    return DAY_RE.test(day) && dayKey(dayDate(day)) === day;
  }

  /** The period a route argument names, or today's when it names none or
   * garbage. A day after today reads as today: there is nothing there yet. */
  function parsePeriod(arg, today) {
    const [day, span] = String(arg || "").split("+");
    const days = span === "7" ? 7 : 1;
    if (!isDay(day) || day > today) return { start: today, days: 1 };
    return { start: day, days };
  }

  /** The route argument for a period; inverse of parsePeriod. */
  const periodArg = p => p.start + (p.days === 7 ? "+7" : "");

  /** The `since`/`until` instants of a period: local midnights, until
   * exclusive, as GET /api/memories takes them. */
  function periodWindow(p) {
    return { since: dayDate(p.start).toISOString(), until: dayDate(p.start, p.days).toISOString() };
  }

  /** "Wednesday 3 December", with the year when it is not `today`'s. */
  function longDay(day, today) {
    const d = dayDate(day);
    const year = day.slice(0, 4) === today.slice(0, 4) ? "" : " " + d.getFullYear();
    return `${WEEKDAYS[d.getDay()]} ${d.getDate()} ${MONTHS[d.getMonth()]}${year}`;
  }

  /** What a period is called: Today, Yesterday, a weekday within the week,
   * Last week for the seven days before that, else its date. */
  function periodLabel(p, today) {
    if (p.days === 7) {
      if (p.start === addDays(today, -13)) return "Last week";
      return "Week of " + longDay(p.start, today);
    }
    const ago = Math.round((dayDate(today) - dayDate(p.start)) / 864e5);
    if (ago === 0) return "Today";
    if (ago === 1) return "Yesterday";
    if (ago > 1 && ago < 7) return WEEKDAYS[dayDate(p.start).getDay()];
    return longDay(p.start, today);
  }

  /** The day rail: the last seven days one by one, then the week before. */
  function railPeriods(today) {
    const days = [0, 1, 2, 3, 4, 5, 6].map(ago => ({ start: addDays(today, -ago), days: 1 }));
    return [...days, { start: addDays(today, -13), days: 7 }];
  }

  /** The period `step` pages away (a day, or a week for a week), or null
   * past today. */
  function stepPeriod(p, step, today) {
    const start = addDays(p.start, step * p.days);
    return start > today ? null : { start, days: p.days };
  }

  const samePeriod = (a, b) => !!a && !!b && a.start === b.start && a.days === b.days;

  /** The time that hangs in the margin: local 24-hour `HH:MM`. */
  function hangTime(iso) {
    const d = new Date(iso);
    return isNaN(d.getTime()) ? "--:--" : `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  }

  /** Who wrote it, as the writer filter names it: `human` reads as "You", a
   * model as its id, the rest as stored. */
  function writerLabel(writtenBy) {
    const w = String(writtenBy || "unknown");
    if (w === "human") return "You";
    if (w.startsWith("model:")) return w.slice(6) || "a model";
    if (w.startsWith("importer:")) return "import: " + w.slice(9);
    return w;
  }

  /** One entry's title and summary from its head memory: a capture's title,
   * else the first line, with the rest as the summary. */
  function headline(m) {
    const md = m.metadata || {};
    const lines = String(m.content || "").trim().split(/\r?\n/);
    const title = md.title || lines[0] || "(empty)";
    const rest = md.title ? lines.join(" ") : lines.slice(1).join(" ");
    return { title: L.truncate(title, 140), summary: L.truncate(rest.trim(), 240) };
  }

  /** The row a conversation's entry is led by: its summary, else a dialog
   * row, else the first of them. */
  function leadOf(rows) {
    return rows.find(m => L.memoryKind(m) === "summary") || rows.find(m => L.memoryKind(m) === "dialog") || rows[0];
  }

  /**
   * The journal: `memories` (newest first, as the list gives them) as
   * entries. Rows of one captured conversation (its summary, its dialog
   * parts and the facts drawn from it) collapse into one `conversation`
   * entry at its newest row's place; every other row is its own entry.
   * Each entry: { key, at, kind, title, summary, writer, surface, project,
   * lead, rows, capture }.
   */
  function journalEntries(memories) {
    const byCapture = new Map();
    const order = [];
    for (const m of memories) {
      const capture = L.captureOf(m);
      if (!capture) { order.push({ rows: [m], capture: "" }); continue; }
      if (!byCapture.has(capture)) { const group = { rows: [], capture }; byCapture.set(capture, group); order.push(group); }
      byCapture.get(capture).rows.push(m);
    }
    return order.map(({ rows, capture }) => {
      const lead = capture ? leadOf(rows) : rows[0];
      const { title, summary } = headline(lead);
      return {
        key: capture ? "c:" + capture : "m:" + lead.id,
        at: rows[0].created_at,
        kind: capture ? "conversation" : (lead.memory_type || lead.category || "memory"),
        title, summary,
        writer: lead.written_by || "unknown",
        surface: [lead.client, lead.source].find(v => v && v !== "unknown") || "",
        project: lead.project || "",
        lead, rows, capture,
      };
    });
  }

  /** Writers in `entries` with how many entries each wrote, most first. */
  function writerCounts(entries) {
    const counts = new Map();
    for (const e of entries) counts.set(e.writer, (counts.get(e.writer) || 0) + 1);
    return [...counts].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).map(([writer, n]) => ({ writer, n }));
  }

  /** `entries` by one writer; "" keeps all. */
  const byWriter = (entries, writer) => (writer ? entries.filter(e => e.writer === writer) : entries);

  /** `entries` under a heading per local day, newest day first. */
  function dayGroups(entries) {
    const groups = [];
    for (const e of entries) {
      const day = dayKey(e.at);
      const last = groups[groups.length - 1];
      if (last && last.day === day) last.entries.push(e);
      else groups.push({ day, entries: [e] });
    }
    return groups;
  }

  return {
    dayKey, addDays, isDay, parsePeriod, periodArg, periodWindow, periodLabel, longDay, railPeriods,
    stepPeriod, samePeriod, hangTime, writerLabel, headline, journalEntries, writerCounts,
    byWriter, dayGroups,
  };
})();

if (typeof module !== "undefined") module.exports = TL;
