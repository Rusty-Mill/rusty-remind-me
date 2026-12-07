// Dashboard: the modal forms, one per write the API exposes, and the API-key
// form. A form's draft lives on its `S.modal` object, so closing the modal
// drops it. Each form shows the server's refusal where it was typed.
"use strict";

const AUTO_POLL_MS = 5000;
const MEMORY_CATEGORIES = ["general", "preference", "fact", "project", "person", "decision", "observation"];

/** Open a form or confirm. `m.kind` picks its renderer in MODALS. */
function openModal(m) {
  closeModal();
  S.modal = { timers: [], ...m };
  const open = MODALS[m.kind].open;
  if (open) open(S.modal);
  renderModal();
}

function closeModal() {
  if (S.modal) S.modal.timers.forEach(clearInterval);
  S.modal = null;
  renderModal();
}

/** Re-render the modal only if `m` is still the one open. */
const still = m => S.modal === m;
const redraw = m => { if (still(m)) renderModal(); };

/** Run a write: busy while it runs, the refusal as `m.error`, else `done`. */
async function submit(m, call, done) {
  m.busy = true; m.error = null; redraw(m);
  let outcome;
  try { outcome = await call(); } catch (e) { m.busy = false; m.error = "Request failed: " + e.message; redraw(m); return; }
  m.busy = false;
  const refusal = done(outcome);
  if (refusal) { m.error = refusal; redraw(m); }
}

// --- Shared fields ----------------------------------------------------------

const field = (label, control, hint) => h("label", null, h("span", { class: "lbl" }, label), control, hint && h("div", { class: "hint" }, hint));
const actions = (...buttons) => h("div", { class: "row end", style: "margin-top:4px" }, ...buttons);
const cancel = (label = "Cancel") => h("button", { type: "button", onclick: closeModal }, label);
const errorNote = m => m.error && note("err", m.error);
const busyLabel = (m, label) => [m.busy && spinner(), label];

/** A tag editor: the chosen tags, then a box where Enter or comma adds one. */
function tagsField(m, label) {
  return h("div", null, h("span", { class: "lbl" }, label),
    m.tags.length > 0 && h("div", { class: "row", style: "gap:4px;margin-bottom:6px" },
      m.tags.map(t => removablePill(t, () => { m.tags = m.tags.filter(x => x !== t); renderModal(); }))),
    h("input", { k: "tag-input", value: m.tagInput || "", placeholder: "Type a tag and press Enter…", "aria-label": label,
      oninput: e => { m.tagInput = e.target.value; },
      onkeydown: e => {
        if ((e.key === "Enter" || e.key === ",") && (m.tagInput || "").trim()) {
          e.preventDefault(); m.tags = addTag(m.tags, m.tagInput); m.tagInput = ""; renderModal();
        }
      } }));
}

/** Text input bound to `m[key]`; `live` re-renders on each keystroke for forms
 * whose buttons or notes depend on the value. */
const bound = (m, key, attrs = {}, live = false) => h(attrs.rows ? "textarea" : "input", {
  k: key, value: m[key] || "", ...attrs, oninput: e => { m[key] = e.target.value; if (live) renderModal(); } });

// --- Memory: add and edit -----------------------------------------------------

function memoryForm(m) {
  const ok = (m.content || "").trim() !== "";
  const save = () => submit(m, () => (m.memory ? updateMemory(m.memory.id, payload()) : addMemory(payload())), () => { closeModal(); });
  const payload = () => ({ content: m.content.trim(), category: m.category, tags: m.tags });
  return h("div", { class: "form" },
    field("Content", bound(m, "content", { rows: 5, placeholder: "What should I remember?" }, true)),
    h("div", null, h("span", { class: "lbl" }, "Category"), h("div", { class: "row", style: "gap:6px" }, MEMORY_CATEGORIES.map(c =>
      h("button", { class: "opt", type: "button", "aria-pressed": String(m.category === c), onclick: () => { m.category = c; renderModal(); } }, c)))),
    tagsField(m, "Tags"),
    errorNote(m),
    actions(cancel(), h("button", { class: "primary", type: "button", disabled: !ok || m.busy, onclick: save }, busyLabel(m, m.memory ? "Save changes" : "Add memory"))));
}

// --- Reminder ---------------------------------------------------------------
// Submits a UTC instant converted from the local picker, and shows the
// server's own reason: "must be in the future" and "no such memory" need
// different fixes.

function reminderForm(m) {
  const mem = m.memory;
  const send = at => submit(m, () => setReminder(mem.id, at), o => {
    if (!o) return "No response from the server.";
    if (o.outcome === "rejected") return o.reason || "The server refused that time.";
    if (o.outcome === "not_found") return "That memory no longer exists.";
    if (o.error) return o.error;
    closeModal();
  });
  const set = () => {
    if (!m.value) { m.error = "Pick a date and time first."; renderModal(); return; }
    const at = new Date(m.value);
    if (isNaN(at.getTime())) { m.error = "That is not a valid date and time."; renderModal(); return; }
    send(at.toISOString());
  };
  return h("div", { class: "form" },
    h("div", { class: "note" }, truncate(mem.content, 140)),
    mem.remind_at && h("span", { class: "chip " + (isPast(mem.remind_at) ? "due" : "set") }, (isPast(mem.remind_at) ? "Currently due " : "Currently set for ") + formatWhen(mem.remind_at)),
    // The server refuses a past time, so the picker starts at now.
    field("Remind me at", h("input", { type: "datetime-local", k: "remind-at", value: m.value || "", min: toLocalInputValue(new Date().toISOString()),
      oninput: e => { m.value = e.target.value; } }), "Your local time; stored as UTC."),
    errorNote(m),
    actions(cancel(),
      mem.remind_at && h("button", { type: "button", disabled: m.busy, onclick: () => send(null) }, "Clear reminder"),
      h("button", { class: "primary", type: "button", disabled: m.busy, onclick: set }, busyLabel(m, mem.remind_at ? "Update" : "Set reminder"))));
}

// --- Wiki page: create and edit ------------------------------------------------
// Retitling writes a new page and leaves the old one, so the form says so.

function wikiPageForm(m) {
  const page = m.page;
  const title = (m.title || "").trim(), body = m.content || "";
  const ok = title && body.trim() && !m.busy;
  const save = () => submit(m, () => writeWikiPage(title, body, (m.logNote || "").trim()), o => (o && o.error ? o.error : closeModal()));
  const schema = async () => {
    if (!m.showSchema && !m.schema) m.schema = await readWikiSchema();
    m.showSchema = !m.showSchema; redraw(m);
  };
  return h("div", { class: "form" },
    field("Title", bound(m, "title", { maxlength: 200, placeholder: "VLAN Setup" }, true), "The title's slug is the page's identity; keep it stable so [[wikilinks]] resolve."),
    page && title !== page.title && note("warn", "Saving under a new title writes a new page. “" + page.title + "” stays, and [[links]] to it still point there. Delete it yourself if that is what you meant."),
    h("div", null,
      h("div", { class: "row between" }, h("span", { class: "lbl" }, "Body (markdown)"),
        h("button", { class: "link", type: "button", onclick: schema }, m.showSchema ? "Hide schema" : "Maintainer schema")),
      m.showSchema && h("pre", { class: "note", style: "max-height:180px;overflow-y:auto;margin-bottom:8px" }, m.schema || "Loading…"),
      bound(m, "content", { rows: 14, maxlength: 100000, class: "mono", "aria-label": "Body",
        placeholder: "Open with a one-sentence summary; it becomes the index entry.\n\nDistil, don't paste. Cross-link with [[Other Page]]." }, true),
      h("div", { class: "hint" }, body.length.toLocaleString() + " / 100,000 characters · a leading “# Title” is added if absent · saving replaces the whole body")),
    field("Log note (optional)", bound(m, "logNote", { maxlength: 500, placeholder: "Recorded in log.md beside the change" })),
    errorNote(m),
    actions(cancel(), h("button", { class: "primary", type: "button", disabled: !ok, onclick: save }, busyLabel(m, page ? "Save page" : "Create page"))));
}

// --- The wiki maintainer brief (Admin, Wiki upkeep) ---------------------------------
// Phase one returns a brief for Claude: this page has no model to write pages,
// so it offers "copy this to Claude" plus the mechanical half, marking the
// batch integrated once the pages exist. A mark never leaves its own brief on
// screen: it reports what it did, then shows what is pending now.

async function compileRun(m, markIntegrated, through) {
  m.busy = true; m.error = null; redraw(m);
  let result;
  try { result = await compileWiki(markIntegrated, through); } catch (e) { m.busy = false; m.error = "Request failed: " + e.message; redraw(m); return; }
  m.busy = false;
  if (result && result.error) { m.error = result.error; redraw(m); return; }
  m.confirm = false;
  if (!markIntegrated) { m.outcome = result; redraw(m); return; }
  m.notice = result;
  await compileRun(m, false);
}

function compilePanel(m) {
  const o = m.outcome;
  if (m.busy && !o) return h("div", { class: "row meta" }, spinner(), "Gathering pending memories…");
  const brief = o && o.status === "brief";
  const copy = async () => { await navigator.clipboard.writeText(o.brief); m.copied = true; redraw(m); setTimeout(() => { m.copied = false; redraw(m); }, 1500); };
  return h("div", { class: "form" },
    errorNote(m),
    m.notice && m.notice.status === "integrated" && note("ok", "✓ Marked " + plural(m.notice.sources_marked, "source") + " integrated. The watermark moved to " + watermarkTime(m.notice.watermark) + "."),
    m.notice && m.notice.status === "noop" && note("warn", "Nothing marked: that batch was already integrated elsewhere (" + m.notice.reason + "). Showing what is pending now."),
    o && o.status === "noop" && h("p", null, "Nothing pending: every raw memory is already in the wiki."),
    brief && h("p", null, h("b", null, plural(o.pending, "raw memory", "raw memories")),
      (o.watermark ? " since " + watermarkTime(o.watermark) : "") + " to synthesise. The brief below is for Claude: copy it into a session, let it write the pages with ",
      h("code", null, "remind_me_wiki_write"), " (or write them here), then come back and mark the batch integrated."),
    brief && h("pre", { class: "note", style: "max-height:300px;overflow-y:auto" }, o.brief),
    brief && m.confirm && note("warn", "Only if the pages are written. Marking moves the watermark past these " + o.pending + "; they will not appear in a later brief, written up or not."),
    actions(cancel("Close"),
      h("button", { type: "button", disabled: m.busy, onclick: () => { m.notice = null; compileRun(m, false); } }, "Refresh"),
      brief && h("button", { type: "button", onclick: copy }, icon(m.copied ? "check" : "copy"), m.copied ? "Copied" : "Copy brief"),
      brief && h("button", { class: "primary", type: "button", disabled: m.busy,
        onclick: () => (m.confirm ? compileRun(m, true, o.through) : (m.confirm = true, renderModal())) }, busyLabel(m, m.confirm ? "Yes, mark integrated" : "Mark integrated"))));
}

// --- Server runs: research distill --------------------------------------------------
// (The local-model wiki compile is the Wiki screen's one button, wiki.js.)
// The server runs each on its own thread at `path`; the panel loads its status,
// polls while it runs, starts one, and calls `onFinished` when it ends.
// Closing the modal stops the polling, not the run; reopening picks it up.

function serverRun(m, path, onFinished, input) {
  const run = { path, onFinished, status: null, error: null, wasRunning: false, ...input };
  const load = async () => {
    try {
      const s = await api(path);
      if (!isRunStatus(s)) { run.error = s.error || "Unexpected reply from " + path; redraw(m); return; }
      run.error = null;
      if (run.wasRunning && !s.running) onFinished();
      run.wasRunning = s.running;
      run.status = s;
    } catch (e) { run.error = "Request failed: " + e.message; }
    redraw(m);
  };
  run.start = async body => {
    run.error = null;
    try {
      const s = await api(path, { method: "POST", body });
      const next = s.status || s; // a 409 carries the run already going
      if (!isRunStatus(next)) { run.error = s.error || "Unexpected reply from " + path; redraw(m); return; }
      run.wasRunning = !!next.running;
      run.status = next;
    } catch (e) { run.error = "Request failed: " + e.message; }
    redraw(m);
  };
  m.timers.push(setInterval(() => { if (run.status && run.status.running) load(); }, AUTO_POLL_MS));
  load();
  return run;
}

function serverRunPanel(run, body) {
  return h("div", { class: "form", style: "border-top:1px solid var(--line);padding-top:14px;margin-top:6px" }, body(run));
}

const clampPages = v => Math.min(20, Math.max(1, parseInt(v, 10) || 1));
const numberBox = (label, run, key) => h("label", { class: "row meta" }, label,
  h("input", { type: "number", k: "n-" + key, min: 1, max: 20, value: run[key], disabled: run.status && run.status.running, style: "width:64px",
    oninput: e => { run[key] = clampPages(e.target.value); } }));

// Research distill (#1311): the local model turns clipped pages into research
// memories, a few per run. Preview lists the pages without calling the model.
function distillBody(run) {
  const s = run.status, running = !!(s && s.running), report = s && !s.running && s.report;
  return [
    h("p", null, h("b", null, "Distil clipped pages into research memories. "),
      "The server's local model writes a summary and a few facts for each ingested page, linked back to it. Each page takes a minute or more, and the model is shared with the wiki compile."),
    run.error && note("err", run.error),
    running && h("div", { class: "note info row" }, spinner(), (s.dry_run ? "Previewing " : "Distilling with the local model: ") + plural(s.limit, "page") + " asked, running " + elapsed(s.started_ms) + "."),
    s && !s.running && s.error && note("err", "The last run could not distil: " + s.error),
    report && note(report.failed.length ? "warn" : "ok", distillSummary(report, s)),
    actions(
      h("label", { class: "row meta" }, h("input", { type: "checkbox", checked: run.preview, disabled: running, onchange: e => { run.preview = e.target.checked; renderModal(); } }), "Preview"),
      numberBox("Pages", run, "limit"),
      h("button", { class: "primary", type: "button", disabled: running || !s, onclick: () => run.start({ limit: run.limit, dry_run: run.preview }) },
        running ? spinner() : icon("play"), run.preview ? "Preview" : "Distil with local model")),
  ];
}

// --- Save a search --------------------------------------------------------------
// Prefilled from what Browse shows, since "save this search" means that one.

function saveSearchForm(m) {
  const ok = (m.name || "").trim() && (m.query || "").trim() && !m.busy;
  // `extra`: the Search screen's other chips (#1689), kept as they were.
  const save = () => submit(m, () => saveSearch({ ...(m.initial.extra || {}),
    name: m.name.trim(), query: m.query.trim(), category: (m.category || "").trim() || null, tags: m.tags.length ? m.tags : null, watch: !!m.watch,
  }), o => (o && o.error ? o.error : closeModal()));
  return h("div", { class: "form" },
    field("Name", bound(m, "name", { placeholder: "open questions" }, true), "Saving under a name that exists replaces it."),
    field("Query", bound(m, "query", {}, true)),
    field("Category filter (optional)", bound(m, "category", { placeholder: "any" })),
    tagsField(m, "Tag filter (a match has all of them)"),
    m.initial.note && h("p", { class: "meta", style: "margin:0" }, "Also kept: " + m.initial.note),
    h("label", { class: "row" }, h("input", { type: "checkbox", checked: !!m.watch, onchange: e => { m.watch = e.target.checked; } }),
      "Watch: report matches not seen before. Running it still returns every match."),
    errorNote(m),
    actions(cancel(), h("button", { class: "primary", type: "button", disabled: !ok, onclick: save }, busyLabel(m, "Save search"))));
}

// --- Import ---------------------------------------------------------------------

const EXTRACT_MODES = [
  ["assistant_messages", "Assistant messages", "Only Claude's replies (best for a knowledge base)"],
  ["user_messages", "User messages", "Only your messages"],
  ["all_messages", "All messages", "Both sides, prefixed with the role"],
  ["conversations", "Full conversations", "Each conversation as one memory"],
];

function importForm(m) {
  const path = (m.mode === "file" ? m.filePath : m.directory) || "";
  const go = () => submit(m, async () => {
    m.result = null;
    return api("/import", { method: "POST", body: { file_path: path.trim(), category: m.category, tags: m.tags, extract_mode: m.extract } });
  }, data => {
    if (data.error) return data.error;
    m.result = data; redraw(m); loadMemories();
  });
  return h("div", null, h("div", { class: "form" },
    h("div", null, h("span", { class: "lbl" }, "Import type"), h("div", { class: "seg" }, [["file", "Single file"], ["directory", "Directory"]].map(([v, l]) =>
      h("button", { type: "button", "aria-pressed": String(m.mode === v), onclick: () => { m.mode = v; renderModal(); } }, l)))),
    m.mode === "file"
      ? field("File path", bound(m, "filePath", { placeholder: "~/Downloads/claude-export/conversations.json" }, true), "Supports .json, .jsonl, .md and .txt files")
      : field("Directory path", bound(m, "directory", { placeholder: "~/Downloads/claude-export/" }, true), "Scans for every supported file, recursively"),
    h("div", null, h("span", { class: "lbl" }, "Extract mode"), h("div", { class: "stack tight" }, EXTRACT_MODES.map(([v, l, d]) =>
      h("button", { class: "choice", type: "button", "aria-pressed": String(m.extract === v), onclick: () => { m.extract = v; renderModal(); } }, l, h("small", null, d))))),
    field("Category", bound(m, "category")),
    tagsField(m, "Tags (on every imported memory)"),
    errorNote(m),
    m.result && note("ok", importSummary(m.result)),
    actions(cancel("Close"), h("button", { class: "primary", type: "button", disabled: m.busy || !path.trim(), onclick: go }, busyLabel(m, m.busy ? "Importing…" : "Import")))),
    serverRunPanel(m.distill, distillBody));
}

// --- Confirms -----------------------------------------------------------------

function confirmBody(m, text, label, action) {
  return h("div", { class: "form" }, h("p", { style: "margin:0;line-height:1.6" }, text), errorNote(m),
    actions(cancel(), h("button", { class: "danger", type: "button", disabled: m.busy,
      onclick: () => submit(m, action, o => (o && o.error ? o.error : closeModal())) }, busyLabel(m, label))));
}

/** The admin key for this session. Held in memory by api.js; never stored. */
function adminKeyForm(m) {
  const start = e => {
    e.preventDefault();
    if (startAdminSession(m.value)) { closeModal(); render(); }
  };
  return h("form", { class: "form", onsubmit: start },
    h("p", { style: "margin:0" }, "Issued on the server with ", h("code", null, adminCommand("api-key", ADMIN_KEY_ARGS)),
      ". It stays in this tab's memory until the session ends, and is never stored."),
    field("Admin key", h("input", { type: "password", k: "admin-key", autocomplete: "off", value: m.value || "", oninput: e => { m.value = e.target.value; } })),
    actions(cancel(), h("button", { class: "primary", type: "submit" }, "Start session")));
}

/** Issue a named key. Admin keys are issued on the host only. */
function issueKeyForm(m) {
  const ok = (m.name || "").trim();
  const go = () => submit(m, () => issueKey(ok, m.scope), () => closeModal());
  return h("div", { class: "form" },
    field("Name", h("input", { type: "text", k: "key-name", value: m.name || "", placeholder: "laptop", oninput: e => { m.name = e.target.value; redraw(m); } }), "Lists and revokes the key; it is not the key."),
    h("fieldset", { class: "row" }, h("legend", { class: "lbl" }, "Scope"),
      [["read", "Read only"], ["read-write", "Read and write"]].map(([v, label]) =>
        h("label", { class: "row" }, h("input", { type: "radio", name: "key-scope", checked: m.scope === v, onchange: () => { m.scope = v; redraw(m); } }), label))),
    h("p", { class: "meta", style: "margin:0" }, "The key is shown once, here on Admin, and never again: only its hash is stored."),
    errorNote(m),
    actions(cancel(), h("button", { class: "primary", type: "button", disabled: m.busy || !ok, onclick: go }, busyLabel(m, "Issue key"))));
}

// --- The API key ------------------------------------------------------------------
// Replaces window.prompt: a request that got 401 waits on this form, and
// retries once with the key typed here.

function keyForm() {
  const ask = S.keyAsk;
  const answer = ok => { const resolve = ask.resolve; S.keyAsk = null; renderModal(); resolve(ok); };
  const save = e => {
    e.preventDefault();
    const key = (ask.value || "").trim();
    if (!key) return;
    setApiKey(key);
    answer(true);
  };
  return h("div", { class: "scrim" }, h("form", { class: "dialog form", role: "dialog", "aria-modal": "true", "aria-labelledby": "key-title", onsubmit: save },
    h("h2", { id: "key-title" }, "This dashboard needs an API key"),
    h("p", { style: "margin:0" }, "Find it in ", h("code", null, "~/.remind-me/api_key"), " on the machine running remind-me, or use the value of ", h("code", null, "REMIND_ME_API_KEY"), ". It is kept in this browser."),
    field("API key", h("input", { type: "password", k: "api-key", autocomplete: "off", value: ask.value || "", oninput: e => { ask.value = e.target.value; } })),
    actions(h("button", { type: "button", onclick: () => answer(false) }, "Not now"), h("button", { class: "primary", type: "submit" }, "Use this key"))));
}

// --- Reader (#1688) -----------------------------------------------------------

/** Load the ladder's dialog and summary, then show it. */
async function readerOpen(m) {
  try { m.found = await readLadder(m.memory); } catch (e) { m.error = "Could not load the original: " + e.message; m.found = {}; }
  const rungs = memoryLadder(m.memory, m.found);
  if (m.level === undefined) m.level = ladderStart(rungs);
  redraw(m);
}

/** One memory as StretchText: Title down to Original, unfolding in place. The
 * depth lives on the modal, so a re-render opens at the same rung. */
function readerBody(m) {
  if (!m.found) return h("div", { class: "row meta", role: "status" }, spinner(), "Loading the ladder…");
  return h("div", null,
    errorNote(m),
    stretchText(memoryLadder(m.memory, m.found), { level: m.level, key: "reader", label: "Reading depth", onLevel: n => { m.level = n; } }),
    h("div", { class: "meta", style: "margin-top:12px" }, h("code", null, m.memory.id), " · " + memoryKind(m.memory) + " · " + formatDay(m.memory.created_at)));
}

// --- The table ------------------------------------------------------------------

const MODALS = {
  memory: { title: m => (m.memory ? "Edit memory" : "Add memory"), width: 540, body: memoryForm,
    open: m => Object.assign(m, { content: m.memory ? m.memory.content : "", category: m.memory ? m.memory.category : "general", tags: m.memory ? [...(m.memory.tags || [])] : [] }) },
  reminder: { title: m => (m.memory.remind_at ? "Change reminder" : "Set reminder"), width: 480, body: reminderForm,
    open: m => { m.value = toLocalInputValue(m.memory.remind_at); } },
  wikiPage: { title: m => (m.page ? "Edit wiki page" : "New wiki page"), width: 720, body: wikiPageForm,
    open: m => Object.assign(m, { title: m.page ? m.page.title : "", content: m.page ? m.page.content : "" }) },
  compile: { title: () => "Wiki maintainer brief", width: 720, body: compilePanel,
    open: m => compileRun(m, false) },
  saveSearch: { title: () => "Save search", width: 540, body: saveSearchForm,
    open: m => Object.assign(m, { query: m.initial.query || "", category: m.initial.category || "", tags: [...(m.initial.tags || [])], watch: !!m.initial.watch }) },
  import: { title: () => "Import chat history", width: 580, body: importForm,
    open: m => {
      Object.assign(m, { mode: "file", extract: "assistant_messages", category: "chat_import", tags: [] });
      m.distill = serverRun(m, "/research/distill/auto", () => loadMemories(), { limit: 5, preview: false });
    } },
  read: { title: () => "Read", width: 720, body: readerBody, open: m => { readerOpen(m); } },
  deleteMemory: { title: () => "Delete memory", width: 420,
    body: m => confirmBody(m, ["Permanently delete memory ", h("code", null, m.id), "? This cannot be undone."], "Delete", () => removeMemory(m.id)) },
  deleteWiki: { title: () => "Delete wiki page", width: 440,
    body: m => confirmBody(m, ["Permanently delete ", h("b", null, m.page.title), "? The markdown file is removed and the index regenerated. Memories are untouched, but [[links]] to this page will dangle. This cannot be undone."],
      "Delete", () => deleteWikiPage(m.page.slug)) },
  adminKey: { title: () => "Start an admin session", width: 460, body: adminKeyForm },
  issueKey: { title: () => "Issue an API key", width: 460, body: issueKeyForm, open: m => Object.assign(m, { name: "", scope: "read" }) },
  revokeKey: { title: () => "Revoke API key", width: 420,
    body: m => confirmBody(m, ["Revoke the key ", h("code", null, m.name), "? Anything using it is refused from the next request."], "Revoke", () => revokeKey(m.name)) },
  revokeClient: { title: () => "Revoke client", width: 440,
    body: m => confirmBody(m, ["Revoke ", h("b", null, m.client.client_name || m.client.client_id), " and all of its tokens? It must connect and authorize again."],
      "Revoke", () => revokeClient(m.client.client_id)) },
  adminConfirm: { title: m => m.action.label, width: 440,
    body: m => confirmBody(m, m.action.confirm, m.action.label, () => { closeModal(); runAdminAction(m.action); }) },
  deleteSearch: { title: () => "Delete saved search", width: 440,
    body: m => confirmBody(m, ["Delete the saved search ", h("code", null, m.name), " and the seen-memory rows its watch kept? The memories it matches are not touched."],
      "Delete", () => deleteSavedSearch(m.name)) },
};

/** The modal layer: the open modal or the command palette, then the key
 * form above either if asked. */
function modalLayer() {
  const m = S.modal;
  const def = m && MODALS[m.kind];
  return h("div", null,
    def && h("div", { class: "scrim", onclick: e => { if (e.target === e.currentTarget) closeModal(); } },
      h("div", { class: "dialog", role: "dialog", "aria-modal": "true", "aria-labelledby": "modal-title", style: `--w:${def.width}px` },
        h("div", { class: "row between" }, h("h2", { id: "modal-title" }, def.title(m)),
          h("button", { class: "icon", type: "button", onclick: closeModal, title: "Close", "aria-label": "Close" }, icon("x"))),
        def.body(m))),
    S.palette && paletteLayer(),
    S.keyAsk && keyForm());
}
