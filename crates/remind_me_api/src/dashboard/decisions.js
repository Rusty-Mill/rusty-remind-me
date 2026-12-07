// Dashboard: the Decisions screen (#1692). `#decisions` lists decisions in
// four groups from GET /api/decisions; `#decisions-actions` lists action
// items from GET /api/memories. Magenta marks only what waits on Nano: the
// due and contradicted groups.
//
// Review and resolve write through POST /api/memories/{id}/review and
// /resolve, the core paths remind_me_resolve uses (Nano, 2026-12-06).
//
// The pure functions come first and are unit-tested under Node
// (tests/dashboard_js/decisions.test.js); the screen below them renders only.
"use strict";

/** The groups in screen order. `waits`: the group waits on Nano. */
const DECISION_GROUPS = [
  { id: "due", label: "Due for review", waits: true },
  { id: "contradicted", label: "Contradicted", waits: true },
  { id: "open", label: "Open", waits: false },
  { id: "resolved", label: "Resolved", waits: false },
];

const REVIEW_CHOICES = [["held", "Held up"], ["revised", "Revised"], ["reverted", "Didn't hold up"]];
const RESOLVE_CHOICES = [["done", "Done"], ["carded", "Carded"], ["abandoned", "Abandoned"], ["reverted", "Reverted"], ["superseded", "Superseded"]];

/** The API path for the decisions of `project` ("" is every project),
 * resolved ones included so the Resolved group and chains are whole. */
function decisionsPath(project) {
  return "/decisions?include_resolved=1" + (project ? "&project=" + encodeURIComponent(project) : "");
}

/** The API path for the action items of `project`. */
function actionItemsPath(project) {
  return "/memories?memory_type=action_item&limit=100" + (project ? "&project=" + encodeURIComponent(project) : "");
}

/** How many decisions wait on Nano. */
const waitingCount = counts => (counts ? (counts.due || 0) + (counts.contradicted || 0) : 0);

/** `decisions` by group: due oldest review date first, the rest as listed
 * (newest first from the API). */
function groupDecisions(decisions) {
  const out = { due: [], contradicted: [], open: [], resolved: [] };
  for (const d of decisions || []) (out[d.group] || out.open).push(d);
  const due = d => Date.parse(d.review_due) || Infinity;
  out.due.sort((a, b) => due(a) - due(b));
  return out;
}

/** What a decision's review state says, in words; colour never carries it alone. */
function reviewLabel(d) {
  const day = d.review_due ? formatDay(d.review_due) : "";
  switch (d.review_state) {
    case "due": return "Review due " + day;
    case "pending": return "Review " + day;
    case "held": return "Held up";
    case "revised": return "Revised";
    case "reverted": return "Didn't hold up";
    case "low_stakes": return "Low stakes";
    case "closed": return "Closed";
    default: return "No review date";
  }
}

/** The short name a decision goes by: its D-number, else the start of its id. */
const decisionName = d => (d && d.decision_ref) || (d && d.id ? d.id.slice(0, 12) : "");

/** The request that records `field` (`review` or `outcome`) as `value` on
 * memory `id`, with an optional note: `{path, body}` for `api`. */
function writeRequest(id, field, value, note = "") {
  const body = { [field]: value };
  if (note.trim()) body.note = note.trim();
  return { path: "/memories/" + encodeURIComponent(id) + (field === "review" ? "/review" : "/resolve"), body };
}

/** One action item as the tab shows it: owner, due and status from its
 * metadata; `outcome` wins over a stored status, since it closes the item. */
function actionItem(m, now = Date.now()) {
  const md = m.metadata || {};
  const str = v => (typeof v === "string" && v.trim() ? v.trim() : "");
  const status = m.outcome || str(md.status) || "open";
  const due = str(md.due);
  const open = !m.outcome && !["done", "closed", "abandoned"].includes(status);
  return { id: m.id, text: m.content, project: m.project || "", owner: str(md.owner), due, status, open, overdue: open && !!due && isPast(due, now) };
}

/** Action items open first, by due date (none last), then closed ones. Only
 * rows typed as action items count, whatever the server filtered. */
function actionItems(memories, now = Date.now()) {
  const due = it => Date.parse(it.due) || Infinity;
  return (memories || []).filter(m => m.memory_type === "action_item").map(m => actionItem(m, now))
    .sort((a, b) => (b.open - a.open) || (due(a) - due(b)));
}

/** Whether a page of GET /api/memories holds every action item: false when
 * the server ignored the type filter (a row of another type came back) or
 * more pages remain. Then the tab says it shows only part. */
function actionItemsComplete(page) {
  if (!page || !Array.isArray(page.memories)) return false;
  return !page.has_more && page.memories.every(m => m.memory_type === "action_item");
}

if (typeof module !== "undefined") {
  const L = require("./logic.js");
  // The page shares one scope; under Node, logic.js's helpers come in here.
  globalThis.formatDay = L.formatDay;
  globalThis.isPast = L.isPast;
  module.exports = { DECISION_GROUPS, decisionsPath, actionItemsPath, waitingCount, groupDecisions, reviewLabel, decisionName, writeRequest, actionItem, actionItems, actionItemsComplete };
}

// --- State and loading ------------------------------------------------------

/** The screen's own state: what was loaded for which project, the group
 * filter, and the open action panel `{id, field, value}`. */
const DEC = { key: null, loading: false, error: null, data: null, items: null, itemsComplete: true, itemsError: null, group: "", panel: null };

let decisionsTicket = 0;
/** Load decisions and action items for the chip's project, unless already
 * loaded for it. `force` reloads. Only the latest request may land. */
async function loadDecisions(force = false) {
  const key = S.project;
  if (!force && DEC.key === key) return;
  const ticket = ++decisionsTicket;
  DEC.key = key; DEC.loading = true; DEC.error = null; DEC.itemsError = null;
  render();
  const [decisions, items] = await Promise.allSettled([api(decisionsPath(key)), api(actionItemsPath(key))]);
  if (ticket !== decisionsTicket) return;
  if (decisions.status === "fulfilled" && decisions.value && decisions.value.counts) DEC.data = decisions.value;
  else DEC.error = "Could not load decisions" + errorText(decisions);
  if (items.status === "fulfilled" && items.value && Array.isArray(items.value.memories)) {
    DEC.items = items.value.memories;
    DEC.itemsComplete = actionItemsComplete(items.value);
  }
  else DEC.itemsError = "Could not load action items" + errorText(items);
  DEC.loading = false;
  render();
}

const errorText = r => (r.status === "rejected" ? ": " + r.reason : r.value && r.value.error ? ": " + r.value.error : ".");

// --- The screen -------------------------------------------------------------

function decisionsView() {
  loadDecisions();
  const tab = S.arg === "actions" ? "actions" : "decisions";
  const counts = DEC.data ? DEC.data.counts : null;
  const items = actionItems(DEC.items);
  const waiting = waitingCount(counts);
  return h("div", null,
    h("div", { class: "head" },
      h("div", null, h("h2", null, "Decisions"),
        counts && h("p", { class: "meta", style: "margin:2px 0 0" },
          waiting ? h("b", { class: "dec-mag" }, plural(waiting, "decision") + " waiting on you") : "Nothing waits on you",
          )),
      h("button", { type: "button", onclick: () => loadDecisions(true), disabled: DEC.loading }, DEC.loading && spinner(), "Refresh")),
    h("nav", { class: "subnav", "aria-label": "Decisions tabs" },
      h("a", { href: routeHash("decisions"), "aria-current": tab === "decisions" ? "page" : null }, "Decisions", counts && " (" + DECISION_GROUPS.reduce((n, g) => n + counts[g.id], 0) + ")"),
      h("a", { href: routeHash("decisions", "actions"), "aria-current": tab === "actions" ? "page" : null }, "Action items", DEC.items && " (" + items.filter(i => i.open).length + (DEC.itemsComplete ? "" : "+") + " open)")),
    tab === "actions" ? actionItemsTab(items) : decisionsTab());
}

function decisionsTab() {
  if (DEC.error) return note("err", DEC.error);
  if (!DEC.data) return h("div", { role: "status" }, spinner(), " Loading decisions");
  const { counts, decisions } = DEC.data;
  const groups = groupDecisions(decisions);
  const byId = new Map(decisions.map(d => [d.id, d]));
  const shown = DECISION_GROUPS.filter(g => !DEC.group || DEC.group === g.id);
  const waits = shown.filter(g => g.waits), rest = shown.filter(g => !g.waits);
  return h("div", null,
    h("div", { class: "dec-strip", role: "group", "aria-label": "Show one group" }, DECISION_GROUPS.map(g =>
      h("button", { type: "button", class: "dec-cell" + (g.waits ? " wait" : ""), "aria-pressed": String(DEC.group === g.id),
        title: DEC.group === g.id ? "Show every group" : "Show only " + g.label.toLowerCase(),
        onclick: () => { DEC.group = DEC.group === g.id ? "" : g.id; render(); } },
        h("span", null, g.label, g.waits && h("small", null, "waits on you")), h("b", null, counts[g.id])))),
    !decisions.length && empty("No decisions yet", S.project ? "None recorded in " + S.project + "." : "Decisions saved to remind-me show here."),
    waits.length > 0 && waits.some(g => groups[g.id].length) && h("section", { class: "dec-waits", "aria-label": "Waiting on you" },
      h("h3", null, "Waiting on you"),
      waits.map(g => groupSection(g, groups[g.id], byId))),
    rest.map(g => groupSection(g, groups[g.id], byId)));
}

function groupSection(g, list, byId) {
  if (!list.length) return DEC.group === g.id ? empty("No " + g.label.toLowerCase() + " decisions", "") : null;
  const body = h("div", { class: "stack tight" }, list.map(d => decisionTicket(d, byId)));
  const title = [g.label, h("span", { class: "meta" }, " " + list.length)];
  if (g.id === "resolved" && DEC.group !== "resolved") {
    return h("details", { class: "dec-group" }, h("summary", null, h("h4", null, title)), body);
  }
  return h("section", { class: "dec-group" }, h("h4", null, title), body);
}

/** A linked mention of another decision: its name and the start of what it says. */
function decisionLink(id, byId) {
  const d = byId.get(id);
  return h("a", { href: routeHash("item", id), title: "Open this decision" },
    decisionName(d) || id, d && d.decision_ref ? " " + truncate(d.content, 70) : "");
}

function decisionTicket(d, byId) {
  const waits = d.group === "due" || d.group === "contradicted";
  const chain = (label, ids) => ids.length > 0 && h("div", { class: "dec-chain" }, h("span", { class: "lbl" }, label), ids.map(id => decisionLink(id, byId)));
  return h("article", { class: "dec-t", "data-g": d.group },
    h("div", { class: "row" },
      h("a", { class: "dec-ref", href: routeHash("item", d.id), title: "Open this decision" }, decisionName(d)),
      d.project && h("span", { class: "meta" }, d.project),
      d.date && h("span", { class: "meta" }, formatDay(d.date + "T12:00:00Z")),
      d.tag && h("span", { class: "pill" }, d.tag),
      h("span", { class: "chip " + (d.review_state === "due" ? "wait" : "plain") }, reviewLabel(d)),
      d.outcome && h("span", { class: "chip plain" }, "Resolved: " + d.outcome)),
    h("p", { class: "dec-s" }, d.content),
    d.rationale && h("p", { class: "dec-why" }, h("b", null, "Why: "), d.rationale),
    chain("Replaces", d.supersedes),
    chain("Replaced by", d.superseded_by ? [d.superseded_by] : []),
    chain("May contradict", d.conflicts),
    (d.answers || []).length > 0 && h("div", { class: "dec-chain" }, h("span", { class: "lbl" }, "Answers"),
      d.answers.map(q => h("a", { href: routeHash("item", q.id), title: "Open this question" }, q.ref || q.id.slice(0, 12)))),
    d.group !== "resolved" && actionBar(d, waits));
}

/** Review and Resolve: pick an answer, add a note if wanted, save. */
function actionBar(d, waits) {
  const p = DEC.panel && DEC.panel.id === d.id ? DEC.panel : null;
  const toggle = field => { DEC.panel = p && p.field === field ? null : { id: d.id, field, value: "", note: "", busy: false, error: null }; render(); };
  const choices = p && (p.field === "review" ? REVIEW_CHOICES : RESOLVE_CHOICES);
  return h("div", { class: "dec-acts" },
    h("div", { class: "row" },
      h("button", { type: "button", class: waits && d.group === "due" ? "dec-wait-btn" : null, "aria-expanded": String(!!p && p.field === "review"), onclick: () => toggle("review") }, "Review"),
      h("button", { type: "button", "aria-expanded": String(!!p && p.field === "outcome"), onclick: () => toggle("outcome") }, "Resolve")),
    p && h("form", { class: "dec-panel", onsubmit: e => { e.preventDefault(); saveDecision(p); } },
      h("div", { class: "seg", role: "group", "aria-label": p.field === "review" ? "Did it hold up?" : "Outcome" }, choices.map(([value, label]) =>
        h("button", { type: "button", "aria-pressed": String(p.value === value), onclick: () => { p.value = value; render(); } }, label))),
      h("label", null, h("span", { class: "lbl" }, "Note (optional)"),
        h("input", { k: "dec-note-" + d.id, value: p.note, oninput: e => { p.note = e.target.value; } })),
      p.error && note("err", p.error),
      h("div", { class: "row" },
        h("button", { class: "primary", type: "submit", disabled: !p.value || p.busy }, p.busy && spinner(), p.field === "review" ? "Save review" : "Resolve"),
        h("button", { type: "button", onclick: () => { DEC.panel = null; render(); } }, "Cancel"))));
}

/** Write the panel's answer, then reload the screen so the decision moves group. */
async function saveDecision(p) {
  if (!p.value || p.busy) return;
  p.busy = true; p.error = null; render();
  const { path, body } = writeRequest(p.id, p.field, p.value, p.note);
  try {
    const res = await api(path, { method: "POST", body });
    if (res && res.error) throw new Error(res.error);
    if (DEC.panel === p) DEC.panel = null;
    await loadDecisions(true);
  } catch (e) {
    p.busy = false; p.error = "Not saved: " + (e.message || e); render();
  }
}

function actionItemsTab(items) {
  if (DEC.itemsError) return note("err", DEC.itemsError);
  if (!DEC.items) return h("div", { role: "status" }, spinner(), " Loading action items");
  const partial = !DEC.itemsComplete && note("warn", "Some action items may be missing: this shows the ones in a single page of 100 memories. A complete list needs the action-item filter on the memory list (card #1687).");
  if (!items.length) return h("div", null, partial, empty("No action items" + (DEC.itemsComplete ? "" : " found"), S.project ? "None recorded in " + S.project + "." : "Action items saved to remind-me show here."));
  return h("div", { class: "stack" }, partial, h("div", { class: "table-wrap" }, h("table", { class: "dec-items" },
    h("thead", null, h("tr", null, ["Action", "Owner", "Due", "Status"].map(t => h("th", { scope: "col" }, t)))),
    h("tbody", null, items.map(it => h("tr", { class: it.open ? null : "done" },
      h("td", null, h("a", { href: routeHash("item", it.id) }, truncate(it.text, 160)), it.project && h("div", { class: "meta" }, it.project)),
      h("td", null, it.owner || h("span", { class: "meta" }, "None")),
      h("td", null, it.due ? [formatDay(it.due), it.overdue && h("span", { class: "chip due" }, "Overdue")] : h("span", { class: "meta" }, "None")),
      h("td", null, it.status)))))));
}
