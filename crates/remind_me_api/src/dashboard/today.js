// Dashboard: the Today screen (#1687), the landing view. Its loader and its
// rendering; what it counts and how lives in today_logic.js.
//
// Sources, all existing routes: GET /api/memories windowed to today,
// yesterday and the 48 h decisions (todayQueries: exact counts from `total`,
// a clipped feed of the newest rows, #1727); GET /api/memories?memory_type=
// action_item for open actions; /api/digest for reviews due;
// /api/reminders?when=overdue. The health line reads the shared /api/status
// (loadServerStatus), read once at boot, not again here.
// Contradiction candidates join the waiting list once GET /api/decisions
// exists (#1692): waitingItems already takes its list as `decisions`.
"use strict";

/** Pages of 100 the open-action count may read before it shows as "N+". */
const TODAY_ACTION_PAGES = 5;

// `loaded` is false until the first answer lands: until then every number
// reads as loading, never as 0 or "nothing" (#1731).
S.today = { loading: false, loaded: false, remindersOpen: false, error: null, now: Date.now(), pages: null, actions: 0, actionsCapped: false, reviews: [], decisions: null, overdue: [], status: null, busy: "", doneError: null };

/** Read up to `maxPages` pages of GET /api/memories with `params`, stopping
 * once `enough(page)` says the rest cannot matter. `capped` when it stopped
 * at the page limit with more left. */
async function pagedMemories(params, maxPages, enough = () => false) {
  const all = [];
  for (let i = 0; i < maxPages; i++) {
    const q = new URLSearchParams({ ...params, limit: "100", offset: String(i * 100) });
    const data = await api("/memories?" + q);
    if (data.error) throw new Error(data.error);
    const page = data.memories || [];
    all.push(...page);
    if (!data.has_more || enough(page)) return { memories: all, capped: false };
  }
  return { memories: all, capped: true };
}

let todayTicket = 0;
/** Everything Today shows. Only the latest request may land, so a chip
 * pressed mid-load cannot show another project's counts. */
async function loadToday() {
  const t = S.today, ticket = ++todayTicket, now = Date.now();
  const scope = S.project ? { project: S.project } : {};
  t.loading = true; t.error = null; t.doneError = null; render();
  try {
    const q = todayQueries(now), read = params => api("/memories?" + new URLSearchParams({ ...scope, ...params }));
    const [today, yesterday, decisions, actions, digest, overdue] = await Promise.all([
      read(q.today), read(q.yesterday), read(q.decisions),
      pagedMemories({ ...scope, memory_type: "action_item", content_max: "1" }, TODAY_ACTION_PAGES),
      api("/digest?since_days=1"),
      api("/reminders?when=overdue&limit=" + OVERDUE_CAP),
    ]);
    if (ticket !== todayTicket) return;
    // A failed read must not read as "nothing waiting": api() resolves with
    // the error body rather than throwing.
    for (const [name, data] of [["today", today], ["yesterday", yesterday], ["decisions", decisions], ["reviews", digest], ["reminders", overdue]]) {
      if (!data || data.error) throw new Error(name + ": " + ((data && data.error) || "no answer"));
    }
    Object.assign(t, {
      now, loaded: true, pages: { today, yesterday, decisions },
      actions: actions.memories.filter(isOpenAction).length, actionsCapped: actions.capped,
      reviews: digest.reviews_due || [],
      overdue: overdue.memories || [],
    });
    S.rem.overdue = t.overdue.length; // the rail's badge
  } catch (e) {
    if (ticket !== todayTicket) return;
    t.error = "Could not load today: " + e.message;
  }
  t.loading = false; render();
}

/** An overdue reminder is done: clear it, then recount. */
async function finishReminder(id) {
  const t = S.today;
  t.busy = id; t.doneError = null; render();
  let refusal;
  try { refusal = reminderRefusal(await setReminder(id, null)); }
  catch (e) { refusal = "Request failed: " + e.message; }
  finally { t.busy = ""; }
  // Reload first: loadToday clears the last refusal, and this one must show.
  await loadToday();
  if (refusal) { t.doneError = "Could not mark the reminder done: " + refusal; render(); }
}

// --- Rendering --------------------------------------------------------------

/** What a number reads as before its answer lands. */
const PENDING = "…";

function stripCell(label, value, opts = {}) {
  return h("div", { class: "cell" + (opts.wait ? " wait" : ""), style: "--sw:" + (opts.swatch || "var(--line2)") },
    h("span", null, label),
    h("b", null, value, opts.sub && h("em", null, opts.sub)));
}

function controlStrip(sum, waiting) {
  const t = S.today, ready = t.loaded;
  const num = v => (ready ? v : PENDING);
  return h("div", { class: "strip", role: "group", "aria-label": "Today in numbers", "aria-busy": String(!ready) },
    stripCell("Captured today", num(sum.today), { swatch: "var(--cyan-fill)", sub: ready ? changeText(sum.today, sum.yesterday) : "" }),
    stripCell("Decisions, 48 h", num(sum.decisions48), { swatch: "var(--cyan-fill)" }),
    stripCell("Open actions", num(t.actions + (t.actionsCapped ? "+" : "")), { swatch: "var(--yellow)" }),
    stripCell("Waiting on you", num(waiting.length + (waitingCapped(t.reviews, t.overdue) ? "+" : "")), { swatch: "var(--mag)", wait: true }));
}

function ticket(tk) {
  return h("a", { class: "ticket sw-" + tk.swatch, href: routeHash("item", tk.id) },
    h("div", null,
      h("b", null, h("span", { class: "k" }, tk.label), tk.title),
      h("p", null, [tk.writer, tk.surface].filter(Boolean).join(" · ") || " ")),
    h("small", null, tk.time));
}

function dayFeed(sum) {
  const t = S.today;
  const day = (title, list, more, none) => [h("h3", { class: "day" }, title),
    !t.loaded ? h("p", { class: "meta quiet" }, "Loading…")
      : list.length ? [list.map(ticket), more > 0 && h("p", { class: "meta" }, "and " + more.toLocaleString("en-US") + " more; open Timeline for the full record.")]
      : h("p", { class: "meta quiet" }, none)];
  return h("section", { "aria-labelledby": "feed-h" },
    h("h2", { id: "feed-h" }, "Today and yesterday"),
    day("Today", sum.feed.today, sum.more.today, "Nothing saved yet today. What your sessions save shows up here as it lands."),
    day("Yesterday", sum.feed.yesterday, sum.more.yesterday, "Nothing was saved yesterday."));
}

function waitAction(item) {
  if (item.action === "done") {
    return h("button", { class: "act", type: "button", disabled: S.today.busy === item.id, onclick: () => finishReminder(item.id),
      "aria-label": "Mark reminder done: " + truncate(item.text, 60) }, "Done");
  }
  if (item.action === "compare") return h("a", { class: "act", href: routeHash("decisions") }, "Compare");
  return h("a", { class: "act", href: routeHash("item", item.id), "aria-label": "Open for review: " + truncate(item.text, 60) }, "Open");
}

function waitingPanel(waiting) {
  return h("section", { class: "waits", "aria-labelledby": "waits-h" },
    h("h2", { id: "waits-h" }, "Waiting on you"),
    S.today.doneError && note("err", S.today.doneError),
    S.project && h("p", { class: "meta" }, "Reviews and reminders cover every project."),
    !S.today.loaded && h("p", { class: "meta quiet" }, "Loading…"),
    S.today.loaded && waiting.length === 0 && h("p", { class: "meta quiet" }, "Nothing is waiting on you. Reviews that fall due, possible contradictions and overdue reminders land here."),
    waiting.map(item => h("div", { class: "wait-i" },
      h("b", null, item.heading),
      h("p", null, truncate(item.text, 160)),
      item.detail && h("p", { class: "meta" }, item.detail),
      waitAction(item))));
}

function healthLine() {
  const hl = healthOf(S.admin.status, S.wiki.status.pending_compile || 0);
  if (!hl) return null;
  return h("p", { class: "health", role: "status" }, "Server ",
    h("b", { class: hl.ok ? "ok" : "bad" }, hl.ok ? "healthy" : "needs attention: " + hl.problems.join(", ")),
    hl.parts.map(p => " · " + p));
}

/** The "All reminders" fold: its open state lives in S (a render rebuilds the
 * tree), and its list is read when the user opens it. A fold rebuilt already
 * open fires toggle too; that is no change, so it reads nothing. */
function toggleReminders(e) {
  const t = S.today, open = e.target.open;
  if (open === t.remindersOpen) return;
  t.remindersOpen = open;
  if (open) loadReminders();
}

const EMPTY_PAGES = { today: { total: 0, memories: [] }, yesterday: { total: 0, memories: [] }, decisions: { total: 0 } };

function todayView() {
  const t = S.today;
  const sum = summarizeToday(t.pages || EMPTY_PAGES);
  const waiting = waitingItems({ reviews: t.reviews, decisions: t.decisions, overdue: t.overdue });
  return h("div", { class: "today" },
    h("h1", { class: "today-h" }, t.loaded ? headline(t.now, { captured: sum.today, waiting: waiting.length, waitingCapped: waitingCapped(t.reviews, t.overdue) }) : dayHeading(t.now) + ": loading…"),
    t.error && note("err", t.error),
    t.loading && !t.loaded && h("div", { role: "status" }, spinner(), " Loading today"),
    controlStrip(sum, waiting),
    h("div", { class: "cols" },
      dayFeed(sum),
      h("div", null, waitingPanel(waiting), healthLine())),
    // The reminder windows lived on this screen before #1687; kept, folded.
    // Its list is read when it opens (#1728), not at boot.
    h("details", { class: "fold", open: t.remindersOpen, ontoggle: toggleReminders }, h("summary", null, "All reminders"), remindersView()));
}
