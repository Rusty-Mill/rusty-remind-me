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

// --- The reading ladder (#1688) ---------------------------------------------
// Title, Summary, Facts, Original for one memory, from what the dashboard can
// already read: the memory, the dialog its capture keeps and that dialog's
// summary. Rungs in the shape stretchtext.js takes; no DOM here.

const LADDER = ["Title", "Summary", "Facts", "Original"];

/** What a memory is on the ladder: a capture's `summary` or `dialog` row, a
 * `fact` decomposed from a capture, an `artifact` memory distilled from a
 * clipped page, or a plain `memory` written directly. */
function memoryKind(m) {
  const md = (m && m.metadata) || {};
  if (md.source_artifact) return "artifact";
  if (m.capture_id && md.type === "summary") return "summary";
  if (m.capture_id) return "dialog";
  if (m.source_capture_id || md.source_capture_id) return "fact";
  return "memory";
}

/** The capture whose dialog is this memory's original, if any. */
function captureOf(m) {
  const md = (m && m.metadata) || {};
  if (md.source_artifact) return "";
  return m.capture_id || m.source_capture_id || md.source_capture_id || "";
}

/** The first line of `text`, cut to `n` characters. */
function firstLine(text, n = 120) {
  const line = String(text || "").trim().split(/\r?\n/)[0] || "";
  return truncate(line, n);
}

/**
 * The four rungs for memory `m`. `found` holds what the reader fetched:
 * `dialog`, the capture's dialog (`GET /api/dialogs/{capture}`; null when
 * there is none to see) and `summary`, the capture's summary memory when `m`
 * is not itself the summary (null when there is none). A rung with nothing
 * says why, in `missing`.
 */
function memoryLadder(m, found = {}) {
  const md = m.metadata || {};
  const kind = memoryKind(m);
  const dialog = found.dialog || null;
  const summaryMem = kind === "summary" ? m : (found.summary || null);
  const artifact = md.source_artifact || null;
  const distillRole = md.distill && md.distill.role;
  const capture = captureOf(m);

  const title = md.title || (dialog && dialog.title) || (summaryMem && summaryMem.metadata && summaryMem.metadata.title) || firstLine(m.content);

  let summary;
  if (summaryMem) summary = { text: summaryMem.content };
  else if (kind === "artifact" && distillRole === "summary") summary = { text: m.content };
  else if (kind === "artifact") summary = { missing: "this fact's page summary is not linked from here yet." };
  else if (kind === "memory") summary = { missing: "written directly, so there is no summary above it." };
  else summary = { missing: "no summary has been written for this capture yet." };

  let facts;
  if (kind === "fact" || kind === "memory" || (kind === "artifact" && distillRole !== "summary")) facts = { list: [m.content] };
  else facts = { missing: "the facts drawn from this " + (kind === "artifact" ? "page" : "capture") + " cannot be listed here yet." };

  let original;
  if (artifact) original = { missing: "the clipped page is kept in " + artifact.store + " as " + artifact.id + "; the dashboard cannot open it yet." };
  else if (!capture) original = { missing: "written directly, not captured, so there is no original." };
  else if (dialog && (dialog.parts || []).length) original = { verbatim: dialog.parts.map(p => p.content).join("\n\n") };
  else original = { missing: "no dialog is kept for capture " + capture + "." };

  return [{ text: title }, summary, facts, original].map((rung, i) => ({ label: LADDER[i], ...rung }));
}

/** The rung a reader opens at: Summary when there is one, else Facts. */
function ladderStart(rungs) {
  const has = r => Boolean(r.text || r.verbatim || (r.list && r.list.length));
  return has(rungs[1]) ? 1 : 2;
}

// --- The shell: views, routes, project chips, the command palette ----------

/** The rail's views in order, with the words a voice or a palette user may
 * say for each. `quiet` sits apart at the end. */
const NAV = [
  { id: "today", label: "Today", words: ["home", "daily", "reminders", "due"] },
  { id: "search", label: "Search", words: ["find", "browse", "memories"] },
  { id: "explore", label: "Explore", words: ["entities", "graph", "map"] },
  { id: "timeline", label: "Timeline", words: ["journal", "history", "days"] },
  { id: "decisions", label: "Decisions", words: ["decided", "choices"] },
  { id: "questions", label: "Questions", words: ["asked", "open questions", "blocking"] },
  { id: "wiki", label: "Wiki", words: ["pages", "notes", "compile"] },
  // Route id stays `sources` so `#sources-<capture id>` links keep working (#1715).
  { id: "sources", label: "Dialogs", words: ["sources", "captures", "conversations", "transcripts"] },
  { id: "admin", label: "Admin", words: ["settings"], quiet: true },
];

/** Admin's pages: `#admin-<id>`. The first is the default. */
const ADMIN_PAGES = [
  { id: "server", label: "Server", words: ["status", "backup", "export", "reindex", "prune", "maintenance"] },
  { id: "stats", label: "Stats", words: ["statistics", "vitality", "digest", "health"] },
  { id: "wiki", label: "Wiki upkeep", words: ["brief", "watermark", "integrated", "compile"] },
  { id: "projects", label: "Projects", words: ["proposals", "stages"] },
  { id: "searches", label: "Saved searches", words: ["watch", "watches"] },
  { id: "key", label: "Keys and clients", words: ["key", "token", "login", "clients", "revoke", "oauth"] },
];

/** `#item-<id>` opens one memory; it has no rail entry. */
const ROUTE_VIEWS = [...NAV.map(n => n.id), "item"];
const DEFAULT_VIEW = "today";

/** A location hash as `{view, arg}`: `#wiki-some-page` is the wiki at
 * `some-page`. Anything unknown is the default view, so a stale link lands
 * somewhere rather than nowhere. */
function parseRoute(hash) {
  let raw = String(hash || "").replace(/^#/, "");
  try { raw = decodeURIComponent(raw); } catch (_) { /* keep it as typed */ }
  for (const view of ROUTE_VIEWS) {
    if (raw === view) return { view, arg: "" };
    if (raw.startsWith(view + "-") && raw.length > view.length + 1) return { view, arg: raw.slice(view.length + 1) };
  }
  return { view: DEFAULT_VIEW, arg: "" };
}

/** The hash for a view and its optional argument; inverse of parseRoute. */
function routeHash(view, arg = "") {
  return "#" + view + (arg ? "-" + encodeURIComponent(arg) : "");
}

/** The chip row: active project names from GET /api/projects' `by_stage`,
 * deduplicated and sorted. */
function activeProjects(byStage) {
  const names = Object.values(byStage || {}).flat()
    .filter(p => p && p.name && p.status === "active").map(p => p.name);
  return Array.from(new Set(names)).sort((a, b) => a.localeCompare(b));
}

const MEMORY_ID_RE = /^mem_[0-9a-f]{6,}$/i;

/** The palette's entries for `query`, best first, at most `max`.
 * `projects`: names; `pages`: wiki `{slug, title}`. A memory id opens that
 * memory; any other text also offers a memory search. An entry is
 * `{kind, label, view, arg}` (kind `project` carries `project` instead). */
function paletteItems(query, { projects = [], pages = [] } = {}, max = 10) {
  const q = String(query || "").trim().toLowerCase();
  const views = [
    ...NAV.map(n => ({ kind: "view", label: n.label, words: n.words, view: n.id, arg: "" })),
    ...ADMIN_PAGES.map(p => ({ kind: "view", label: "Admin: " + p.label, words: p.words, view: "admin", arg: p.id })),
  ];
  const all = [
    ...views,
    ...projects.map(name => ({ kind: "project", label: "Project: " + name, words: [], project: name })),
    { kind: "project", label: "All projects", words: ["everything"], project: "" },
    ...pages.map(p => ({ kind: "wiki", label: "Wiki: " + p.title, words: [p.slug], view: "wiki", arg: p.slug })),
  ];
  if (!q) return all.filter(it => it.kind !== "wiki").slice(0, max).map(strip);
  const head = [];
  if (MEMORY_ID_RE.test(q)) head.push({ kind: "memory", label: "Open memory " + query.trim(), view: "item", arg: query.trim() });
  const ranked = all.map(it => ({ it, rank: matchRank(it, q) })).filter(x => x.rank < 3)
    .sort((a, b) => a.rank - b.rank).map(x => strip(x.it));
  const tail = [{ kind: "search", label: "Search memories for \u201c" + query.trim() + "\u201d", view: "search", arg: "", query: query.trim() }];
  return [...head, ...ranked].slice(0, max - 1).concat(tail);
}

/** 0: the label starts with the query, 1: every query word starts a word of
 * the label or an alias, 2: the label contains it, 3: no match. */
function matchRank(item, q) {
  const label = item.label.toLowerCase();
  const bare = label.replace(/^[^:]+:\s*/, "");
  if (label.startsWith(q) || bare.startsWith(q)) return 0;
  const words = [...label.split(/[^a-z0-9_]+/), ...item.words.map(w => w.toLowerCase())].filter(Boolean);
  if (q.split(/\s+/).every(t => words.some(w => w.startsWith(t)))) return 1;
  return label.includes(q) ? 2 : 3;
}

const strip = ({ words, ...rest }) => rest;

// --- Wiki compile (#1693) ---------------------------------------------------

/** The Wiki screen's one compile line, from the pending count and the
 * local-model run's status (`GET /api/wiki/compile/auto`; null until read).
 * `pending` says what waits, `busy` whether a run is going, `last` what the
 * last finished run did, if anything. */
function compileLine(pending, run, now = Date.now()) {
  const n = Number(pending) || 0;
  const line = {
    pending: n ? plural(n, "memory", "memories") + " pending" : "Every memory is in the wiki",
    busy: !!(run && run.running),
    last: null,
  };
  if (!run) return line;
  if (run.running) {
    line.last = { tone: "info", text: "Compiling with the local model: " + plural(run.max_batches || 1, "batch", "batches") + " asked, running " + elapsed(run.started_ms, 0, now) + "." };
  } else if (run.error) {
    line.last = { tone: "err", text: "The last run could not compile: " + run.error };
  } else if (run.report) {
    line.last = { tone: run.report.stopped ? "warn" : "ok", text: compileSummary(run.report, run) };
  }
  return line;
}

// --- Admin actions without an HTTP route (#1693) ----------------------------

/** The admin verbs the dashboard cannot run: each is an MCP admin tool with
 * no HTTP route, run through `rusty-remind-me admin <verb>` on the server.
 * `args` is an example argument object; `{}` means none. */
/** Admin's maintenance buttons: each runs POST /api/admin/{verb} (#1696).
 * `confirm` (the confirm's text) marks one that deletes or takes long. */
const ADMIN_ACTIONS = [
  { verb: "backup", label: "Back up now", text: "A WAL-safe online backup beside the database. Older ones past the retention count are pruned.", args: {} },
  { verb: "reindex", label: "Reindex embeddings", text: "Embeds every memory that has no vector yet; existing ones are kept.", args: {},
    confirm: "Embed every memory that has no vector yet? The server answers nothing else until it finishes, which can take minutes." },
  { verb: "archive-prune", label: "Check transcript archives", text: "A dry run: what the archive retention limits would remove. Memories are untouched.", args: { dry_run: true } },
  { verb: "archive-prune", label: "Prune transcript archives", text: "Removes archived transcripts past the retention limits, oldest first. Memories are untouched.", args: { dry_run: false },
    confirm: "Permanently delete the archived transcripts past the retention limits? Memories are untouched. This cannot be undone." },
];

/** The host command that issues the admin key the Admin buttons need. */
const ADMIN_KEY_ARGS = { action: "issue", name: "dashboard-admin", scope: "admin" };

/** Bytes as a short size. */
function byteSize(n) {
  const b = Number(n) || 0;
  if (b < 1024) return b + " B";
  if (b < 1048576) return (b / 1024).toFixed(1) + " KB";
  return (b / 1048576).toFixed(1) + " MB";
}

/** One sentence for what an admin verb did, from its `result`. */
function adminSummary(verb, r) {
  r = r || {};
  if (verb === "backup") return "Backed up to " + r.path + ". " + plural(r.total_backups || 0, "backup") + " kept, " + (r.pruned || 0) + " pruned.";
  if (verb === "reindex") return r.degraded ? "No embedder is configured or reachable; nothing was embedded."
    : plural(r.embedded || 0, "memory", "memories") + " embedded of " + (r.missing || 0) + " missing (" + plural(r.chunks_created || 0, "chunk") + ").";
  if (verb === "archive-prune") {
    if (!r.limits_configured) return "No archive retention limit is configured, so nothing can be pruned.";
    const n = (r.removed_for_age || 0) + (r.removed_for_size || 0);
    return (r.dry_run ? "Would remove " : "Removed ") + plural(n, "archive") + " of " + r.examined + ", " + byteSize(r.bytes_reclaimed) +
      (r.dry_run ? " to reclaim; " : " reclaimed; ") + byteSize(r.bytes_remaining) + " kept.";
  }
  if (verb === "revoke-clients" && r.status === "revoked") return "Revoked " + (r.client_name || r.client_id) + " and " + plural((r.access_tokens || 0) + (r.refresh_tokens || 0), "token") + ".";
  return "Done.";
}

/** One argument for a POSIX shell, single-quoted where it needs it. */
function shellQuote(s) {
  const t = String(s);
  return /^[A-Za-z0-9_\-.\/:=@]+$/.test(t) ? t : "'" + t.replace(/'/g, "'\\''") + "'";
}

/** The command that runs an admin verb on the server. */
function adminCommand(verb, args = {}) {
  const json = Object.keys(args || {}).length ? " " + shellQuote(JSON.stringify(args)) : "";
  return "rusty-remind-me admin " + shellQuote(verb) + json;
}

/** The download name for an export taken at `now`. */
function exportFileName(format, now = new Date()) {
  const ext = format === "jsonl" ? "jsonl" : "json";
  return "remind-me-export-" + now.toISOString().slice(0, 10) + "." + ext;
}

if (typeof module !== "undefined") {
  module.exports = {
    isPast, formatWhen, formatDay, toLocalInputValue, localMidnight, slugifyTitle, parseWikiLine, snippetParts,
    watermarkTime, proposalClaims, elapsed, isRunStatus, plural, addTag, filterEntities, topTags,
    truncate, importSummary, compileSummary, distillSummary, trendPoints,
    memoryKind, captureOf, firstLine, memoryLadder, ladderStart,
    NAV, ADMIN_PAGES, DEFAULT_VIEW, parseRoute, routeHash, activeProjects, paletteItems,
    compileLine, ADMIN_ACTIONS, ADMIN_KEY_ARGS, byteSize, adminSummary, shellQuote, adminCommand, exportFileName,
  };
}
