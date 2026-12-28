// Dashboard: the state and the loaders that fill it, one group per API
// surface.
//
// Every loader writes into `S` and asks for a render; views only read `S`
// and call these. Which endpoint backs a view is answered by this file alone.
"use strict";

const PROJECT_STORAGE = "remind_me_project";
let savedProject = "";
try { savedProject = localStorage.getItem(PROJECT_STORAGE) || ""; } catch (_) { /* storage unavailable */ }

const S = {
  view: DEFAULT_VIEW, // set from the location hash; see app.js
  arg: "",           // the route's argument: a wiki slug, entity, capture or memory id, admin page
  project: savedProject, // the project chip, "" for all; every screen reads it
  palette: null,     // the open command palette, {q, sel}; see palette.js
  item: { id: "", memory: null, error: null, loading: false }, // filled by loadItem; see item.js
  version: "",
  modal: null,   // the open form or confirm, {kind, ...}; see forms.js
  keyAsk: null,  // the API-key form, above any modal while a request waits
  mem: { stats: { total: 0, categories: {}, sources: {}, tags: {} }, vitality: {}, trend: { snapshots: [] }, loading: false, ...newPanelState() },
  browse: { q: "", category: "", tags: [], entity: "", since: "", until: "", writer: "", type: "", offset: 0, expanded: new Set() }, // the Search screen's query and chips (search.js)
  wiki: { pages: [], status: { pages: 0, pending_compile: 0 }, current: null, loading: true, q: "", results: null, run: null, runError: null, lane: { since: "", preview: null, error: null }, log: [] },
  admin: { status: null, error: null, loading: false, exporting: "", exportError: null,
    // POST /api/admin/{verb} (#1696): the running action, each action's last
    // outcome by label, keys and clients, a just-issued key (shown once).
    running: "", outcomes: {}, notAdmin: false, keys: null, clients: null, issued: null },
  ent: { list: [], total: 0, current: null, related: [], loading: true, q: "" },
  rem: { list: [], when: "upcoming", overdue: 0, loading: true, error: null },
  ss: { list: [], loading: true, error: null, run: null, running: "" },
  proj: { byStage: {}, count: 0, invalid: [], proposals: [], loading: true, error: null },
  ops: { digest: null, status: null, running: false, error: null },
  dlg: { since: "", until: "", draftSince: "", draftUntil: "", offset: 0, page: { items: [], has_more: false, total: null }, loading: false, error: null, reading: null, readError: null },
};
const DIALOG_PAGE = 50;

// Issue #211: the serving build, from /health rather than /api/stats because
// /health needs no key, so it shows even while the key is wrong. A failure
// renders nothing rather than an error in the chrome.
function loadVersion() {
  fetch(window.location.origin + "/health")
    .then(r => r.json())
    .then(d => { if (d && d.version) { S.version = d.version; render(); } })
    .catch(() => {});
}

// --- Memories ---------------------------------------------------------------

/** The Search screen's page (search.js) and the stats, vitality and trend
 * panels. A change to the open memory reloads it too. */
async function loadMemories() {
  S.mem.loading = true; render();
  if (S.view === "item" && S.arg) loadItem(S.arg);
  // Every add, edit, delete, reminder and chip change comes through here.
  if (S.view === "today") loadToday();
  timelineStale(); // the Timeline re-reads when next shown (#1690)
  loadSearch();
  await loadMemoryPanels();
  S.mem.loading = false; render();
}

let searchTimer = 0;
/** The query or chips changed: search again from the first page after a
 * short pause, so typing is one fetch. */
function browseChanged() {
  S.browse.offset = 0;
  render();
  clearTimeout(searchTimer);
  searchTimer = setTimeout(loadSearch, 250);
}

/** Pick the project chip ("" for all); kept for later visits. */
function setProject(name) {
  S.project = name;
  S.browse.offset = 0; // a new project is a new search: back to its first page
  try { localStorage.setItem(PROJECT_STORAGE, name); } catch (_) { /* storage unavailable */ }
  loadMemories();
}

let itemTicket = 0;
/** One memory by id, for `#item-<id>`, then its trail (revisions, topics,
 * entities, references; #1691) and its reading ladder. Reloading the same
 * memory keeps what is on screen, the reading depth and a reveal. Only the
 * latest request may land. */
async function loadItem(id) {
  const ticket = ++itemTicket;
  if (S.item.id === id) Object.assign(S.item, { error: null, loading: true });
  else S.item = { id, memory: null, error: null, loading: true, trail: null, trailError: null, found: null, level: 2, revealed: false, done: null };
  render();
  const it = S.item, live = () => ticket === itemTicket && S.item === it;
  try {
    const data = await api("/memories/" + encodeURIComponent(id));
    if (!live()) return;
    it.loading = false;
    if (data.error) { Object.assign(it, { memory: null, error: data.error === "Not found" ? "No memory " + id : data.error }); render(); return; }
    it.memory = data;
  } catch (e) { if (live()) Object.assign(it, { memory: null, loading: false, error: "Could not load the memory: " + e.message }); render(); return; }
  render();
  const [trail, found] = await Promise.all([
    api("/memories/" + encodeURIComponent(id) + "/history").catch(e => ({ error: e.message })),
    readLadder(it.memory).catch(e => ({ error: e.message })),
  ]);
  if (!live()) return;
  if (trail.error) Object.assign(it, { trail: null, trailError: "Could not load the history: " + trail.error });
  else Object.assign(it, { trail, trailError: null });
  it.found = found.error ? { error: "Could not load the original: " + found.error } : found;
  render();
}

/** Restore revision `revisionId` (`POST /api/memories/{id}/revert`).
 * Returns the server's answer. Any answer but a refusal reloads the memory
 * and its history: "no change" may mean another tab restored it first. */
async function revertMemory(id, revisionId) {
  const o = await api("/memories/" + encodeURIComponent(id) + "/revert", { method: "POST", body: { revision_id: revisionId } });
  if (!o.error) await loadMemories();
  return o;
}

/** Mark a memory helpful or unhelpful (`POST /api/memories/{id}/feedback`). */
async function rateMemory(id, signal) {
  const o = await api("/memories/" + encodeURIComponent(id) + "/feedback", { method: "POST", body: { signal } });
  if (!o.error) await loadMemories();
  return o;
}

/** Set one memory's type (`POST /api/memories/bulk/reclassify`). Returns a
 * refusal in words, or "". */
async function reclassifyMemory(id, memoryType) {
  const o = await api("/memories/bulk/reclassify", { method: "POST", body: { classifications: [{ memory_id: id, memory_type: memoryType }] } });
  await loadMemories();
  if (o.error) return o.error;
  if ((o.refused || []).length) return "A dialog is kept verbatim, so its type does not change.";
  if ((o.not_found || []).length) return "No memory " + id;
  return "";
}

async function addMemory(mem) { await api("/memories", { method: "POST", body: mem }); await loadMemories(); }
async function updateMemory(id, updates) { await api("/memories/" + id, { method: "PUT", body: updates }); await loadMemories(); }
async function removeMemory(id) { const o = await api("/memories/" + id, { method: "DELETE" }); await loadMemories(); return o; }

// --- Wiki -------------------------------------------------------------------

let wikiStatusGen = 0;
/** Read the compile backlog. Only the newest read may land, so a slow
 * startup read cannot replace what the Wiki screen loaded after it. */
async function readWikiStatus() {
  const gen = ++wikiStatusGen;
  try {
    const status = await api("/wiki/status");
    if (gen === wikiStatusGen) S.wiki.status = status;
  } catch (e) { console.error("wiki status:", e); }
}

async function loadWiki() {
  S.wiki.loading = true; render();
  try { S.wiki.pages = (await api("/wiki")).pages || []; } catch (e) { console.error("wiki pages:", e); }
  await readWikiStatus();
  S.wiki.loading = false; render();
  loadCompileRun();
}

/** What the latest runs did; kept by the server across restarts. `null` when
 * it could not be read, so the lines already shown stay. */
async function readCompileLog() {
  try { return (await api("/wiki/compile/log")).entries || []; }
  catch (e) { console.error("compile log:", e); return null; }
}

/** Count (`dryRun`), start or drop the compile's recent lane. */
async function setSince(since, dryRun) {
  const lane = S.wiki.lane;
  lane.error = null;
  try {
    const reply = await api("/wiki/compile/since", { method: "POST", body: { since, dry_run: dryRun } });
    if (reply.error) lane.error = reply.error;
    else lane.preview = dryRun ? reply : null;
  } catch (e) { lane.error = "Request failed: " + e.message; }
  if (!dryRun) await readWikiStatus();
  render();
}

// The local-model compile (#1693): one run on the server's own thread, read
// with GET and started with POST on /wiki/compile/auto. The Wiki screen polls
// it while it runs and reloads the pages when it ends. It only ever starts
// from a click (D16).

/** Batches one "Compile now" asks for. Each takes minutes on the shared local
 * model, so a click compiles a few and the button can be pressed again. */
const COMPILE_BATCHES = 5;
let compilePoll = 0;
// Bumped by each start. A status read begun before a start may answer after
// it with the older state (running:false), so its reply is dropped: the
// start's own reply, and the polls after it, are the current truth.
let compileEpoch = 0;

/** Take in a run status; when a run just ended, re-read pages and backlog.
 * Polling goes on while the last good status said running, so a failed or
 * odd reply mid-run retries rather than leaving the button stuck. */
function compileRunRead(s) {
  clearTimeout(compilePoll);
  if (isRunStatus(s)) {
    const ended = S.wiki.run && S.wiki.run.running && !s.running;
    S.wiki.run = s; S.wiki.runError = null;
    if (ended) loadWiki();
  } else {
    S.wiki.runError = (s && s.error) || "Unexpected reply from the compile run";
  }
  if (S.wiki.run && S.wiki.run.running) compilePoll = setTimeout(loadCompileRun, AUTO_POLL_MS);
}

async function loadCompileRun() {
  const epoch = compileEpoch;
  let reply;
  try { reply = await api("/wiki/compile/auto"); }
  catch (e) { reply = { error: "Could not read the compile run: " + e.message }; }
  const log = await readCompileLog();
  if (epoch !== compileEpoch) return; // a start came after this read began
  if (log) S.wiki.log = log;
  compileRunRead(reply);
  render();
}

/** Start one run. A lost reply is reconciled with a status read, never by
 * starting again: the run may well have started. */
async function startCompile() {
  compileEpoch++;
  S.wiki.runError = null;
  let reply;
  try { reply = await api("/wiki/compile/auto", { method: "POST", body: { max_batches: COMPILE_BATCHES } }); }
  catch (e) {
    S.wiki.runError = "No answer to the start (" + e.message + "); checking whether it is running.";
    render();
    loadCompileRun();
    return;
  }
  compileRunRead(reply.status || reply); // a 409 carries the run already going
  render();
}

async function openWikiPage(slug) {
  try {
    const data = await api("/wiki/" + encodeURIComponent(slug));
    S.wiki.current = data.error ? null : data;
  } catch (e) { console.error("wiki page:", e); S.wiki.current = null; }
  render();
}

let wikiTimer = 0;
/** The wiki filter box: search after a pause; empty shows every page. */
function wikiQueryChanged() {
  render();
  clearTimeout(wikiTimer);
  wikiTimer = setTimeout(async () => {
    const q = S.wiki.q.trim();
    if (!q) { S.wiki.results = null; render(); return; }
    try { S.wiki.results = (await api("/wiki/search?" + new URLSearchParams({ q, limit: "20" }))).results || []; }
    catch (e) { console.error("wiki search:", e); S.wiki.results = []; }
    render();
  }, 250);
}

// Create or replace a page. The slug is derived from the title server-side,
// so retitling writes a new page rather than renaming one.
async function writeWikiPage(title, content, logNote) {
  const outcome = await api("/wiki", { method: "POST", body: { title, content, log_note: logNote || undefined } });
  if (!outcome.error) { await loadWiki(); go("wiki", outcome.slug); }
  return outcome;
}

async function deleteWikiPage(slug) {
  const result = await api("/wiki/" + encodeURIComponent(slug), { method: "DELETE" });
  if (!result.error) { go("wiki"); await loadWiki(); }
  return result;
}

// Phase one with no arguments, phase two with mark_integrated: the same
// two-call shape remind_me_wiki_compile has. Phase two passes the brief's
// `through`, so it marks exactly the sources that brief showed.
async function compileWiki(markIntegrated, through) {
  const outcome = await api("/wiki/compile", { method: "POST", body: markIntegrated ? { mark_integrated: true, through } : {} });
  if (markIntegrated && !outcome.error) await loadWiki();
  return outcome;
}

async function readWikiSchema() {
  const data = await api("/wiki/schema");
  return data.error ? "" : (data.schema || "");
}

// --- Admin (#1693): server status and export ---------------------------------

async function loadServerStatus() {
  const a = S.admin;
  a.loading = true; render();
  try {
    const s = await api("/status");
    if (s.error) a.error = s.error; else { a.status = s; a.error = null; }
  } catch (e) { a.error = "Could not read the server status: " + e.message; }
  a.loading = false; render();
}

/** Thrown for an admin reply whose session ended or was replaced while it
 * was in flight: the caller drops it without touching state. */
class AdminSessionEnded extends Error {}

/** POST /api/admin/{verb} with the admin session's key: the result, or
 * throws with the server's refusal. A 401 or 403 means the key typed is not
 * an admin key: the session ends, and the page says how to issue one. A
 * reply for a session that is no longer current throws AdminSessionEnded. */
async function adminCall(verb, args) {
  const session = adminSessionId;
  if (!adminKey) throw new Error("Start an admin session first.");
  const res = await api("/admin/" + verb, { method: "POST", body: args || {}, raw: true, admin: true });
  const body = await res.json().catch(() => ({}));
  if (session !== adminSessionId) throw new AdminSessionEnded("The admin session ended.");
  if (res.status === 401 || res.status === 403) { endAdminSession(); S.admin.notAdmin = true; render(); }
  if (!res.ok) throw new Error(body.error || "HTTP " + res.status);
  return body.result;
}

/** Run `work` for the current admin session, then `land` its outcome
 * (`{ok}` or `{err}`) only if that session is still the current one. */
async function inAdminSession(work, land) {
  const session = adminSessionId;
  let outcome;
  try { outcome = { ok: await work() }; } catch (e) { outcome = { err: e.message }; }
  if (session !== adminSessionId) return;
  land(outcome);
  render();
}

/** Run one of Admin's maintenance buttons; its outcome shows beside it. */
async function runAdminAction(action) {
  const a = S.admin;
  a.running = action.label; render();
  await inAdminSession(async () => adminSummary(action.verb, await adminCall(action.verb, action.args)), o => {
    a.outcomes[action.label] = o; a.running = "";
    if (action.verb === "backup" && o.ok) loadServerStatus();
  });
}

/** The named API keys and the remote connector's clients. */
async function loadKeysAndClients() {
  const a = S.admin;
  a.running = "keys"; a.outcomes.keys = null; render();
  await inAdminSession(async () => ({
    keys: (await adminCall("api-key", { action: "list" })).keys || [],
    clients: (await adminCall("revoke-clients", {})).clients || [],
  }), o => {
    a.running = "";
    if (o.err) a.outcomes.keys = { err: o.err }; else { a.keys = o.ok.keys; a.clients = o.ok.clients; }
  });
}

/** Issue a key; the plaintext lives on `S.admin.issued` until dismissed or
 * the admin session ends, and never lands in a later session. */
async function issueKey(name, scope) {
  const session = adminSessionId;
  const result = await adminCall("api-key", { action: "issue", name, scope });
  if (session !== adminSessionId) throw new AdminSessionEnded("The admin session ended.");
  S.admin.issued = { name: result.name, scope: result.scope, key: result.key };
  await loadKeysAndClients();
}

async function revokeKey(name) {
  const session = adminSessionId;
  await adminCall("api-key", { action: "revoke", name });
  await loadKeysAndClients();
  if (session !== adminSessionId) return;
  S.admin.outcomes.keys = { ok: "Revoked the key " + name + "." }; render();
}

async function revokeClient(id) {
  const session = adminSessionId;
  const r = await adminCall("revoke-clients", { client_id: id });
  await loadKeysAndClients();
  if (session !== adminSessionId) return;
  S.admin.outcomes.keys = { ok: adminSummary("revoke-clients", r) }; render();
}

/** Download every live memory as JSON or JSONL through GET /api/export. */
async function exportMemories(format) {
  const a = S.admin;
  a.exporting = format; a.exportError = null; render();
  try {
    const res = await api("/export?format=" + format, { raw: true });
    if (!res.ok) throw new Error((await res.json().catch(() => ({}))).error || "HTTP " + res.status);
    const url = URL.createObjectURL(await res.blob());
    const link = h("a", { href: url, download: exportFileName(format) });
    document.body.appendChild(link); link.click(); link.remove();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  } catch (e) { a.exportError = "Export failed: " + e.message; }
  a.exporting = ""; render();
}

// --- Entities ---------------------------------------------------------------

async function loadEntities() {
  S.ent.loading = true; render();
  try {
    const data = await api("/entities?limit=100");
    S.ent.list = data.entities || [];
    S.ent.total = data.total || 0;
  } catch (e) { console.error("entities:", e); }
  S.ent.loading = false; render();
}

/** An entity's profile and its one-hop neighbours, self excluded. */
async function openEntity(name) {
  try {
    const profile = await api("/entity?" + new URLSearchParams({ name }));
    S.ent.current = profile.error ? null : profile;
    S.ent.related = [];
    if (S.ent.current) {
      const trav = await api("/entity/traverse?" + new URLSearchParams({ name, hops: "1" }));
      S.ent.related = trav.error ? [] : (trav.entities || []).filter(e => e.id !== profile.entity.id);
    }
  } catch (e) { console.error("entity:", e); S.ent.current = null; S.ent.related = []; }
  render();
}

// --- Reminders --------------------------------------------------------------
// The same core functions remind_me_set_reminder and remind_me_list_reminders
// call. The overdue count is loaded with every window because the header
// badge shows it from any view.

async function loadReminders() {
  S.rem.loading = true; render();
  try {
    const data = await api("/reminders?when=" + encodeURIComponent(S.rem.when) + "&limit=100");
    if (data.error) S.rem.error = data.error; else { S.rem.error = null; S.rem.list = data.memories || []; }
  } catch (e) { S.rem.error = "Could not load reminders: " + e.message; }
  try { S.rem.overdue = ((await api("/reminders?when=overdue&limit=100")).memories || []).length; } catch (_) { /* the badge is not worth a banner */ }
  S.rem.loading = false; render();
}

/** Returns the raw SetReminderOutcome, so the form can say why a time was
 * refused. A set or clear changes the memory row, so Browse reloads too. */
async function setReminder(memoryId, remindAt) {
  const outcome = await api("/reminders", { method: "POST", body: { memory_id: memoryId, remind_at: remindAt || null } });
  if (outcome.outcome === "set" || outcome.outcome === "cleared") { await loadReminders(); loadMemories(); }
  return outcome;
}

// --- Saved searches ---------------------------------------------------------

async function loadSavedSearches() {
  S.ss.loading = true; render();
  try {
    const data = await api("/saved-searches");
    if (data.error) S.ss.error = data.error; else { S.ss.error = null; S.ss.list = data.saved_searches || []; }
  } catch (e) { S.ss.error = "Could not load saved searches: " + e.message; }
  S.ss.loading = false; render();
}

async function saveSearch(input) {
  const saved = await api("/saved-searches", { method: "POST", body: input });
  if (!saved.error) await loadSavedSearches();
  return saved;
}

async function runSavedSearch(name) {
  S.ss.running = name; render();
  const result = await api("/saved-searches/" + encodeURIComponent(name) + "/run");
  S.ss.running = "";
  S.ss.run = result && result.error ? { name, error: result.error } : result;
  render();
}

async function deleteSavedSearch(name) {
  const result = await api("/saved-searches/" + encodeURIComponent(name), { method: "DELETE" });
  if (!result.error) await loadSavedSearches();
  if (S.ss.run && S.ss.run.name === name) S.ss.run = null;
  render();
  return result;
}

// --- Digest and server status -----------------------------------------------
// Not loaded with the page: a digest builds a vitality report and a sync
// status each call, and most visits never open it. No window parameter, so
// "recent" means what the MCP tool and the scheduled digest mean.

async function runDigest() {
  const o = S.ops;
  o.running = true; o.error = null; render();
  try {
    const d = await api("/digest");
    if (d.error) o.error = d.error; else o.digest = d;
    const s = await api("/status");
    if (!s.error) o.status = s;
  } catch (e) { o.error = "Could not run the digest: " + e.message; }
  o.running = false; render();
}

// --- Projects (ADR-0027) ----------------------------------------------------
// The same project_tool::call remind_me_project makes. Nothing changes a
// project's stage until someone answers a proposal.

async function loadProjects(withProposals = true) {
  const p = S.proj;
  p.loading = true; p.error = null; render();
  try {
    const listed = await api("/projects");
    if (listed.error) p.error = listed.error;
    else { p.byStage = listed.by_stage || {}; p.count = listed.count || 0; p.invalid = listed.invalid || []; }
    if (withProposals) { // the chips need only the list; the Projects page the proposals
      const open = await api("/projects?action=proposals");
      p.proposals = open.error ? [] : (open.proposals || []);
    }
  } catch (e) { p.error = "Could not load projects: " + e.message; }
  p.loading = false; render();
}

/** The rail's badges, which show on every screen: the compile backlog and
 * the overdue count. Two light reads. Today sets the overdue count itself. */
async function loadBadges() {
  if (S.view !== "wiki") await readWikiStatus(); // the Wiki screen reads its own
  if (S.view !== "today") {
    try { S.rem.overdue = ((await api("/reminders?when=overdue&limit=100")).memories || []).length; } catch (_) { /* a badge is not worth a banner */ }
  }
  render();
}

/** Confirm or reject a proposal, then reload so the lane drops it. */
async function answerProposal(action, key) {
  S.proj.error = null;
  try {
    const result = await api("/projects", { method: "POST", body: { action, key } });
    if (result.error) { S.proj.error = result.error; render(); return; }
    await loadProjects();
  } catch (e) { S.proj.error = "Could not " + action + " the proposal: " + e.message; render(); }
}

// --- Dialogs (#1651, D214, D215): read-only browse and reader ---------------

let dialogTicket = 0;
/** The current page of dialogs. Only the latest request may land: an older
 * one arriving late would show another range under the current controls. */
async function loadDialogs() {
  const d = S.dlg;
  const ticket = ++dialogTicket;
  d.loading = true; render();
  const qs = new URLSearchParams({ limit: String(DIALOG_PAGE), offset: String(d.offset) });
  if (d.since) qs.set("since", localMidnight(d.since, 0));
  if (d.until) qs.set("until", localMidnight(d.until, 1));
  try {
    const data = await api("/dialogs?" + qs.toString());
    if (ticket !== dialogTicket) return;
    if (data.error) { d.error = data.error; d.page = { items: [], has_more: false, total: null }; }
    else { d.error = null; d.page = data; }
  } catch (e) { if (ticket !== dialogTicket) return; d.error = "Could not load dialogs: " + e.message; }
  d.loading = false; render();
}

/** A new date window starts from the first page. */
function setDialogWindow(since, until) { Object.assign(S.dlg, { since, until, offset: 0 }); loadDialogs(); }
function setDialogOffset(offset) { S.dlg.offset = offset; loadDialogs(); }

let readerTicket = 0;
async function openDialog(captureId) {
  const d = S.dlg;
  const ticket = ++readerTicket;
  d.reading = null; d.readError = null; render();
  try {
    const data = await api("/dialogs/" + encodeURIComponent(captureId));
    if (ticket !== readerTicket) return;
    if (data.error) d.readError = data.error === "Not found" ? "No visible dialog for capture " + captureId : data.error;
    else d.reading = data;
  } catch (e) { if (ticket === readerTicket) d.readError = "Could not load the dialog: " + e.message; }
  render();
}

/** Closing the reader voids any open still in flight. */
function closeDialog() { readerTicket++; S.dlg.reading = null; S.dlg.readError = null; render(); }

// --- The reading ladder (#1688) -----------------------------------------------

/** What the ladder of memory `m` needs beyond `m`: its capture's dialog and,
 * for a fact or dialog row, that dialog's summary. A missing dialog or
 * summary is null, so the rung says so; a failed request throws. */
async function readLadder(m) {
  const capture = captureOf(m);
  if (!capture) return {};
  const dialog = await api("/dialogs/" + encodeURIComponent(capture));
  if (dialog.error && dialog.error !== "Not found") throw new Error(dialog.error);
  const found = { dialog: dialog.error ? null : dialog, summary: null };
  const summaryId = found.dialog && found.dialog.summary && found.dialog.summary.id;
  if (memoryKind(m) !== "summary" && summaryId && summaryId !== m.id) {
    const summary = await api("/memories/" + encodeURIComponent(summaryId));
    if (summary.error && summary.error !== "Not found") throw new Error(summary.error);
    found.summary = summary.error ? null : summary;
  }
  return found;
}
