// Dashboard: the shell and the boot. Loads last: it calls into every file
// above it. The page's <script> blocks share one global scope and run in
// document order, so that order is load-bearing (see DASHBOARD_SOURCES in
// routes.rs).
//
// The shell (#1686) is the rail (views and the search box), the project
// chips, and hash routes: `#<view>` or `#<view>-<arg>` (parseRoute in
// logic.js). The hash is the one source of the current view; links set it,
// and `hashchange` applies it.
"use strict";

/** Each view's screen, side list, and whether it honours the project chip.
 * A view whose slice has not shipped shows the old screen or a note. */
const SCREENS = {
  today: { main: todayView, byProject: true },
  search: { main: searchView, side: searchSide, byProject: true },
  // No entity open: the constellation (#1315), which reads the project chip.
  explore: { main: () => (S.arg ? entityView() : skyView()), side: entitySide, byProject: () => !S.arg },
  timeline: { main: timelineView, side: timelineSide, byProject: true },
  decisions: { main: decisionsView, byProject: true },
  questions: { main: questionsView, byProject: true },
  candidates: { main: candidatesView, byProject: true },
  wiki: { main: wikiView, side: wikiSide },
  sources: { main: dialogsView },
  admin: { main: adminView },
  item: { main: itemView },
};

// --- Routes -----------------------------------------------------------------

/** Go to a view: set the hash, or re-apply it when it is already there (a
 * second click on a wiki link reloads the page). */
function go(view, arg = "") {
  const hash = routeHash(view, arg);
  if (window.location.hash === hash) applyRoute();
  else window.location.hash = hash;
}

/** What each view reads the first time it is shown (#1728). Views that load
 * themselves from their render (Timeline, Decisions, Questions, Candidates, Explore's
 * sky) and Today and Item (applyRoute) are not listed. Writes refresh
 * through loadMemories. */
const VIEW_LOADS = {
  search: () => { loadSearch(); loadSavedSearches(); loadEntities(); },
  explore: () => loadEntities(),
  wiki: () => loadWiki(),
  sources: () => loadDialogs(),
  admin: () => { loadSavedSearches(); loadProjects(); loadReminders(); },
};
/** The statistics panels a view reads; asked for on every visit, so a failed
 * read is retried (ensurePanels skips what is loaded). */
const VIEW_PANELS = { search: ["stats"], admin: PANEL_KEYS };
const viewsLoaded = new Set();
function loadViewOnce(view) {
  if (VIEW_PANELS[view]) ensurePanels(VIEW_PANELS[view]);
  if (viewsLoaded.has(view) || !VIEW_LOADS[view]) return;
  viewsLoaded.add(view);
  VIEW_LOADS[view]();
}

/** Make `S` match the hash and load what its argument names. */
function applyRoute() {
  const { view, arg } = parseRoute(window.location.hash);
  if (view !== "admin" && adminKey) endAdminSession(); // leaving Admin ends its session
  S.view = view; S.arg = arg;
  if (view === "wiki") { if (arg) openWikiPage(arg); else S.wiki.current = null; }
  if (view === "explore") { if (arg) openEntity(arg); else S.ent.current = null; }
  if (view === "sources") { if (arg) openDialog(arg); else closeDialog(); }
  if (view === "item" && arg) loadItem(arg); // always fresh: it may have changed since
  if (view === "today") loadToday();
  loadViewOnce(view);
  render();
  const main = document.getElementById("main");
  if (main) main.scrollTop = 0;
}

// --- The rail ---------------------------------------------------------------

/** The count a view carries: compile backlog on Wiki, overdue on Today. */
function tabBadge(view) {
  if (view === "wiki" && S.wiki.status.pending_compile > 0) {
    return h("span", { class: "badge warn", title: "Raw memories not yet compiled" }, S.wiki.status.pending_compile);
  }
  if (view === "today" && S.rem.overdue > 0) return h("span", { class: "badge", title: "Overdue reminders" }, S.rem.overdue);
  return null;
}

const MAC = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);

/** The rail's search box is the memory query: typing searches, from any view. */
function railSearch() {
  const b = S.browse;
  return h("label", { class: "q" }, icon("search"),
    h("input", { type: "search", id: "search", k: "rail-q", value: b.q, placeholder: "Search memories", "aria-label": "Search memories",
      oninput: e => { b.q = e.target.value; if (S.view !== "search") go("search"); browseChanged(); } }),
    h("button", { class: "kbd", type: "button", onclick: openPalette, title: "Command palette", "aria-label": "Open the command palette" }, MAC ? "⌘K" : "Ctrl K"));
}

function rail() {
  // The total is the stats' when read, else the shared status's; blank until then.
  const count = S.mem.have.has("stats") ? S.mem.stats.total : (S.admin.status ? S.admin.status.memory_count : null);
  return h("header", { class: "top" },
    h("a", { class: "brand", href: routeHash("today") }, h("i", { "aria-hidden": "true" }), "remind-me",
      h("small", null, count == null ? "" : plural(count, "memory", "memories")),
      S.mem.loading && h("span", { role: "status", "aria-label": "Loading" }, spinner())),
    h("nav", { class: "views", "aria-label": "Views" }, NAV.map(n =>
      h("a", { href: routeHash(n.id), class: n.quiet ? "quiet" : null, "aria-current": S.view === n.id ? "page" : null }, n.label, tabBadge(n.id)))),
    railSearch(),
    h("div", { class: "quick" },
      h("button", { class: "q", type: "button", onclick: () => openModal({ kind: "import" }) }, icon("upload"), "Import"),
      h("button", { class: "primary", type: "button", onclick: () => openModal({ kind: "memory", memory: null }) }, icon("plus"), "Add")));
}

/** All projects, then each active one. Hidden until there is one to pick. */
function projectChips() {
  const names = activeProjects(S.proj.byStage);
  if (S.project && !names.includes(S.project)) names.unshift(S.project);
  if (!names.length) return null;
  const chip = (name, label) => h("button", { class: "pchip", type: "button", "aria-pressed": String(S.project === name), onclick: () => setProject(name) }, label);
  const screen = SCREENS[S.view];
  return h("div", { class: "chips-bar" },
    h("div", { class: "chips", role: "group", "aria-label": "Project" }, chip("", "All projects"), names.map(n => chip(n, n))),
    S.project && !(typeof screen.byProject === "function" ? screen.byProject() : screen.byProject) && h("span", { class: "meta scope", role: "status" }, "This screen shows every project"));
}

function shell() {
  const screen = SCREENS[S.view];
  return h("div", null, rail(), projectChips(),
    h("div", { class: "shell" }, screen.side && screen.side(), h("main", { id: "main" }, screen.main())));
}

// --- Rendering --------------------------------------------------------------

// Renders are coalesced to one per frame. The modal layer renders on its own
// so typing in a form does not rebuild the page behind it.
const appRoot = document.getElementById("app");
const modalRoot = document.getElementById("modal");
let pending = { app: false, modal: false, frame: 0 };
function schedule(which) {
  pending[which] = true;
  if (pending.frame) return;
  pending.frame = requestAnimationFrame(() => {
    const { app, modal } = pending;
    pending = { app: false, modal: false, frame: 0 };
    if (app) mount(appRoot, shell());
    if (modal) { mount(modalRoot, modalLayer()); syncPaletteScroll(); }
    // While a form, the palette or the key form is open, the page behind it
    // takes no focus or clicks, so Tab cannot leave an aria-modal dialog.
    appRoot.inert = !!(S.modal || S.palette || S.keyAsk);
  });
}
function render() { schedule("app"); schedule("modal"); }

/** Render now, not at the next frame: for page teardown, when no frame
 * comes before the page is frozen. */
function renderNow() {
  if (pending.frame) cancelAnimationFrame(pending.frame);
  pending = { app: false, modal: false, frame: 0 };
  mount(appRoot, shell());
  mount(modalRoot, modalLayer());
  appRoot.inert = !!(S.modal || S.palette || S.keyAsk);
}
function renderModal() { schedule("modal"); }

const typing = el => el && (el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName));

window.addEventListener("keydown", e => {
  if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
    e.preventDefault();
    if (S.palette) closePalette(); else if (!S.keyAsk) openPalette();
    return;
  }
  // "/" jumps to the search box, as on most sites, unless something is typed into.
  if (e.key === "/" && !typing(e.target) && !S.modal && !S.palette) {
    e.preventDefault();
    document.getElementById("search").focus();
    return;
  }
  if (e.key === "Escape" && !S.keyAsk) {
    if (S.palette) closePalette();
    else if (S.modal) closeModal();
  }
});

window.addEventListener("hashchange", applyRoute);
// A page kept in the back-forward cache keeps its memory and its DOM: as it
// goes, end the admin session, close an admin form (the admin key form holds
// what was typed) and render the signed-out Admin at once, so a restored
// page shows neither the key nor a just-issued one. On restore, render again.
const ADMIN_MODALS = new Set(["adminKey", "issueKey", "revokeKey", "revokeClient", "adminConfirm"]);
window.addEventListener("pagehide", () => {
  endAdminSession();
  if (S.modal && ADMIN_MODALS.has(S.modal.kind)) closeModal();
  renderNow();
});
window.addEventListener("pageshow", e => { if (e.persisted) renderNow(); });

// Pages and the compile backlog are also written from Claude sessions, so
// they re-read when the tab regains focus; an open compile brief does too,
// so a batch marked elsewhere does not linger as the current one.
window.addEventListener("focus", () => {
  if (S.view === "wiki") loadWiki();
  if (S.modal && S.modal.kind === "compile") compileRun(S.modal, false);
});

/** What every screen shares, read once at boot after the open screen's own
 * calls: the server status (the rail's count, Today's health line), the
 * project chips, and the rail's badges. */
function loadShared() {
  loadServerStatus();
  loadProjects(false);
  loadBadges();
}

/** The key page re-runs every loader the open screen has. */
function reloadAll() {
  viewsLoaded.clear();
  applyRoute();
  loadShared();
}

applyRoute();
render();
loadVersion();
loadShared();
