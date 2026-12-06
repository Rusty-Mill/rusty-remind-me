// Dashboard: the Search screen (#1689), mockup A's #search. The rail's box
// holds the query; filter chips under the heading narrow it, each removable
// (project, category, tags, entity, type, writer, date: D237); results are
// StretchText cards opened at Summary (Facts when there is none), 20 a page; the side
// lists categories, this page's counts and saved searches.
//
// Its loader and screen state live here. The query and chips stay in
// `S.browse`, because the rail, the palette and every tag pill write them.
// The pure parts are search_logic.js (`SL`).
"use strict";

const SRS = {
  page: { memories: [], total: 0, offset: 0, message: "" },
  loading: false,
  error: null,
  open: {},     // memory id -> { level, found, loading, error }: a card's ladder
  adding: null, // the open "Add filter" form, { kind, value }
};

const searchFilters = () => {
  const b = S.browse;
  return { category: b.category, tags: b.tags, entity: b.entity, since: b.since, until: b.until, writer: b.writer, type: b.type };
};

let searchTicket = 0;
/** The current page for the query, chips and project chip. Only the latest
 * request lands. */
async function loadSearch() {
  const b = S.browse, ticket = ++searchTicket;
  const path = SL.request(b.q, searchFilters(), S.project, b.offset);
  SRS.loading = true; render();
  try {
    const d = await api(path);
    if (ticket !== searchTicket) return;
    if (d.error) { SRS.error = d.error; SRS.page = { memories: [], total: 0, offset: 0, message: "" }; }
    else { SRS.error = null; SRS.page = { memories: d.memories || [], total: d.total || 0, offset: d.offset || 0, message: d.message || "" }; }
  } catch (e) {
    if (ticket !== searchTicket) return;
    SRS.error = "Could not search: " + e.message;
  }
  SRS.loading = false; render();
}

/** New chips (and optionally a new query): back to the first page. */
function setSearch(filters, q = S.browse.q) {
  Object.assign(S.browse, filters, { q, offset: 0 });
  if (S.view !== "search") go("search");
  loadSearch();
}

function setSearchOffset(offset) {
  S.browse.offset = offset;
  loadSearch();
  const main = document.getElementById("main");
  if (main) main.scrollTop = 0;
}

/** Take a chip off. The project chip is the shell's, shared by every screen. */
function removeChip(c) {
  if (c.key === "project") { setProject(""); return; }
  setSearch(SL.withoutChip(searchFilters(), c.key, c.value));
}

/** A card's depth changed: keep it, and load its capture's dialog and
 * summary the first time, so a page of results costs one request. */
async function setRung(m, level) {
  const o = SRS.open[m.id] || (SRS.open[m.id] = { level, found: null, loading: false, error: null });
  o.level = level;
  if (o.found || o.loading || !captureOf(m)) return;
  o.loading = true; render();
  try { o.found = await readLadder(m); } catch (e) { o.error = "Could not load the original: " + e.message; o.found = {}; }
  o.loading = false; render();
}

/** A saved search, run: its query, chips and project on this screen, paged. */
function runSaved(saved) {
  const { q, filters, project } = SL.fromSaved(saved);
  SRS.adding = null;
  Object.assign(S.browse, filters, { q, offset: 0 });
  if (S.view !== "search") go("search");
  if (project !== S.project) setProject(project); else loadSearch();
}

// --- Result cards -------------------------------------------------------------

/** The rungs a card shows. Before its capture is read, a rung that needs it
 * says so rather than claiming there is nothing. */
function resultRungs(m, o) {
  const rungs = memoryLadder(m, (o && o.found) || {});
  if (!captureOf(m) || (o && o.found)) return rungs;
  const wait = o && o.loading ? "loading…" : "not loaded yet; choose this rung to load it.";
  return rungs.map((r, i) => (i > 0 && r.missing ? { ...r, missing: wait } : r));
}

function resultCard(m) {
  const o = SRS.open[m.id];
  const meta = SL.resultMeta(m);
  const rungs = resultRungs(m, o);
  const level = o ? o.level : ladderStart(rungs);
  return h("article", { class: "mem res", "aria-label": truncate(rungs[0].text || m.id, 80) },
    h("div", { class: "row" },
      catBadge(m.category),
      h("span", { class: "meta" }, meta.kind),
      h("span", { class: "meta res-by" }, [meta.writer, meta.surface, formatWhen(meta.at)].filter(Boolean).join(" · ")),
      h("a", { class: "btn res-open", href: routeHash("item", m.id), title: "Open " + m.id }, "Open")),
    o && o.error && note("err", o.error),
    stretchText(rungs, { level, key: "sr-" + m.id, label: "Reading depth", onLevel: n => setRung(m, n) }),
    (m.tags || []).length > 0 && h("div", { class: "row", style: "gap:4px;margin-top:8px" },
      m.tags.map(t => tagPill(t, () => setSearch(SL.withChip(searchFilters(), "tags", t))))));
}

// --- Chips --------------------------------------------------------------------

function chipRow(f) {
  const chips = SL.chips(f, S.project);
  return h("div", { class: "facets", role: "group", "aria-label": "Filters" },
    chips.map(c => h("span", { class: "fchip" }, c.label,
      h("button", { class: "x", type: "button", onclick: () => removeChip(c), "aria-label": "Remove filter " + c.label }, icon("x")))),
    h("button", { class: "fchip add", type: "button", "aria-expanded": String(!!SRS.adding),
      onclick: () => { SRS.adding = SRS.adding ? null : { kind: "category", value: "" }; render(); } }, icon("plus"), "Filter"),
    chips.length > 0 && h("button", { class: "link", type: "button",
      onclick: () => { if (S.project) setProject(""); setSearch(SL.emptyFilters()); } }, "Clear all"));
}

/** The memory types a type chip can name (kinds::MemoryKind). */
const MEMORY_TYPES = ["decision", "action_item", "preference", "fact", "reference", "insight", "learning", "blocker",
  "work_log", "dead_end", "question", "unclassified"];
/** The writer kinds; a model or importer by id is typed. */
const WRITERS = ["human", "model", "hook", "unknown"];

const CHIP_KINDS = [["project", "Project"], ["category", "Category"], ["tags", "Tag"], ["entity", "Entity"], ["type", "Type"], ["writer", "Writer"], ["when", "Date"]];

/** The value control for a new chip of `kind`: a list where the values are
 * known, else a text box with suggestions. */
function chipValue(a) {
  const pick = {
    category: Object.keys(S.mem.stats.categories || {}).map(c => [c, c]),
    type: MEMORY_TYPES.map(t => [t, t]),
    when: SL.WHEN.map(([id, label]) => [id, label]),
  }[a.kind];
  if (pick) {
    return h("select", { k: "sr-add-v", "aria-label": "Value", onchange: e => { a.value = e.target.value; } },
      h("option", { value: "" }, "Choose…"),
      pick.map(([v, label]) => h("option", { value: v, selected: a.value === v }, label)));
  }
  const hints = { project: activeProjects(S.proj.byStage), entity: S.ent.list.map(e => e.name), writer: WRITERS }[a.kind];
  return h("div", null,
    h("input", { k: "sr-add-v", "aria-label": "Value", value: a.value, list: hints ? "sr-hints" : null,
      placeholder: { project: "a project's name", entity: "an entity's name", writer: "human, model:<id>, hook…", tags: "a tag" }[a.kind],
      oninput: e => { a.value = e.target.value; } }),
    hints && h("datalist", { id: "sr-hints" }, hints.map(v => h("option", { value: v }))));
}

function addChipForm(f) {
  const a = SRS.adding;
  const add = e => {
    e.preventDefault();
    if (!a.value.trim()) return;
    SRS.adding = null;
    // The project is the shell's chip, shared by every screen.
    if (a.kind === "project") setProject(a.value.trim()); else setSearch(SL.withChip(f, a.kind, a.value));
  };
  return h("form", { class: "row addchip", onsubmit: add, "aria-label": "Add a filter" },
    h("select", { k: "sr-add-k", "aria-label": "Filter by", onchange: e => { a.kind = e.target.value; a.value = ""; render(); } },
      CHIP_KINDS.map(([k, label]) => h("option", { value: k, selected: a.kind === k }, label))),
    h("div", { class: "grow" }, chipValue(a)),
    h("button", { class: "primary", type: "submit" }, "Add"),
    h("button", { type: "button", onclick: () => { SRS.adding = null; render(); } }, "Cancel"));
}

// --- The screen ---------------------------------------------------------------

function saveButtons(q, f) {
  const query = String(q).trim();
  const open = watch => openModal({ kind: "saveSearch", initial: {
    query, category: f.category, tags: f.tags, watch, extra: SL.savedInput("", q, f, S.project, watch),
    note: SL.chips(f, S.project).filter(c => !["category", "tags"].includes(c.key)).map(c => c.label).join(", ") } });
  const why = query ? null : "Type a query first";
  return h("div", { class: "row" },
    // Disabled rather than hidden while there is nothing to save yet.
    h("button", { type: "button", disabled: !query, title: why || "Save this query and its filters", onclick: () => open(false) }, icon("bookmark"), "Save search"),
    h("button", { type: "button", disabled: !query, title: why || "Save it and report memories that match it later", onclick: () => open(true) }, icon("clock"), "Watch for new matches"));
}

function pager(p) {
  const count = p.memories.length;
  if (!(p.offset > 0 || p.offset + count < p.total)) return null;
  return h("nav", { class: "row pager", "aria-label": "Pages" },
    h("button", { type: "button", disabled: p.offset === 0, onclick: () => setSearchOffset(Math.max(0, p.offset - SL.PAGE)) }, "← Previous"),
    h("span", { class: "meta" }, SL.pageLabel(p.total, p.offset, count)),
    h("button", { type: "button", disabled: p.offset + count >= p.total, onclick: () => setSearchOffset(p.offset + SL.PAGE) }, "Next →"));
}

function searchView() {
  const b = S.browse, f = searchFilters(), p = SRS.page, q = b.q.trim();
  const filtered = SL.narrowed(b.q, f, S.project);
  return h("div", null,
    h("div", { class: "head" },
      h("div", null,
        h("h2", { class: "title" }, q ? "Results for \u201c" + q + "\u201d" : "Memories"),
        h("div", { class: "meta", role: "status" }, SRS.loading ? "Searching…" : SL.pageLabel(p.total, p.offset, p.memories.length))),
      saveButtons(b.q, f)),
    chipRow(f),
    SRS.adding && addChipForm(f),
    SRS.error && note("err", SRS.error),
    p.message && note("info", p.message),
    h("div", { class: "stack", style: "margin-top:12px" }, p.memories.map(resultCard),
      !SRS.loading && !SRS.error && p.memories.length === 0 &&
        empty(filtered ? "No memories match" : "No memories yet", filtered ? "Try another query or take a filter off." : "Add one, or import a chat history.")),
    pager(p));
}

// --- The side -----------------------------------------------------------------

/** One facet: each value with its count; a value with a chip `key` is a
 * button that adds it. */
function facetList(label, rows, key) {
  return rows.length > 0 && [h("dt", null, label), h("dd", { class: "row", style: "gap:4px" }, rows.map(([v, text, n]) => key
    ? h("button", { class: "pill", type: "button", title: "Filter by " + text, onclick: () => setSearch(SL.withChip(searchFilters(), key, v)) }, text + " " + n)
    : h("span", { class: "pill" }, text + " " + n)))];
}

function searchSide() {
  const b = S.browse, stats = S.mem.stats, fc = SL.facets(SRS.page.memories);
  const pick = c => setSearch({ ...searchFilters(), category: b.category === c ? "" : c });
  return h("aside", { class: "side" },
    h("span", { class: "lbl" }, "Categories"),
    h("div", { class: "stack tight", style: "margin-bottom:18px" },
      Object.keys(stats.categories || {}).map(c =>
        h("button", { class: "sidebtn", type: "button", "aria-pressed": String(b.category === c), onclick: () => pick(c) }, c, h("span", { class: "n" }, stats.categories[c])))),
    SRS.page.memories.length > 0 && h("div", { style: "margin-bottom:18px" },
      h("span", { class: "lbl" }, "On this page"),
      h("dl", { class: "fdl" }, facetList("Type", fc.type, "type"), facetList("Writer", fc.writer, "writer"), facetList("Surface", fc.surface))),
    h("span", { class: "lbl" }, "Saved searches"),
    S.ss.error && h("div", { class: "meta" }, S.ss.error),
    h("div", { class: "stack tight", style: "margin-bottom:18px" },
      S.ss.list.map(x => h("button", { class: "sidebtn", type: "button", title: "Run " + x.name, onclick: () => runSaved(x) },
        h("span", null, x.name, h("span", { class: "sub" }, x.query)), x.watch && h("span", { class: "meta" }, "watching"))),
      !S.ss.loading && S.ss.list.length === 0 && h("div", { class: "meta" }, "None yet. Save a search to run it again.")),
    h("span", { class: "lbl" }, "Popular tags"),
    h("div", { class: "row", style: "gap:4px" }, topTags(stats.tags, 15).map(([t]) => tagPill(t, () => setSearch(SL.withChip(searchFilters(), "tags", t))))));
}
