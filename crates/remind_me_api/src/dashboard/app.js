// Dashboard: the shell and the boot. Loads last: it calls into every file
// above it. The page's <script> blocks share one global scope and run in
// document order, so that order is load-bearing (see DASHBOARD_SOURCES in
// routes.rs).
"use strict";

const VIEWS = [
  ["browse", "Browse", browseView, browseSide],
  ["stats", "Stats", statsView],
  ["wiki", "Wiki", wikiView, wikiSide],
  ["entities", "Entities", entityView, entitySide],
  ["projects", "Projects", projectsView],
  ["reminders", "Reminders", remindersView],
  ["searches", "Searches", searchesView],
  ["dialogs", "Dialogs", dialogsView],
];

/** The count a tab carries: compile backlog on Wiki, overdue on Reminders.
 * Overdue shows from every view because nothing delivered those. */
function tabBadge(view) {
  if (view === "wiki" && S.wiki.status.pending_compile > 0) {
    return h("span", { class: "badge warn", title: "Raw memories not yet compiled" }, S.wiki.status.pending_compile);
  }
  if (view === "reminders" && S.rem.overdue > 0) return h("span", { class: "badge", title: "Overdue reminders" }, S.rem.overdue);
  return null;
}

function topBar() {
  const st = S.mem.stats;
  return h("header", { class: "top" },
    h("div", { class: "brand" }, icon("brain"), "Remind Me",
      h("small", null, (st.total || 0) + " memories" + (st.db_path ? " · " + st.db_path.replace(/.*\//, "~/") : "") + (S.version ? " · v" + S.version : "")),
      S.mem.loading && h("span", { role: "status", "aria-label": "Loading" }, spinner())),
    h("nav", { class: "views", "aria-label": "Views" }, VIEWS.map(([v, label]) =>
      h("button", { type: "button", "aria-current": S.view === v ? "page" : null, onclick: () => { S.view = v; render(); } }, label, tabBadge(v)))),
    h("div", { class: "quick" },
      h("button", { class: "q", type: "button", onclick: () => openModal({ kind: "import" }) }, icon("upload"), "Import"),
      h("button", { class: "primary", type: "button", onclick: () => openModal({ kind: "memory", memory: null }) }, icon("plus"), "Add")));
}

function shell() {
  const [, , main, side] = VIEWS.find(([v]) => v === S.view);
  return h("div", null, topBar(), h("div", { class: "shell" }, side && side(), h("main", { id: "main" }, main())));
}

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
    if (modal) mount(modalRoot, modalLayer());
  });
}
function render() { schedule("app"); schedule("modal"); }
function renderModal() { schedule("modal"); }

window.addEventListener("keydown", e => {
  if ((e.metaKey || e.ctrlKey) && e.key === "k") {
    e.preventDefault();
    S.view = "browse"; render();
    requestAnimationFrame(() => { const box = document.getElementById("search"); if (box) box.focus(); });
  }
  if (e.key === "Escape" && S.modal && !S.keyAsk) closeModal();
});

// Pages and the compile backlog are also written from Claude sessions, so
// they re-read when the tab regains focus; an open compile brief does too,
// so a batch marked elsewhere does not linger as the current one.
window.addEventListener("focus", () => {
  loadWiki();
  if (S.modal && S.modal.kind === "compile") compileRun(S.modal, false);
});

render();
loadVersion();
loadMemories();
loadWiki();
loadEntities();
loadReminders();
loadSavedSearches();
loadProjects();
loadDialogs();
