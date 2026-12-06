// Dashboard: the Today screen (#1687), the landing view. Its loader and its
// rendering; what it counts and how lives in today_logic.js.
//
// Sources, all existing routes: the newest-first GET /api/memories, paged
// back to the start of the 48 h window; GET /api/memories?memory_type=
// action_item for open actions; /api/digest for reviews due;
// /api/reminders?when=overdue; and /api/status for the health line.
// Contradiction candidates join the waiting list once GET /api/decisions
// exists (#1692): waitingItems already takes its list as `decisions`.
"use strict";

/** Pages of 100 each source may read before its count shows as "N+". */
const TODAY_RECENT_PAGES = 10;
const TODAY_ACTION_PAGES = 5;

S.today = { loading: false, error: null, now: Date.now(), recent: [], recentCapped: false, actions: 0, actionsCapped: false, reviews: [], decisions: null, overdue: [], status: null, busy: "", doneError: null };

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
  const t = S.today, ticket = ++todayTicket, now = Date.now(), start = windowStart(now);
  const scope = S.project ? { project: S.project } : {};
  t.loading = true; t.error = null; t.doneError = null; render();
  try {
    const [recent, actions, digest, overdue, status] = await Promise.all([
      pagedMemories(scope, TODAY_RECENT_PAGES, page => pageReachedStart(page, start)),
      pagedMemories({ ...scope, memory_type: "action_item" }, TODAY_ACTION_PAGES),
      api("/digest?since_days=1"),
      api("/reminders?when=overdue&limit=" + OVERDUE_CAP),
      api("/status"),
    ]);
    if (ticket !== todayTicket) return;
    // A failed read must not read as "nothing waiting": api() resolves with
    // the error body rather than throwing.
    for (const [name, data] of [["reviews", digest], ["reminders", overdue]]) {
      if (!data || data.error) throw new Error(name + ": " + ((data && data.error) || "no answer"));
    }
    Object.assign(t, {
      now, recent: recent.memories, recentCapped: recent.capped,
      actions: actions.memories.filter(isOpenAction).length, actionsCapped: actions.capped,
      reviews: digest.reviews_due || [],
      overdue: overdue.memories || [],
      status: status && !status.error ? status : null,
    });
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

function stripCell(label, value, opts = {}) {
  return h("div", { class: "cell" + (opts.wait ? " wait" : ""), style: "--sw:" + (opts.swatch || "var(--line2)") },
    h("span", null, label),
    h("b", null, value, opts.sub && h("em", null, opts.sub)));
}

function controlStrip(sum, waiting) {
  const t = S.today, more = t.recentCapped ? "+" : "";
  return h("div", { class: "strip", role: "group", "aria-label": "Today in numbers" },
    stripCell("Captured today", sum.today + more, { swatch: "var(--cyan-fill)", sub: t.recentCapped ? "" : changeText(sum.today, sum.yesterday) }),
    stripCell("Decisions, 48 h", sum.decisions48 + more, { swatch: "var(--cyan-fill)" }),
    stripCell("Open actions", t.actions + (t.actionsCapped ? "+" : ""), { swatch: "var(--yellow)" }),
    stripCell("Waiting on you", waiting.length + (waitingCapped(t.reviews, t.overdue) ? "+" : ""), { swatch: "var(--mag)", wait: true }));
}

function ticket(tk) {
  return h("a", { class: "ticket sw-" + tk.swatch, href: routeHash("item", tk.id) },
    h("div", null,
      h("b", null, h("span", { class: "k" }, tk.label), tk.title),
      h("p", null, [tk.writer, tk.surface].filter(Boolean).join(" · ") || " ")),
    h("small", null, tk.time));
}

function dayFeed(sum) {
  const day = (title, list, none) => [h("h3", { class: "day" }, title),
    list.length ? list.map(ticket) : h("p", { class: "meta quiet" }, none)];
  return h("section", { "aria-labelledby": "feed-h" },
    h("h2", { id: "feed-h" }, "Today and yesterday"),
    day("Today", sum.feed.today, "Nothing saved yet today. What your sessions save shows up here as it lands."),
    day("Yesterday", sum.feed.yesterday, "Nothing was saved yesterday."),
    S.today.recentCapped && h("p", { class: "meta" }, "Showing the newest " + S.today.recent.length + "; open Timeline for the full record."));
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
    waiting.length === 0 && h("p", { class: "meta quiet" }, "Nothing is waiting on you. Reviews that fall due, possible contradictions and overdue reminders land here."),
    waiting.map(item => h("div", { class: "wait-i" },
      h("b", null, item.heading),
      h("p", null, truncate(item.text, 160)),
      item.detail && h("p", { class: "meta" }, item.detail),
      waitAction(item))));
}

function healthLine() {
  const hl = healthOf(S.today.status, S.wiki.status.pending_compile || 0);
  if (!hl) return null;
  return h("p", { class: "health", role: "status" }, "Server ",
    h("b", { class: hl.ok ? "ok" : "bad" }, hl.ok ? "healthy" : "needs attention: " + hl.problems.join(", ")),
    hl.parts.map(p => " · " + p));
}

function todayView() {
  const t = S.today;
  const sum = summarizeRecent(t.recent, t.now);
  const waiting = waitingItems({ reviews: t.reviews, decisions: t.decisions, overdue: t.overdue });
  return h("div", { class: "today" },
    h("h1", { class: "today-h" }, headline(t.now, { captured: sum.today, capturedCapped: t.recentCapped, waiting: waiting.length, waitingCapped: waitingCapped(t.reviews, t.overdue) })),
    t.error && note("err", t.error),
    t.loading && !t.recent.length && h("div", { role: "status" }, spinner(), " Loading today"),
    controlStrip(sum, waiting),
    h("div", { class: "cols" },
      dayFeed(sum),
      h("div", null, waitingPanel(waiting), healthLine())),
    // The reminder windows lived on this screen before #1687; kept, folded.
    h("details", { class: "fold" }, h("summary", null, "All reminders"), remindersView()));
}
