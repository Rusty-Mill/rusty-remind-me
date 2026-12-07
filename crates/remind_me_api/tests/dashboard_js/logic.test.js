// Unit tests for the dashboard's pure logic (src/dashboard/logic.js).
// Run: node --test crates/remind_me_api/tests/dashboard_js/logic.test.js
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const L = require("../../src/dashboard/logic.js");

test("isPast: past, future and garbage", () => {
  const now = Date.parse("2026-12-05T12:00:00Z");
  assert.equal(L.isPast("2026-12-05T11:59:59Z", now), true);
  assert.equal(L.isPast("2026-12-05T12:00:00Z", now), true);
  assert.equal(L.isPast("2026-12-05T12:00:01Z", now), false);
  assert.equal(L.isPast("not a time", now), false);
});

test("toLocalInputValue round-trips through the local zone", () => {
  const iso = new Date(2026, 11, 5, 9, 7).toISOString();
  assert.equal(L.toLocalInputValue(iso), "2026-12-05T09:07");
  assert.equal(L.toLocalInputValue(""), "");
  assert.equal(L.toLocalInputValue("nope"), "");
});

test("localMidnight: From is its own midnight, To is the next one", () => {
  assert.equal(L.localMidnight("2026-12-05"), new Date(2026, 11, 5).toISOString());
  assert.equal(L.localMidnight("2026-12-31", 1), new Date(2027, 0, 1).toISOString());
});

test("slugifyTitle matches core's rule", () => {
  assert.equal(L.slugifyTitle("  VLAN Setup: Part 2! "), "vlan-setup-part-2");
  assert.equal(L.slugifyTitle("!!!"), "untitled");
  assert.equal(L.slugifyTitle(null), "untitled");
});

test("parseWikiLine: headings, blanks, links with and without labels", () => {
  assert.deepEqual(L.parseWikiLine("## Two"), { kind: "heading", level: 2, text: "Two" });
  assert.deepEqual(L.parseWikiLine("#### four is text"), { kind: "text", parts: [{ text: "#### four is text" }] });
  assert.deepEqual(L.parseWikiLine(""), { kind: "blank" });
  assert.deepEqual(L.parseWikiLine("See [[VLAN Setup]] and [[Home Lab|the lab]]."), {
    kind: "text",
    parts: [
      { text: "See " }, { link: "vlan-setup", text: "VLAN Setup" },
      { text: " and " }, { link: "home-lab", text: "the lab" }, { text: "." },
    ],
  });
});

test("snippetParts bolds [matches] and never yields markup", () => {
  assert.deepEqual(L.snippetParts("a [b] <i>c</i>"), [
    { text: "a ", bold: false }, { text: "b", bold: true }, { text: " <i>c</i>", bold: false },
  ]);
});

test("watermarkTime reads both watermark shapes", () => {
  assert.equal(L.watermarkTime('["2026-11-06T12:30:00.123Z","mem_1"]'), "2026-11-06T12:30:00");
  assert.equal(L.watermarkTime("2026-11-06T12:30:00+00:00"), "2026-11-06T12:30:00");
  assert.equal(L.watermarkTime(null), "");
});

test("proposalClaims lists bundled stage and status after the anchor", () => {
  assert.deepEqual(L.proposalClaims({ predicate: "path", value: "/x" }), [["path", "/x"]]);
  assert.deepEqual(L.proposalClaims({ predicate: "path", value: "/x", with_stage: "built", with_status: "active" }),
    [["path", "/x"], ["stage", "built"], ["status", "active"]]);
});

test("elapsed counts to now while open, never negative", () => {
  assert.equal(L.elapsed(0, 187000), "3m 07s");
  assert.equal(L.elapsed(1000, null, 61000), "1m 00s");
  assert.equal(L.elapsed(5000, 1000), "0m 00s");
});

test("isRunStatus: a failed request is not a status, a failed run is", () => {
  assert.equal(L.isRunStatus({ running: false, error: "boom" }), true);
  assert.equal(L.isRunStatus({ error: "Unauthorized" }), false);
  assert.equal(L.isRunStatus(null), false);
});

test("addTag normalises and refuses duplicates and blanks", () => {
  assert.deepEqual(L.addTag(["a"], " B,"), ["a", "b"]);
  assert.deepEqual(L.addTag(["a"], "A"), ["a"]);
  assert.deepEqual(L.addTag(["a"], "  "), ["a"]);
});

test("filterEntities matches names and aliases", () => {
  const list = [{ name: "Nano", aliases: ["baileyrd"] }, { name: "rusty_tick" }];
  assert.deepEqual(L.filterEntities(list, "BAILEY"), [list[0]]);
  assert.deepEqual(L.filterEntities(list, "tick"), [list[1]]);
  assert.equal(L.filterEntities(list, "  ").length, 2);
});

test("topTags sorts by count and caps", () => {
  assert.deepEqual(L.topTags({ a: 1, b: 3, c: 2 }, 2), [["b", 3], ["c", 2]]);
  assert.deepEqual(L.topTags(undefined, 5), []);
});

test("import, compile and distill summaries", () => {
  assert.equal(L.importSummary({ status: "ok", memories_created: 3, file: "a.json" }), "✓ Imported 3 memories from a.json");
  assert.equal(L.importSummary({ status: "skipped", reason: "empty" }), "Skipped: empty");
  assert.match(L.importSummary({ files_processed: 2, total_memories_created: 5, skipped: 1 }), /Processed 2 files: 5 memories created, 1 skipped/);
  const st = { started_ms: 0, finished_ms: 61000 };
  assert.equal(L.compileSummary({ batches: 1, sources_integrated: 2, pages_written: ["a", "a", "b"], pending: 4 }, st),
    "✓ Compiled 1 batch, 2 sources into a, b in 1m 01s. 4 still pending.");
  assert.match(L.compileSummary({ stopped: "lossy rewrite", batches: 2, sources_integrated: 1, pages_written: [], pending: 9 }, st), /^Stopped: lossy rewrite\. Compiled 2 batches/);
  assert.equal(L.distillSummary({ dry_run: true, distilled: [{ title: "T" }], failed: [], pending: 3 }, st), "Preview: would distil 1 page of 3 pending: T.");
  assert.equal(L.distillSummary({ distilled: [{ memories: [1, 2] }], failed: [{ reason: "timeout" }], pending: 2 }, st),
    "Distilled 1 page into 2 memories in 1m 01s. 1 page failed and stay pending: timeout. 1 still pending.");
});

test("trendPoints scales into the box with zero at the bottom", () => {
  assert.deepEqual(L.trendPoints([0, 10], 300, 100), [[0, 100], [300, 0]]);
  assert.deepEqual(L.trendPoints([5], 300, 100), [[150, 0]]);
});

test("truncate and plural", () => {
  assert.equal(L.truncate("abcdef", 3), "abc…");
  assert.equal(L.truncate("abc", 3), "abc");
  assert.equal(L.plural(1, "memory", "memories"), "1 memory");
  assert.equal(L.plural(2, "page"), "2 pages");
});

// --- The reading ladder (#1688) ----------------------------------------------

const dialog = { capture_id: "cap1", title: "SQLite store", summary: { id: "mem_s" },
  parts: [{ content: "Nano: which one?" }, { content: "Claude: SQLite." }] };
const summaryMem = { id: "mem_s", content: "Chose SQLite over the engine.", capture_id: "cap1", metadata: { type: "summary", title: "SQLite store" } };
const fill = rungs => rungs.map(r => (r.text || r.verbatim || (r.list && r.list.length) ? "y" : "-")).join("");

test("memoryKind and captureOf tell the rungs apart", () => {
  assert.equal(L.memoryKind(summaryMem), "summary");
  assert.equal(L.memoryKind({ capture_id: "c", metadata: { type: "dialog" } }), "dialog");
  assert.equal(L.memoryKind({ source_capture_id: "c" }), "fact");
  assert.equal(L.memoryKind({ metadata: { source_capture_id: "c" } }), "fact");
  assert.equal(L.memoryKind({ metadata: { source_artifact: { store: "s", id: "a" } }, capture_id: "c" }), "artifact");
  assert.equal(L.memoryKind({ content: "x" }), "memory");
  assert.equal(L.captureOf({ source_capture_id: "c" }), "c");
  assert.equal(L.captureOf({ metadata: { source_artifact: { store: "s" } }, capture_id: "c" }), "");
});

test("a capture's summary fills all four rungs", () => {
  const rungs = L.memoryLadder(summaryMem, { dialog });
  assert.deepEqual(rungs.map(r => r.label), ["Title", "Summary", "Facts", "Original"]);
  assert.equal(rungs[0].text, "SQLite store");
  assert.equal(rungs[1].text, "Chose SQLite over the engine.");
  assert.equal(rungs[3].verbatim, "Nano: which one?\n\nClaude: SQLite.");
  // Facts drawn from a capture have no listing route yet (#764's approved set).
  assert.match(rungs[2].missing, /cannot be listed/);
  assert.equal(L.ladderStart(rungs), 1);
});

test("a fact reads its capture's summary and dialog", () => {
  const fact = { id: "mem_f", content: "SQLite is the store backend.", source_capture_id: "cap1", metadata: {} };
  const rungs = L.memoryLadder(fact, { dialog, summary: summaryMem });
  assert.equal(fill(rungs), "yyyy");
  assert.equal(rungs[0].text, "SQLite store");
  assert.deepEqual(rungs[2].list, ["SQLite is the store backend."]);
});

test("a missing summary and no kept dialog are said plainly", () => {
  const fact = { id: "mem_f", content: "A fact.", source_capture_id: "gone", metadata: {} };
  const rungs = L.memoryLadder(fact, { dialog: null, summary: null });
  assert.equal(fill(rungs), "y-y-");
  assert.match(rungs[1].missing, /no summary/);
  assert.match(rungs[3].missing, /no dialog is kept for capture gone/);
  assert.equal(L.ladderStart(rungs), 2);
});

test("a clipped artifact has no reachable original", () => {
  const link = { store: "artifacts", id: "art_9", hash: "h" };
  const summary = L.memoryLadder({ id: "m", content: "Page: about MBSE.", metadata: { source_artifact: link, distill: { role: "summary" } } });
  assert.equal(fill(summary), "yy--");
  assert.match(summary[3].missing, /kept in artifacts as art_9/);
  const fact = L.memoryLadder({ id: "m2", content: "SysML v2 is textual.", metadata: { source_artifact: link, distill: { role: "fact" } } });
  assert.equal(fill(fact), "y-y-");
});

test("a memory written directly is its own fact", () => {
  const rungs = L.memoryLadder({ id: "m", content: "Line one\nline two", metadata: {} });
  assert.equal(rungs[0].text, "Line one");
  assert.deepEqual(rungs[2].list, ["Line one\nline two"]);
  assert.match(rungs[3].missing, /not captured/);
});

test("the StretchText file stands alone", () => {
  // Loads without a DOM and declares nothing but its own export.
  const mod = require("../../src/dashboard/stretchtext.js");
  assert.deepEqual(Object.keys(mod), ["stretchText"]);
  assert.throws(() => mod.stretchText([{ label: "x" }]), /needs a document/);
  assert.throws(() => mod.stretchText([]), /at least one rung/);
});

test("parseRoute: views, arguments with dashes, encoded text and garbage", () => {
  assert.deepEqual(L.parseRoute("#search"), { view: "search", arg: "" });
  assert.deepEqual(L.parseRoute("#wiki-dialog-store-notes"), { view: "wiki", arg: "dialog-store-notes" });
  assert.deepEqual(L.parseRoute("#explore-Mill%20Board"), { view: "explore", arg: "Mill Board" });
  assert.deepEqual(L.parseRoute("#item-mem_0123abcd"), { view: "item", arg: "mem_0123abcd" });
  assert.deepEqual(L.parseRoute("#admin-key"), { view: "admin", arg: "key" });
  for (const bad of ["", "#", "#nowhere", "#wiki-", "#searchy", "#%E0%A4%A"]) {
    assert.deepEqual(L.parseRoute(bad), { view: L.DEFAULT_VIEW, arg: "" }, bad);
  }
});

test("routeHash is parseRoute's inverse", () => {
  for (const [view, arg] of [["today", ""], ["wiki", "a-b-c"], ["explore", "Mill Board / v2"], ["sources", "cap_1#2"]]) {
    assert.deepEqual(L.parseRoute(L.routeHash(view, arg)), { view, arg });
  }
  assert.equal(L.routeHash("today"), "#today");
});

test("every rail view routes, and Admin is last and quiet", () => {
  for (const n of L.NAV) assert.equal(L.parseRoute("#" + n.id).view, n.id);
  assert.deepEqual(L.NAV.map(n => n.label), ["Today", "Search", "Explore", "Timeline", "Decisions", "Questions", "Wiki", "Dialogs", "Admin"]);
  assert.equal(L.NAV.at(-1).quiet, true);
});

test("activeProjects: active only, across stages, deduplicated and sorted", () => {
  const byStage = {
    idea: [{ name: "zeta", status: "active" }, { name: "old", status: "abandoned" }],
    built: [{ name: "alpha", status: "active" }, { name: "zeta", status: "active" }, { name: "nap", status: "dormant" }],
  };
  assert.deepEqual(L.activeProjects(byStage), ["alpha", "zeta"]);
  assert.deepEqual(L.activeProjects(undefined), []);
});

test("paletteItems: empty lists views and projects, not every wiki page", () => {
  const items = L.paletteItems("", { projects: ["remind-me"], pages: [{ slug: "a", title: "A" }] }, 50);
  assert.ok(items.some(i => i.kind === "view" && i.view === "admin" && i.arg === "key"));
  assert.ok(items.some(i => i.kind === "project" && i.project === "remind-me"));
  assert.ok(!items.some(i => i.kind === "wiki"));
  assert.ok(items.every(i => !("words" in i)));
});

test("paletteItems: spoken words reach the view, label prefix ranks first", () => {
  assert.equal(L.paletteItems("dialogs")[0].view, "sources");
  assert.equal(L.paletteItems("sources")[0].view, "sources"); // the rail's old label (#1715)
  assert.equal(L.paletteItems("home")[0].view, "today");
  assert.equal(L.paletteItems("settings")[0].view, "admin");
  const w = L.paletteItems("dia", { pages: [{ slug: "dialog-store", title: "Dialog store" }] });
  assert.equal(w[0].view, "sources"); // label prefix "Dialogs" first
  assert.ok(w.some(i => i.kind === "wiki" && i.arg === "dialog-store"));
});

test("paletteItems: a memory id opens it, and any text can be searched", () => {
  const items = L.paletteItems("  mem_0123abcd ");
  assert.deepEqual(items[0], { kind: "memory", label: "Open memory mem_0123abcd", view: "item", arg: "mem_0123abcd" });
  assert.equal(items.at(-1).kind, "search");
  assert.equal(items.at(-1).query, "mem_0123abcd");
  const none = L.paletteItems("zzqx");
  assert.deepEqual(none.map(i => i.kind), ["search"]);
});

test("paletteItems: at most max entries, the search always last", () => {
  const pages = Array.from({ length: 30 }, (_, i) => ({ slug: "p" + i, title: "Page " + i }));
  const items = L.paletteItems("page", { pages }, 6);
  assert.equal(items.length, 6);
  assert.equal(items.at(-1).kind, "search");
});

test("compileLine: pending, idle, running, failed and finished runs", () => {
  const now = Date.parse("2026-12-06T12:05:00Z"), start = Date.parse("2026-12-06T12:00:00Z");
  assert.deepEqual(L.compileLine(0, null), { pending: "Every memory is in the wiki", busy: false, last: null });
  assert.deepEqual(L.compileLine(1, { running: false, max_batches: 0 }), { pending: "1 memory pending", busy: false, last: null });
  const running = L.compileLine(142, { running: true, max_batches: 5, started_ms: start }, now);
  assert.equal(running.pending, "142 memories pending");
  assert.equal(running.busy, true);
  assert.deepEqual(running.last, { tone: "info", text: "Compiling with the local model: 5 batches asked, running 5m 00s." });
  const failed = L.compileLine(3, { running: false, error: "no model configured" });
  assert.deepEqual(failed.last, { tone: "err", text: "The last run could not compile: no model configured" });
  const report = { batches: 1, sources_integrated: 4, pages_written: ["A", "A"], pending: 2 };
  const done = L.compileLine(2, { running: false, started_ms: start, finished_ms: start + 61000, report });
  assert.equal(done.last.tone, "ok");
  assert.match(done.last.text, /^✓ Compiled 1 batch, 4 sources into A in 1m 01s\. 2 still pending\.$/);
  assert.equal(L.compileLine(2, { running: false, started_ms: start, finished_ms: start, report: { ...report, stopped: "guard" } }).last.tone, "warn");
});

test("adminCommand quotes JSON for a POSIX shell", () => {
  assert.equal(L.adminCommand("backup"), "rusty-remind-me admin backup");
  assert.equal(L.adminCommand("archive-prune", { dry_run: true }), `rusty-remind-me admin archive-prune '{"dry_run":true}'`);
  assert.equal(L.adminCommand("api-key", { name: "it's" }), `rusty-remind-me admin api-key '{"name":"it'\\''s"}'`);
  assert.equal(L.shellQuote("a b"), "'a b'");
  assert.equal(L.shellQuote("revoke-clients"), "revoke-clients");
});

test("ADMIN_ACTIONS: route verbs only; deleting or long ones confirm", () => {
  const verbs = ["backup", "reindex", "archive-prune", "api-key", "revoke-clients"];
  for (const a of L.ADMIN_ACTIONS) assert.ok(verbs.includes(a.verb), a.verb);
  for (const v of ["backup", "reindex", "archive-prune"]) assert.ok(L.ADMIN_ACTIONS.some(a => a.verb === v), v);
  const prunes = L.ADMIN_ACTIONS.filter(a => a.verb === "archive-prune");
  assert.ok(prunes.some(a => a.args.dry_run === true && !a.confirm), "a dry run needs no confirm");
  assert.ok(prunes.filter(a => a.args.dry_run !== true).every(a => a.confirm), "a real prune confirms");
  assert.equal(L.ADMIN_KEY_ARGS.scope, "admin");
  assert.equal(L.adminCommand("api-key", L.ADMIN_KEY_ARGS), `rusty-remind-me admin api-key '{"action":"issue","name":"dashboard-admin","scope":"admin"}'`);
});

test("adminSummary says what each verb did", () => {
  assert.equal(L.adminSummary("backup", { path: "/b/x", total_backups: 3, pruned: 1 }), "Backed up to /b/x. 3 backups kept, 1 pruned.");
  assert.equal(L.adminSummary("reindex", { degraded: true }), "No embedder is configured or reachable; nothing was embedded.");
  assert.equal(L.adminSummary("reindex", { missing: 2, embedded: 1, chunks_created: 1 }), "1 memory embedded of 2 missing (1 chunk).");
  assert.equal(L.adminSummary("archive-prune", { limits_configured: false, dry_run: true }), "No archive retention limit is configured, so nothing can be pruned.");
  const report = { limits_configured: true, examined: 9, removed_for_age: 2, removed_for_size: 1, bytes_reclaimed: 2048, bytes_remaining: 10, dry_run: true };
  assert.equal(L.adminSummary("archive-prune", report), "Would remove 3 archives of 9, 2.0 KB to reclaim; 10 B kept.");
  assert.equal(L.adminSummary("archive-prune", { ...report, dry_run: false }), "Removed 3 archives of 9, 2.0 KB reclaimed; 10 B kept.");
  assert.equal(L.adminSummary("revoke-clients", { status: "revoked", client_name: "claude.ai", access_tokens: 1, refresh_tokens: 1 }), "Revoked claude.ai and 2 tokens.");
  assert.equal(L.byteSize(3 * 1048576), "3.0 MB");
});

test("exportFileName: dated, json or jsonl", () => {
  const d = new Date("2026-12-06T23:59:00Z");
  assert.equal(L.exportFileName("json", d), "remind-me-export-2026-12-06.json");
  assert.equal(L.exportFileName("jsonl", d), "remind-me-export-2026-12-06.jsonl");
});

test("Admin pages: Server first, every page reachable by route and palette", () => {
  assert.equal(L.ADMIN_PAGES[0].id, "server");
  for (const p of L.ADMIN_PAGES) assert.deepEqual(L.parseRoute(L.routeHash("admin", p.id)), { view: "admin", arg: p.id });
  assert.equal(L.paletteItems("backup")[0].arg, "server");
  assert.equal(L.paletteItems("watermark")[0].arg, "wiki");
});
