// Dashboard: the Questions screen (#1714, D244). `#questions` lists the
// question log from GET /api/questions in four groups: blocking and open
// questions first, then answered ones with the decisions that answered
// them, then abandoned ones. Read-only. Magenta marks only what waits on
// Nano: the blocking group.
//
// The pure functions come first and are unit-tested under Node
// (tests/dashboard_js/questions.test.js); the screen below them renders only.
"use strict";

/** The groups in screen order. `waits`: the group waits on Nano; `folded`:
 * collapsed unless it is the one picked. */
const QUESTION_GROUPS = [
  { id: "blocking", label: "Blocking", waits: true },
  { id: "open", label: "Open", waits: false },
  { id: "answered", label: "Answered", waits: false, folded: true },
  { id: "abandoned", label: "Abandoned", waits: false, folded: true },
];

/** The API path for the questions of `project` ("" is every project). */
function questionsPath(project) {
  return "/questions" + (project ? "?project=" + encodeURIComponent(project) : "");
}

/** `questions` by group, in the order the API sent them (by number). */
function groupQuestions(questions) {
  const out = { blocking: [], open: [], answered: [], abandoned: [] };
  for (const q of questions || []) (out[q.group] || out.open).push(q);
  return out;
}

/** The short name a question or decision goes by: its number, else the
 * start of its id. Links from the API carry the number as `ref`. */
const refName = m => (m && (m.question_ref || m.ref)) || (m && m.id ? m.id.slice(0, 12) : "");

/** How long ago a question was asked, in whole days: "today", "1 day ago". */
function questionAge(q, now = Date.now()) {
  const at = Date.parse(q.date ? q.date + "T12:00:00Z" : q.created_at);
  if (!Number.isFinite(at)) return "";
  const days = Math.max(0, Math.floor((now - at) / 86400000));
  return days === 0 ? "today" : plural(days, "day") + " ago";
}

/** The blocking flag in words; colour never carries it alone. */
function blockingLabel(q) {
  if (q.blocking === "y") return "Blocking";
  if (q.blocking === "n") return "Not blocking";
  return "";
}

// --- State and loading ------------------------------------------------------

/** The screen's own state: the project last asked for (`key`), the payload
 * and the project it belongs to (`dataKey`), and the group filter. */
const QS = { key: null, loading: false, error: null, data: null, dataKey: null, group: "" };

/** The payload to show for `project` ("" is every project): only one loaded
 * for that project, so a switch never shows the last project's rows or count. */
const shownQuestions = (qs, project) => (qs.data && qs.dataKey === project ? qs.data : null);

/** The load error to show for `project`, if the last request was for it. */
const questionsError = (qs, project) => (qs.key === project ? qs.error : null);

let questionsTicket = 0;
/** Load questions for the chip's project, unless already loaded for it.
 * `force` reloads. Only the latest request may land. */
async function loadQuestions(force = false) {
  const key = S.project;
  if (!force && QS.key === key) return;
  const ticket = ++questionsTicket;
  QS.key = key; QS.loading = true; QS.error = null;
  render();
  let res = null, error = "";
  try { res = await api(questionsPath(key)); } catch (e) { error = ": " + (e.message || e); }
  if (ticket !== questionsTicket) return;
  if (res && res.counts) { QS.data = res; QS.dataKey = key; }
  else {
    QS.data = null; QS.dataKey = null;
    QS.error = "Could not load questions" + (error || (res && res.error ? ": " + res.error : "."));
  }
  QS.loading = false;
  render();
}

// --- The screen -------------------------------------------------------------

function questionsView() {
  loadQuestions();
  const data = shownQuestions(QS, S.project);
  const counts = data ? data.counts : null;
  return h("div", null,
    h("div", { class: "head" },
      h("div", null, h("h2", null, "Questions"),
        counts && h("p", { class: "meta", style: "margin:2px 0 0" },
          counts.blocking ? h("b", { class: "dec-mag" }, plural(counts.blocking, "blocking question") + " waiting on you") : "Nothing blocks on you")),
      h("button", { type: "button", onclick: () => loadQuestions(true), disabled: QS.loading }, QS.loading && spinner(), "Refresh")),
    questionsBody(data));
}

function questionsBody(data) {
  const error = questionsError(QS, S.project);
  if (error) return note("err", error);
  if (!data) return h("div", { role: "status" }, spinner(), " Loading questions");
  const { counts, questions } = data;
  const groups = groupQuestions(questions);
  const shown = QUESTION_GROUPS.filter(g => !QS.group || QS.group === g.id);
  return h("div", null,
    h("div", { class: "dec-strip", role: "group", "aria-label": "Show one group" }, QUESTION_GROUPS.map(g =>
      h("button", { type: "button", class: "dec-cell" + (g.waits ? " wait" : ""), "aria-pressed": String(QS.group === g.id),
        title: QS.group === g.id ? "Show every group" : "Show only " + g.label.toLowerCase(),
        onclick: () => { QS.group = QS.group === g.id ? "" : g.id; render(); } },
        h("span", null, g.label, g.waits && h("small", null, "waits on you")), h("b", null, counts[g.id])))),
    !questions.length && empty("No questions yet", S.project ? "None recorded in " + S.project + "." : "Questions saved to remind-me show here."),
    shown.map(g => questionGroup(g, groups[g.id])));
}

function questionGroup(g, list) {
  if (!list.length) return QS.group === g.id ? empty("No " + g.label.toLowerCase() + " questions", "") : null;
  const body = h("div", { class: "stack tight" }, list.map(questionTicket));
  const title = [g.label, h("span", { class: "meta" }, " " + list.length)];
  if (g.folded && QS.group !== g.id) {
    return h("details", { class: "dec-group" }, h("summary", null, h("h4", null, title)), body);
  }
  const cls = "dec-group" + (g.waits ? " dec-waits" : "");
  return h("section", { class: cls, "aria-label": g.label }, h("h4", null, title), body);
}

function questionTicket(q) {
  const flag = blockingLabel(q);
  const extra = (label, text) => text && h("p", { class: "dec-why" }, h("b", null, label + ": "), text);
  return h("article", { class: "dec-t", "data-g": q.group },
    h("div", { class: "row" },
      h("a", { class: "dec-ref", href: routeHash("item", q.id), title: "Open this question" }, refName(q)),
      q.project && h("span", { class: "meta" }, q.project),
      h("span", { class: "meta" }, "asked " + questionAge(q)),
      flag && h("span", { class: "chip " + (q.group === "blocking" ? "wait" : "plain") }, flag),
      q.group === "abandoned" && h("span", { class: "chip plain" }, "Abandoned")),
    h("p", { class: "dec-s" }, q.content),
    extra("Options", q.options),
    extra("Recommend", q.recommend),
    extra("Interim", q.interim),
    q.answered_by.length > 0 && h("div", { class: "dec-chain" }, h("span", { class: "lbl" }, "Answered by"),
      q.answered_by.map(d => h("a", { href: routeHash("item", d.id), title: "Open this decision" }, refName(d)))));
}

if (typeof module !== "undefined") {
  const L = require("./logic.js");
  globalThis.plural = L.plural;
  module.exports = { QUESTION_GROUPS, questionsPath, groupQuestions, refName, questionAge, blockingLabel, QS, shownQuestions, questionsError, loadQuestions, questionsView };
}
