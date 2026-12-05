// Dashboard: pure logic. No DOM, no fetch, no state: every function here takes
// values and returns values, so it is unit-tested under Node
// (tests/dashboard_js/logic.test.js) and the views stay rendering only.
"use strict";

/** Whether an RFC 3339 timestamp has passed. Unparseable reads as not past,
 * so a bad string shows as a plain reminder rather than a false alarm. */
function isPast(iso, now = Date.now()) {
  const t = Date.parse(iso);
  return !isNaN(t) && t <= now;
}

/** A UTC instant in the reader's own zone, short form. */
function formatWhen(iso) {
  const d = new Date(iso);
  if (isNaN(d.getTime())) return String(iso);
  return d.toLocaleString(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
}

/** A day for card footers: "Dec 5, 2026". */
function formatDay(iso) {
  const d = new Date(iso);
  return isNaN(d.getTime()) ? "" : d.toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric" });
}

/** An RFC 3339 instant as `<input type="datetime-local">` wants it: local
 * `YYYY-MM-DDTHH:MM`, no zone suffix. Empty for nothing or garbage. */
function toLocalInputValue(iso) {
  if (!iso) return "";
  const d = new Date(iso);
  if (isNaN(d.getTime())) return "";
  const p = n => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}T${p(d.getHours())}:${p(d.getMinutes())}`;
}

/** A local day (`YYYY-MM-DD`) as the instant of its local midnight, moved by
 * `plusDays`. A "To" day includes itself, so it sends the next midnight. */
function localMidnight(day, plusDays = 0) {
  const d = new Date(day + "T00:00");
  d.setDate(d.getDate() + plusDays);
  return d.toISOString();
}

/** The wiki's slug rule, as core derives it from a title. */
function slugifyTitle(title) {
  return (title || "").trim().toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "") || "untitled";
}

const WIKILINK_RE = /\[\[([^\[\]|]+?)(?:\|([^\[\]]+?))?\]\]/g;

/** One line of a wiki page: a heading (# to ###), a blank, or text whose
 * [[Target]] and [[Target|label]] spans become links by slug. Not a markdown
 * parser; the page renders as text otherwise. */
function parseWikiLine(line) {
  const heading = line.match(/^(#{1,3})\s+(.*)$/);
  if (heading) return { kind: "heading", level: heading[1].length, text: heading[2] };
  const parts = [];
  let last = 0;
  for (const m of line.matchAll(WIKILINK_RE)) {
    if (m.index > last) parts.push({ text: line.slice(last, m.index) });
    const target = m[1].trim();
    parts.push({ link: slugifyTitle(target), text: (m[2] || target).trim() });
    last = m.index + m[0].length;
  }
  if (last < line.length) parts.push({ text: line.slice(last) });
  return parts.length ? { kind: "text", parts } : { kind: "blank" };
}

/** A search snippet with [match] markers as parts to bold, never as HTML. */
function snippetParts(snippet) {
  return String(snippet).split(/(\[[^\[\]]*\])/).filter(Boolean)
    .map(s => (s.startsWith("[") && s.endsWith("]") ? { text: s.slice(1, -1), bold: true } : { text: s, bold: false }));
}

/** The time a compile watermark holds: `["<created_at>","<id>"]`, or a bare
 * timestamp as stored before ids were recorded. */
function watermarkTime(watermark) {
  try {
    const parsed = JSON.parse(watermark);
    if (Array.isArray(parsed)) return String(parsed[0]).slice(0, 19);
  } catch (_) { /* a bare timestamp */ }
  return (watermark || "").slice(0, 19);
}

/** Every claim a confirm writes: the proposal's own, then the stage and
 * status bundled with it when the project does not exist yet. */
function proposalClaims(p) {
  const claims = [[p.predicate, p.value]];
  if (p.with_stage) claims.push(["stage", p.with_stage]);
  if (p.with_status) claims.push(["status", p.with_status]);
  return claims;
}

/** "3m 07s" between two epoch-ms instants; an open run counts to now. */
function elapsed(fromMs, toMs, now = Date.now()) {
  const s = Math.max(0, Math.round(((toMs || now) - fromMs) / 1000));
  return Math.floor(s / 60) + "m " + String(s % 60).padStart(2, "0") + "s";
}

/** A server-run status always carries `running`; a failed request carries
 * only `error`. A finished run that failed has both and is still a status. */
const isRunStatus = s => !!s && typeof s.running === "boolean";

/** `n word` with an English plural. */
function plural(n, word, many = word + "s") {
  return n + " " + (n === 1 ? word : many);
}

/** Tags after typing `input`: lower-cased, commas dropped, no duplicates. */
function addTag(tags, input) {
  const t = String(input).trim().toLowerCase().replace(/,/g, "");
  return t && !tags.includes(t) ? [...tags, t] : tags;
}

/** Entities whose name or an alias contains `query`, case-insensitively. */
function filterEntities(entities, query) {
  const q = query.trim().toLowerCase();
  if (!q) return entities;
  return entities.filter(e => e.name.toLowerCase().includes(q) || (e.aliases || []).some(a => a.toLowerCase().includes(q)));
}

/** The `n` most-used tags of a `{tag: count}` map, most-used first. */
function topTags(counts, n) {
  return Object.entries(counts || {}).sort((a, b) => b[1] - a[1]).slice(0, n);
}

/** The query string for the memory list or search. */
function memoryQuery({ q = "", category = "", tags = [], source = "" } = {}) {
  const qs = new URLSearchParams();
  if (q.trim()) qs.set("q", q);
  if (category) qs.set("category", category);
  if (tags.length) qs.set("tags", tags.join(","));
  if (source) qs.set("source", source);
  qs.set("limit", "200");
  return qs.toString();
}

/** A long text cut to `n` characters with an ellipsis. */
const truncate = (s, n) => (s.length > n ? s.slice(0, n) + "…" : s);

/** What an import's reply says, in one line. */
function importSummary(r) {
  if (r.status === "ok") return "✓ Imported " + r.memories_created + " memories from " + r.file;
  if (r.status === "skipped") return "Skipped: " + r.reason + (r.file ? " (" + r.file + ")" : "");
  if (r.files_processed) return "✓ Processed " + r.files_processed + " files: " + r.total_memories_created + " memories created, " + r.skipped + " skipped";
  return JSON.stringify(r);
}

/** What a finished local-model wiki compile did, in one line. */
function compileSummary(report, status) {
  return (report.stopped ? "Stopped: " + report.stopped + ". " : "✓ ") +
    "Compiled " + plural(report.batches, "batch", "batches") + ", " + plural(report.sources_integrated, "source") +
    (report.pages_written.length ? " into " + Array.from(new Set(report.pages_written)).join(", ") : "") +
    " in " + elapsed(status.started_ms, status.finished_ms) + ". " + report.pending + " still pending.";
}

/** What a finished research distill (or its preview) did, in one line. */
function distillSummary(r, status) {
  const titles = r.distilled.map(d => d.title || d.artifact_id).join(", ");
  if (r.dry_run) return "Preview: would distil " + plural(r.distilled.length, "page") + " of " + r.pending + " pending" + (r.distilled.length ? ": " + titles : "") + ".";
  const written = r.distilled.reduce((n, d) => n + d.memories.length, 0);
  return (r.failed.length ? "" : "✓ ") + "Distilled " + plural(r.distilled.length, "page") + " into " + plural(written, "memory", "memories") +
    " in " + elapsed(status.started_ms, status.finished_ms) + "." +
    (r.failed.length ? " " + plural(r.failed.length, "page") + " failed and stay pending: " + r.failed.map(f => f.reason).join("; ") + "." : "") +
    " " + (r.pending - r.distilled.length) + " still pending.";
}

/** Points for the trend line: values scaled into a `w`×`h` box, oldest left. */
function trendPoints(values, w, h) {
  const max = Math.max(...values, 1);
  const min = Math.min(0, ...values);
  const range = max - min || 1;
  const step = values.length > 1 ? w / (values.length - 1) : 0;
  return values.map((v, i) => [values.length > 1 ? i * step : w / 2, h - ((v - min) / range) * h]);
}

if (typeof module !== "undefined") {
  module.exports = {
    isPast, formatWhen, formatDay, toLocalInputValue, localMidnight, slugifyTitle, parseWikiLine, snippetParts,
    watermarkTime, proposalClaims, elapsed, isRunStatus, plural, addTag, filterEntities, topTags, memoryQuery,
    truncate, importSummary, compileSummary, distillSummary, trendPoints,
  };
}
