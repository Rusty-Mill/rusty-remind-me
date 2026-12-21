// Dashboard: the Candidates screen (card #1878, D1192). `#candidates` lists
// the decisions and questions a scheduled run found in saved sessions and
// held back, from GET /api/candidates: what Nano said first, then what the
// run only inferred. Read-only: keeping or dropping is the human-tier CLI
// (`rusty-remind-me candidates keep|drop`), so each ticket shows the command.
//
// The pure functions come first and are unit-tested under Node
// (tests/dashboard_js/candidates.test.js); the screen below them renders only.
"use strict";

/** The groups in screen order. `waits`: the group waits on Nano. */
const CANDIDATE_GROUPS = [
  { id: "stated", label: "Stated", note: "from your own words", waits: true },
  { id: "inferred", label: "Inferred", note: "not shown to be your words", waits: false },
];

/** The API path for the candidates of `project` ("" is every project). */
function candidatesPath(project) {
  return "/candidates" + (project ? "?project=" + encodeURIComponent(project) : "");
}

/** `list` by basis, in the order the API sent them; anything not stated is inferred. */
function groupCandidates(list) {
  const out = { stated: [], inferred: [] };
  for (const c of list || []) (c.basis === "stated" ? out.stated : out.inferred).push(c);
  return out;
}

/** The command that keeps a candidate; the person names where they said it. */
const keepCommand = c => "rusty-remind-me candidates keep " + shellQuote(c.id) + " 'where you decided it'";

/** The command that drops a candidate. */
const dropCommand = c => "rusty-remind-me candidates drop " + shellQuote(c.id) + " 'why'";

/** What kind of record keeping it would make. */
const candidateKind = c => (c.kind === "question" ? "Question" : "Decision");

/** How long ago the run found it, in whole days: "today", "1 day ago". */
function candidateAge(c, now = Date.now()) {
  const at = Date.parse(c.found_at);
  if (!Number.isFinite(at)) return "";
  const days = Math.max(0, Math.floor((now - at) / 86400000));
  return days === 0 ? "today" : plural(days, "day") + " ago";
}

// --- State and loading ------------------------------------------------------

/** The screen's own state, shaped like the Questions screen's. */
const CS = { key: null, loading: false, error: null, data: null, dataKey: null, group: "" };

/** The payload to show for `project`: only one loaded for it. */
const shownCandidates = (cs, project) => (cs.data && cs.dataKey === project ? cs.data : null);

/** The load error to show for `project`, if the last request was for it. */
const candidatesError = (cs, project) => (cs.key === project ? cs.error : null);

let candidatesTicket = 0;
/** Load candidates for the chip's project, unless already loaded for it.
 * `force` reloads. Only the latest request may land. */
async function loadCandidates(force = false) {
  const key = S.project;
  if (!force && CS.key === key) return;
  const ticket = ++candidatesTicket;
  CS.key = key; CS.loading = true; CS.error = null;
  render();
  let res = null, error = "";
  try { res = await api(candidatesPath(key)); } catch (e) { error = ": " + (e.message || e); }
  if (ticket !== candidatesTicket) return;
  if (res && res.counts) { CS.data = res; CS.dataKey = key; }
  else {
    CS.data = null; CS.dataKey = null;
    CS.error = "Could not load candidates" + (error || (res && res.error ? ": " + res.error : "."));
  }
  CS.loading = false;
  render();
}

// --- The screen -------------------------------------------------------------

function candidatesView() {
  loadCandidates();
  const data = shownCandidates(CS, S.project);
  const counts = data ? data.counts : null;
  return h("div", null,
    h("div", { class: "head" },
      h("div", null, h("h2", null, "Candidates"),
        counts && h("p", { class: "meta", style: "margin:2px 0 0" },
          counts.stated ? h("b", { class: "dec-mag" }, plural(counts.stated, "candidate") + " from your words waiting") : "Nothing from your own words is waiting")),
      h("button", { type: "button", onclick: () => loadCandidates(true), disabled: CS.loading }, CS.loading && spinner(), "Refresh")),
    candidatesBody(data));
}

function candidatesBody(data) {
  const error = candidatesError(CS, S.project);
  if (error) return note("err", error);
  if (!data) return h("div", { role: "status" }, spinner(), " Loading candidates");
  const { counts, candidates } = data;
  const groups = groupCandidates(candidates);
  const shown = CANDIDATE_GROUPS.filter(g => !CS.group || CS.group === g.id);
  return h("div", null,
    h("div", { class: "dec-strip", role: "group", "aria-label": "Show one group" }, CANDIDATE_GROUPS.map(g =>
      h("button", { type: "button", class: "dec-cell" + (g.waits ? " wait" : ""), "aria-pressed": String(CS.group === g.id),
        title: CS.group === g.id ? "Show every group" : "Show only " + g.label.toLowerCase(),
        onclick: () => { CS.group = CS.group === g.id ? "" : g.id; render(); } },
        h("span", null, g.label, h("small", null, g.note)), h("b", null, counts[g.id])))),
    !candidates.length && empty("No candidates held", S.project ? "None held in " + S.project + "." : "Candidates the daily run finds show here."),
    shown.map(g => candidateGroup(g, groups[g.id])));
}

function candidateGroup(g, list) {
  if (!list.length) return CS.group === g.id ? empty("No " + g.label.toLowerCase() + " candidates", "") : null;
  const cls = "dec-group" + (g.waits ? " dec-waits" : "");
  return h("section", { class: cls, "aria-label": g.label },
    h("h4", null, [g.label, h("span", { class: "meta" }, " " + list.length)]),
    h("div", { class: "stack tight" }, list.map(candidateTicket)));
}

function candidateTicket(c) {
  const similar = c.similar || [];
  return h("article", { class: "dec-t", "data-g": c.basis === "stated" ? "stated" : "inferred" },
    h("div", { class: "row" },
      h("span", { class: "chip plain" }, candidateKind(c)),
      c.project && h("span", { class: "meta" }, c.project),
      h("span", { class: "meta" }, "found " + candidateAge(c)),
      c.capture_id && h("a", { href: routeHash("sources", c.capture_id), title: "Open the session it came from" }, "Open session")),
    h("p", { class: "dec-s" }, c.content),
    c.quote && h("blockquote", { class: "dec-why" }, c.quote),
    similar.length > 0 && h("div", { class: "dec-chain" }, h("span", { class: "lbl" }, "Reads like"),
      similar.map(id => h("a", { href: routeHash("item", id), title: "Open this record" }, id.slice(0, 12)))),
    h("details", null, h("summary", null, "Keep or drop"),
      h("p", { class: "meta" }, "Only you can keep or drop, on the command line:"),
      h("pre", null, keepCommand(c) + "\n" + dropCommand(c))));
}

if (typeof module !== "undefined") {
  const L = require("./logic.js");
  globalThis.plural = L.plural;
  globalThis.shellQuote = L.shellQuote;
  module.exports = { CANDIDATE_GROUPS, candidatesPath, groupCandidates, keepCommand, dropCommand, candidateKind, candidateAge, CS, shownCandidates, candidatesError, loadCandidates, candidatesView };
}
