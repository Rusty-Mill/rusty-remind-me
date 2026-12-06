// Dashboard: the screens. Each is a function of `S` that returns nodes and
// calls stores.js or `openModal` for anything it does.
"use strict";

const note = (kind, text) => h("div", { class: "note " + kind, role: kind === "err" ? "alert" : "status" }, text);
const empty = (title, text) => h("div", { class: "empty" }, h("b", null, title), text);
const tagPill = (tag, onclick) => onclick
  ? h("button", { class: "pill", type: "button", onclick, title: "Filter by " + tag }, "#" + tag)
  : h("span", { class: "pill" }, "#" + tag);
const removablePill = (tag, onRemove) => h("span", { class: "pill" }, "#" + tag,
  h("button", { class: "x", type: "button", onclick: onRemove, "aria-label": "Remove " + tag }, "×"));
const catBadge = c => h("span", { class: "cat" }, c);
const linkPill = (label, onclick) => h("button", { class: "pill", type: "button", onclick }, icon("link"), label);

/** Show only tagged memories: add one tag to the Browse filter. */
function filterByTag(tag) {
  if (!S.browse.tags.includes(tag)) S.browse.tags = [...S.browse.tags, tag];
  go("search");
  browseChanged();
}

// --- Memory card ------------------------------------------------------------

function memoryCard(m) {
  const expanded = S.browse.expanded.has(m.id);
  const long = m.content.length > 200;
  const toggle = () => { expanded ? S.browse.expanded.delete(m.id) : S.browse.expanded.add(m.id); render(); };
  const meta = Object.entries(m.metadata || {}).filter(([k]) => k !== "import_id");
  const copy = async e => {
    const btn = e.currentTarget;
    await navigator.clipboard.writeText(m.content);
    btn.replaceChildren(icon("check"));
    setTimeout(() => btn.replaceChildren(icon("copy")), 1500);
  };
  return h("article", { class: "mem" },
    h("div", { class: "row" },
      catBadge(m.category),
      h("a", { class: "meta mono", href: routeHash("item", m.id), title: "Open this memory" }, m.id),
      m.source === "chat_import" && m.metadata && m.metadata.filename && h("span", { class: "meta" }, "← " + m.metadata.filename),
      h("div", { class: "acts" },
        h("button", { type: "button", onclick: () => openModal({ kind: "read", memory: m }), title: "Read from the title down to the original" }, "Read"),
        h("button", { class: "icon", type: "button", onclick: copy, title: "Copy", "aria-label": "Copy" }, icon("copy")),
        // A summary links to its verbatim dialog by capture id (#1651).
        m.capture_id && m.metadata && m.metadata.type === "summary" &&
          h("button", { type: "button", onclick: () => go("sources", m.capture_id), title: "Open dialog" }, "Dialog"),
        h("button", { class: "icon" + (m.remind_at ? " on" : ""), type: "button", onclick: () => openModal({ kind: "reminder", memory: m }),
          title: m.remind_at ? "Change reminder" : "Set reminder", "aria-label": m.remind_at ? "Change reminder" : "Set reminder" }, icon("clock")),
        h("button", { class: "icon", type: "button", onclick: () => openModal({ kind: "memory", memory: m }), title: "Edit", "aria-label": "Edit" }, icon("edit")),
        h("button", { class: "icon del", type: "button", onclick: () => openModal({ kind: "deleteMemory", id: m.id }), title: "Delete", "aria-label": "Delete" }, icon("trash")))),
    h("div", { class: "body" }, expanded || !long ? m.content : truncate(m.content, 200)),
    long && h("button", { class: "link", type: "button", onclick: toggle, "aria-expanded": String(expanded) }, expanded ? "Show less" : "Show more"),
    (m.tags || []).length > 0 && h("div", { class: "row", style: "gap:4px;margin-top:8px" }, m.tags.map(t => tagPill(t, () => filterByTag(t)))),
    meta.length > 0 && h("div", { class: "meta", style: "margin-top:6px" }, meta.map(([k, v]) => k + ": " + v).join(" · ")),
    // "Due" rather than "Overdue" for a past time: whether it was delivered is
    // only known to the overdue window, not to one memory row.
    m.remind_at && h("div", { style: "margin-top:8px" },
      h("span", { class: "chip " + (isPast(m.remind_at) ? "due" : "set") }, icon("clock"), (isPast(m.remind_at) ? "Due " : "Reminder ") + formatWhen(m.remind_at))),
    h("div", { class: "meta", style: "margin-top:8px" },
      formatDay(m.created_at), m.updated_at !== m.created_at ? " · edited " + formatDay(m.updated_at) : ""));
}

const memoryList = (list, emptyNode) => h("div", { class: "stack" }, list.map(memoryCard), list.length === 0 && emptyNode);

// --- Browse -----------------------------------------------------------------

function browseSide() {
  const b = S.browse, stats = S.mem.stats;
  const pick = c => { b.category = b.category === c ? "" : c; browseChanged(); };
  return h("aside", { class: "side" },
    h("span", { class: "lbl" }, "Categories"),
    h("div", { class: "stack tight", style: "margin-bottom:18px" },
      h("button", { class: "sidebtn", type: "button", "aria-current": String(!b.category), onclick: () => pick("") }, "All", h("span", { class: "n" }, stats.total || 0)),
      Object.keys(stats.categories || {}).map(c =>
        h("button", { class: "sidebtn", type: "button", "aria-current": String(b.category === c), onclick: () => pick(c) }, c, h("span", { class: "n" }, stats.categories[c])))),
    h("span", { class: "lbl" }, "Popular tags"),
    h("div", { class: "row", style: "gap:4px" }, topTags(stats.tags, 15).map(([t]) => tagPill(t, () => filterByTag(t)))));
}

// The query is typed in the rail's search box (app.js), so there is one box.
function browseView() {
  const b = S.browse, list = S.mem.list;
  const filtered = b.q || b.category || b.tags.length || S.project;
  return h("div", null,
    h("div", { class: "row between", style: "margin-bottom:12px" },
      h("h2", { class: "title" }, b.q.trim() ? "Search: " + b.q.trim() : "Memories"),
      // Disabled rather than hidden while the box is empty: nothing to save yet.
      h("button", { type: "button", disabled: !b.q.trim(), title: b.q.trim() ? "Save this query and its filters" : "Type a query first",
        onclick: () => openModal({ kind: "saveSearch", initial: { query: b.q, category: b.category, tags: b.tags } }) }, icon("bookmark"), "Save search")),
    // Search has no project filter yet (#1689 adds it); say so, not filter silently.
    S.project && b.q.trim() && note("info", "Search covers every project; the " + S.project + " chip filters the list only."),
    b.tags.length > 0 && h("div", { class: "row", style: "margin-bottom:10px" },
      h("span", { class: "meta" }, "Filtered by:"),
      b.tags.map(t => removablePill(t, () => { b.tags = b.tags.filter(x => x !== t); browseChanged(); })),
      h("button", { class: "link", type: "button", onclick: () => { b.tags = []; browseChanged(); } }, "Clear all")),
    h("div", { class: "meta", style: "margin-bottom:10px" }, plural(list.length, "memory", "memories") + (filtered ? " matching filters" : "")),
    memoryList(list, !S.mem.loading && empty("No memories found", "Try another search or fewer filters.")));
}

// --- Stats ------------------------------------------------------------------

/** Horizontal bars, each with its count as text beside it. */
function bars(data, keepOrder) {
  const entries = keepOrder ? Object.entries(data || {}) : Object.entries(data || {}).sort((a, b) => b[1] - a[1]);
  const max = Math.max(1, ...entries.map(([, n]) => n));
  return h("div", { class: "bars" }, entries.map(([label, n]) =>
    h("div", { class: "bar" }, h("span", { title: label }, label),
      h("div", { class: "track", "aria-hidden": "true" }, h("div", { class: "fill", style: `width:${(n / max) * 100}%` })),
      h("b", null, n))));
}

/** The vault-size line over daily snapshots, oldest left. */
function trendChart(snapshots) {
  if (!snapshots.length) return h("div", { class: "meta" }, "No snapshots yet. One is taken each day.");
  const W = 300, H = 100;
  const pts = trendPoints(snapshots.map(s => Number(s.total_memories) || 0), W, H).map(p => p.join(",")).join(" ");
  const svg = h("svg:svg", { class: "trend", viewBox: `0 0 ${W} ${H}`, preserveAspectRatio: "none", role: "img",
    "aria-label": `Total memories from ${snapshots[0].total_memories} to ${snapshots[snapshots.length - 1].total_memories}` },
    h("svg:polygon", { points: `${pts} ${W},${H} 0,${H}` }),
    h("svg:polyline", { points: pts, "vector-effect": "non-scaling-stroke" }));
  return h("div", null, svg, h("div", { class: "row between meta", style: "margin-top:8px" },
    h("span", null, (snapshots[0].captured_at || "").slice(0, 10)), h("span", null, (snapshots[snapshots.length - 1].captured_at || "").slice(0, 10))));
}

function statsView() {
  const st = S.mem.stats, v = S.mem.vitality, snaps = S.mem.trend.snapshots || [];
  const tile = (label, value) => h("div", { class: "tile" }, h("span", { class: "lbl" }, label), h("div", { class: "v" }, value));
  const panel = (title, ...body) => h("section", { class: "panel", style: "margin-top:14px" }, h("h3", null, title), ...body);
  return h("div", null,
    h("div", { class: "head" }, h("h2", null, "Memory statistics")),
    h("div", { class: "tiles" },
      tile("Total memories", st.total || 0), tile("Categories", Object.keys(st.categories || {}).length),
      tile("Unique tags", Object.keys(st.tags || {}).length), tile("Sources", Object.keys(st.sources || {}).length)),
    h("div", { class: "grid2" },
      h("section", { class: "panel" }, h("h3", null, "By category"), bars(st.categories)),
      h("section", { class: "panel" }, h("h3", null, "By source"), bars(st.sources))),
    panel("Vitality distribution",
      h("div", { class: "meta", style: "margin:-6px 0 10px" }, "Vault health " + (v.vault_health_score || "0%") + " · " + (v.active_count || 0) + " active · " + (v.dormant_count || 0) + " dormant"),
      bars(v.vitality_buckets, true)),
    panel("Vault trend", h("div", { class: "meta", style: "margin:-6px 0 10px" }, plural(snaps.length, "daily snapshot")), trendChart(snaps)),
    panel("Top tags", bars(Object.fromEntries(topTags(st.tags, 10)))),
    panel("Server", h("div", { class: "kv" },
      h("div", null, "Version ", h("code", null, S.version || "unknown")),
      h("div", null, "Database ", h("code", null, st.db_path || "~/.remind-me/memory.db")),
      h("div", null, "Size ", h("code", null, (st.db_size_mb || 0) + " MB")),
      h("div", null, "Search engine ", h("code", null, "SQLite FTS5")),
      h("div", null, "API ", h("code", null, window.location.origin)))),
    digestPanel());
}

// remind_me_digest and remind_me_server_status, on demand.
function digestPanel() {
  const o = S.ops, d = o.digest, s = o.status;
  const state = (label, active, text) => h("div", null, label + " ", h("code", null, text), active ? " ✓" : "");
  return h("section", { class: "panel", style: "margin-top:14px" },
    h("div", { class: "row between", style: "margin-bottom:12px" }, h("h3", { style: "margin:0" }, "Digest and server status"),
      h("button", { class: "primary", type: "button", disabled: o.running, onclick: runDigest }, o.running ? spinner() : icon("play"), d ? "Run again" : "Run")),
    o.error && note("err", o.error),
    !d && !o.error && h("div", { class: "meta" }, "Runs remind_me_digest and remind_me_server_status. A digest never includes sensitive memories."),
    d && h("div", { class: "grid2" },
      h("div", null, h("span", { class: "lbl" }, (d.recent_total || 0) + " new in " + d.since_days + " days"),
        h("div", { class: "stack tight facts" }, (d.recent_memories || []).map(m => h("div", null, catBadge(m.category), h("div", null, truncate(m.content, 160)))),
          (d.recent_memories || []).length === 0 && h("div", { class: "meta" }, "Nothing new in this window."))),
      h("div", null, h("span", { class: "lbl" }, "Reminders"),
        h("div", { class: "kv", style: "margin-bottom:12px" },
          h("div", null, (d.reminders_overdue || []).length + " overdue · " + (d.reminders_upcoming || []).length + " upcoming"),
          (d.reminders_overdue || []).map(r => h("div", null, "Overdue " + formatWhen(r.remind_at) + ": " + r.content)),
          (d.reminders_upcoming || []).map(r => h("div", null, "Upcoming " + formatWhen(r.remind_at) + ": " + r.content))),
        s && h("div", null, h("span", { class: "lbl" }, "Server status"), h("div", { class: "kv" },
          h("div", null, "Version ", h("code", null, s.version)),
          h("div", null, "Memories ", h("code", null, s.memory_count)),
          h("div", null, "Schema ", h("code", null, s.schema_version), s.schema_current ? " (current)" : h("b", { style: "color:var(--red)" }, " not current: this build expects " + s.expected_schema_version)),
          h("div", null, "Backups ", h("code", null, s.backup_count), s.latest_backup ? " · latest " + formatWhen(s.latest_backup.created_at) : ""),
          state("Scheduler", s.scheduler && s.scheduler.running, s.scheduler && s.scheduler.running ? "running" : "stopped"),
          state("Watcher", s.watcher && s.watcher.running, s.watcher && s.watcher.running ? "running" : (s.watcher && s.watcher.enabled ? "configured, not running" : "off")),
          // A subsystem this build never had says "not implemented", not "stopped".
          ["mcp", "dashboard", "embeddings"].map(k => s[k] && h("div", { title: s[k].reason || "" },
            k.charAt(0).toUpperCase() + k.slice(1) + " ", h("code", null, s[k].state === "active" ? "active" : "not implemented"))))))));
}

// --- Wiki -------------------------------------------------------------------

function wikiNavigate(slug) { S.wiki.q = ""; S.wiki.results = null; go("wiki", slug); }

function wikiSide() {
  const w = S.wiki, pending = w.status.pending_compile || 0;
  const list = w.results || w.pages;
  return h("aside", { class: "side" },
    h("input", { type: "search", k: "wiki-q", value: w.q, placeholder: "Search wiki…", "aria-label": "Search wiki", style: "margin-bottom:10px",
      oninput: e => { w.q = e.target.value; wikiQueryChanged(); } }),
    h("button", { type: "button", style: "width:100%;justify-content:center;margin-bottom:10px", onclick: () => openModal({ kind: "wikiPage", page: null }) }, icon("plus"), "New page"),
    pending > 0 && h("button", { class: "note warn", type: "button", style: "width:100%;margin-bottom:12px;text-align:left", onclick: () => openModal({ kind: "compile" }) },
      plural(pending, "raw memory", "raw memories") + " not yet compiled. Compile →"),
    h("span", { class: "lbl" }, plural(list.length, "page")),
    h("div", { class: "stack tight" }, list.map(p =>
      h("button", { class: "sidebtn", type: "button", style: "display:block", "aria-current": String(!!w.current && w.current.slug === p.slug), onclick: () => wikiNavigate(p.slug) },
        p.title,
        p.summary && h("span", { class: "sub" }, p.snippet ? snippetParts(p.snippet).map(s => (s.bold ? h("b", null, s.text) : s.text)) : p.summary))),
      !w.loading && list.length === 0 && h("div", { class: "meta" }, w.q ? "No matches." : "No pages yet.")));
}

function wikiBody(content) {
  return h("div", { class: "wiki" }, content.split("\n").map(line => {
    const p = parseWikiLine(line);
    if (p.kind === "heading") return h("h" + p.level, null, p.text);
    if (p.kind === "blank") return h("div", { class: "gap" });
    return h("p", null, p.parts.map(x => (x.link ? h("button", { class: "link", type: "button", onclick: () => wikiNavigate(x.link) }, x.text) : x.text)));
  }));
}

const linkList = (label, items, go) => items && items.length > 0 && h("div", { style: "margin-top:16px" },
  h("span", { class: "lbl" }, label), h("div", { class: "row", style: "gap:6px" }, items.map(it => linkPill(it.title || it.name, () => go(it)))));

function wikiView() {
  const w = S.wiki, cur = w.current;
  if (!cur) {
    const none = w.pages.length === 0;
    return h("div", { class: "empty" },
      h("b", null, none ? "The wiki has no pages yet" : "Pick a page"),
      none ? "Compile pages from your memories, or write the first one yourself." : "Choose a page from the list.",
      none && h("div", { class: "row", style: "justify-content:center;margin-top:16px" },
        h("button", { class: "primary", type: "button", onclick: () => openModal({ kind: "compile" }) }, icon("play"), "Compile"),
        h("button", { type: "button", onclick: () => openModal({ kind: "wikiPage", page: null }) }, icon("plus"), "New page")));
  }
  return h("div", null,
    h("div", { class: "row between", style: "margin-bottom:10px" },
      h("span", { class: "meta" }, "Updated " + (cur.updated_at || "").replace("T", " ").slice(0, 16)),
      h("div", { class: "row", style: "gap:2px" },
        h("button", { class: "icon", type: "button", title: "Edit page", "aria-label": "Edit page", onclick: () => openModal({ kind: "wikiPage", page: cur }) }, icon("edit")),
        h("button", { class: "icon del", type: "button", title: "Delete page", "aria-label": "Delete page", onclick: () => openModal({ kind: "deleteWiki", page: cur }) }, icon("trash")),
        h("button", { type: "button", onclick: () => go("wiki") }, icon("x"), "Close"))),
    h("article", { class: "panel" }, wikiBody(cur.content),
      linkList("Links", cur.links, it => wikiNavigate(it.slug)), linkList("Backlinks", cur.backlinks, it => wikiNavigate(it.slug))));
}

// --- Entities ---------------------------------------------------------------

function entityNavigate(name) { S.ent.q = ""; go("explore", name); }

function entitySide() {
  const e = S.ent, list = filterEntities(e.list, e.q);
  return h("aside", { class: "side" },
    h("input", { type: "search", k: "ent-q", value: e.q, placeholder: "Filter entities…", "aria-label": "Filter entities", style: "margin-bottom:10px",
      oninput: ev => { e.q = ev.target.value; render(); } }),
    h("span", { class: "lbl" }, list.length + " of " + plural(e.total, "entity", "entities")),
    h("div", { class: "stack tight" }, list.map(x =>
      h("button", { class: "sidebtn", type: "button", "aria-current": String(!!e.current && e.current.entity.id === x.id), onclick: () => entityNavigate(x.name) },
        x.name, h("span", { class: "n" }, x.mention_count))),
      !e.loading && list.length === 0 && h("div", { class: "meta" }, e.q ? "No matches." : "No entities yet.")));
}

function entityView() {
  const e = S.ent, cur = e.current;
  if (!cur) {
    return e.list.length === 0
      ? empty("No entities yet", "Entities appear when facts are extracted from memories (remind_me_decompose or remind_me_annotate).")
      : empty("Pick an entity", "Choose one from the list.");
  }
  const ent = cur.entity;
  return h("div", null,
    h("div", { class: "row between", style: "margin-bottom:10px;align-items:flex-start" },
      h("div", null, h("h2", { style: "font-size:20px" }, ent.name), ent.kind && h("span", { class: "meta" }, ent.kind)),
      h("button", { type: "button", onclick: () => go("explore") }, icon("x"), "Close")),
    (ent.aliases || []).length > 0 && h("div", { class: "row", style: "gap:4px;margin-bottom:10px" }, ent.aliases.map(a => h("span", { class: "pill" }, a))),
    h("section", { class: "panel" },
      h("span", { class: "lbl" }, "Facts (" + cur.facts.length + ")"),
      cur.facts.length === 0 ? h("div", { class: "meta", style: "margin-bottom:14px" }, "No structured facts yet.")
        : h("div", { class: "stack tight facts", style: "margin-bottom:14px" }, cur.facts.map(f =>
          h("div", null, f.subject && f.predicate && f.object ? [h("b", null, f.subject), " " + f.predicate + " ", h("b", null, f.object)] : f.content))),
      h("span", { class: "lbl" }, "Linked memories (" + cur.total_linked_memories + ")"),
      cur.memories.length === 0 ? h("div", { class: "meta" }, "No linked memories.")
        : h("div", { class: "stack tight facts" }, cur.memories.map(m => h("div", null, catBadge(m.category), h("div", null, m.content_snippet)))),
      linkList("Related entities", e.related, it => entityNavigate(it.name))));
}

// --- Reminders --------------------------------------------------------------

const REMINDER_WINDOWS = [
  ["upcoming", "Upcoming", "Set and still in the future."],
  ["overdue", "Overdue", "Came due and was never delivered, usually because nothing was running when it fired."],
  ["all", "All", "Upcoming and overdue together. A delivered reminder leaves every window."],
];

function remindersView() {
  const r = S.rem;
  return h("div", null,
    h("div", { class: "head" }, h("h2", null, "Reminders"),
      h("div", { class: "seg", role: "group", "aria-label": "Window" }, REMINDER_WINDOWS.map(([w, label]) =>
        h("button", { type: "button", "aria-pressed": String(r.when === w), onclick: () => { r.when = w; loadReminders(); } }, label)))),
    h("p", { class: "meta", style: "margin:-6px 0 12px" }, REMINDER_WINDOWS.find(([w]) => w === r.when)[2]),
    r.error && note("err", r.error),
    memoryList(r.list, !r.loading && empty(r.when === "overdue" ? "Nothing overdue" : "No reminders set", "Use the clock button on any memory in Search to set one.")));
}

// --- Projects (ADR-0027) ----------------------------------------------------

const STAGES = [["idea", "Idea"], ["designed", "Designed"], ["built", "Built"]];

function projectsView() {
  const p = S.proj;
  return h("div", null,
    h("div", { class: "head" }, h("h2", null, "Projects"),
      h("span", { class: "meta" }, plural(p.count, "project") + (p.proposals.length ? " · " + p.proposals.length + " pending" : ""))),
    p.error && note("err", p.error),
    p.proposals.length > 0 && h("section", { class: "panel", style: "margin-bottom:16px" },
      h("span", { class: "lbl" }, "Pending: nothing changes until you answer"),
      h("div", { class: "stack" }, p.proposals.map(pr => {
        const claims = proposalClaims(pr);
        return h("div", { class: "row between facts", style: "align-items:flex-start" },
          h("div", { style: "min-width:0;padding:8px 10px;background:var(--sunk);border-radius:4px;flex:1" },
            h("div", null, h("b", null, pr.project), claims.map(([pred, val], i) => [i === 0 ? " " : " · ", pred + " → ", h("b", null, val)])),
            claims.length > 1 && h("div", { class: "meta" }, "New project: confirming sets every claim shown"),
            h("div", { class: "meta" }, pr.why + " · " + plural(pr.evidence.length, "memory", "memories"))),
          h("div", { class: "row" },
            h("button", { class: "primary", type: "button", onclick: () => answerProposal("confirm", pr.key) }, "Confirm"),
            h("button", { type: "button", onclick: () => answerProposal("reject", pr.key) }, "Reject")));
      }))),
    h("div", { class: "grid2" }, STAGES.map(([stage, label]) => {
      const list = p.byStage[stage] || [];
      return h("section", { class: "panel" }, h("span", { class: "lbl" }, label + " (" + list.length + ")"),
        list.length === 0 ? h("div", { class: "meta" }, "Nothing here yet.") : h("div", { class: "stack tight facts" }, list.map(x =>
          h("div", null,
            h("div", { class: "row between" }, h("b", null, x.name), h("span", { class: "meta" }, x.status)),
            x.repo && h("div", null, h("a", { href: x.repo, target: "_blank", rel: "noreferrer", class: "mono", style: "word-break:break-all" }, x.repo)),
            x.path && h("div", { class: "meta mono" }, x.path),
            x.tracker && h("div", { class: "meta mono" }, x.tracker),
            x.parent && h("div", { class: "meta" }, "in " + x.parent),
            h("div", { class: "meta" }, x.evidence_count + " evidence")))));
    })),
    p.invalid.length > 0 && h("section", { class: "panel", style: "margin-top:14px" },
      h("span", { class: "lbl" }, "Could not be read (" + p.invalid.length + ")"),
      p.invalid.map(r => h("div", { class: "meta mono" }, r.subject + ": " + r.reason))),
    p.count === 0 && p.proposals.length === 0 && !p.loading &&
      empty("No projects yet", "A project appears once something claims its stage, through remind_me_project or the backfill."));
}

// --- Saved searches ---------------------------------------------------------

function searchesView() {
  const s = S.ss, run = s.run;
  return h("div", null,
    h("div", { class: "head" }, h("h2", null, "Saved searches"),
      h("button", { class: "primary", type: "button", onclick: () => openModal({ kind: "saveSearch", initial: { query: "", category: "", tags: [] } }) }, icon("plus"), "New")),
    s.error && note("err", s.error),
    h("div", { class: "stack" }, s.list.map(x =>
      h("section", { class: "panel", style: run && run.name === x.name ? "border-color:var(--ink)" : null },
        h("div", { class: "row between", style: "align-items:flex-start" },
          h("div", { style: "min-width:0" },
            h("div", { class: "row" }, h("b", null, x.name), x.watch && h("span", { class: "chip ok" }, "Watch")),
            h("code", { style: "display:block;margin-top:4px;word-break:break-word" }, x.query),
            h("div", { class: "row", style: "gap:4px;margin-top:6px" },
              x.filters && x.filters.category && catBadge(x.filters.category), ((x.filters && x.filters.tags) || []).map(t => tagPill(t)))),
          h("div", { class: "row", style: "gap:2px" },
            h("button", { type: "button", onclick: () => runSavedSearch(x.name) }, s.running === x.name ? spinner() : icon("play"), "Run"),
            h("button", { class: "icon del", type: "button", title: "Delete", "aria-label": "Delete " + x.name, onclick: () => openModal({ kind: "deleteSearch", name: x.name }) }, icon("trash")))))),
      s.list.length === 0 && !s.loading && empty("No saved searches yet", "Search from the rail, then use Save search to keep the query and its filters.")),
    // Results below the list, not in a modal: a search is run to read them.
    run && h("section", { style: "margin-top:22px" },
      h("div", { class: "row between", style: "margin-bottom:10px" },
        h("h3", { class: "lbl", style: "margin:0" }, run.error ? "Run failed" : plural(run.count || 0, "match", "matches") + " for “" + run.name + "”"),
        h("button", { type: "button", onclick: () => { s.run = null; render(); } }, icon("x"), "Close")),
      run.error ? note("err", run.error)
        : memoryList((run.results || []).map(r => r.memory), h("div", { class: "meta" }, "Nothing matches this search right now."))));
}

// --- Dialogs (#1651) ----------------------------------------------------------

function dialogsView() {
  const d = S.dlg;
  const when = iso => { const t = new Date(iso); return isNaN(t.getTime()) ? iso : t.toLocaleString(); };
  if (d.reading || d.readError) {
    const r = d.reading;
    return h("div", null,
      h("button", { type: "button", style: "margin-bottom:14px", onclick: () => go("sources") }, "← Back to dialogs"),
      d.readError && note("err", d.readError),
      r && h("div", null,
        h("h2", { style: "font-size:22px;margin-bottom:4px" }, r.title || "Untitled dialog"),
        h("div", { class: "meta", style: "margin-bottom:14px" },
          "capture " + r.capture_id + (r.summary ? " · summary " + r.summary.id : "") + " · " + plural(r.parts.length, "part") + " · read-only"),
        h("div", { class: "stack" }, r.parts.map(p => h("section", { class: "panel" },
          h("div", { class: "meta", style: "margin-bottom:8px" }, p.source + " · " + when(p.created_at) + (p.chunk_index != null ? " · chunk " + p.chunk_index : "")),
          h("pre", null, p.content))))));
  }
  const items = d.page.items || [];
  const ranged = d.since || d.until;
  return h("div", null,
    h("div", { class: "head", style: "align-items:flex-end" }, h("h2", null, "Dialogs"),
      h("form", { class: "row", style: "align-items:flex-end", onsubmit: e => { e.preventDefault(); setDialogWindow(d.draftSince, d.draftUntil); } },
        h("label", null, h("span", { class: "lbl" }, "From"), h("input", { type: "date", k: "dlg-since", value: d.draftSince, style: "width:160px", oninput: e => { d.draftSince = e.target.value; } })),
        h("label", null, h("span", { class: "lbl" }, "To"), h("input", { type: "date", k: "dlg-until", value: d.draftUntil, style: "width:160px", oninput: e => { d.draftUntil = e.target.value; } })),
        h("button", { class: "primary", type: "submit" }, "Filter"),
        ranged && h("button", { type: "button", onclick: () => { d.draftSince = d.draftUntil = ""; setDialogWindow("", ""); } }, "Clear"))),
    // The unfiltered list keeps stored-timestamp order; only a date range is
    // sorted by exact time (see dialog_browse::list).
    h("p", { class: "meta", style: "margin:0 0 12px" },
      (ranged ? "Newest first" : "Latest first by stored timestamp; set a date range for exact time order") +
      (d.page.total != null ? " · " + plural(d.page.total, "dialog") : "") + ". Open one to read it whole."),
    d.error && note("err", d.error),
    h("div", { class: "stack" }, items.map(it =>
      h("button", { class: "mem", type: "button", style: "display:block;text-align:left;width:100%", disabled: !it.capture_id,
        title: it.capture_id ? "Read this dialog" : "This row has no capture id", onclick: () => it.capture_id && go("sources", it.capture_id) },
        h("div", { class: "row between" }, h("b", null, it.title || "Untitled dialog"), h("span", { class: "meta" }, it.source + " · " + when(it.created_at))),
        h("div", { class: "body", style: "color:var(--mute)" }, it.preview + (it.chars > it.preview.length ? "…" : "")),
        h("div", { class: "meta" }, it.chars.toLocaleString() + " chars"))),
      items.length === 0 && !d.loading && !d.error && empty(ranged ? "No dialogs in this range" : "No dialogs yet", "")),
    (d.offset > 0 || d.page.has_more) && h("div", { class: "row", style: "justify-content:center;margin-top:14px" },
      h("button", { type: "button", disabled: d.offset === 0, onclick: () => setDialogOffset(Math.max(0, d.offset - DIALOG_PAGE)) }, "← Newer"),
      h("button", { type: "button", disabled: !d.page.has_more, onclick: () => setDialogOffset(d.offset + DIALOG_PAGE) }, "Older →")));
}

// --- Shell screens (#1686): Today, Item, Admin and the ones still to come ----

/** A view whose slice has not shipped: what it will be, and where to go now. */
function comingView(title, card, text, now) {
  return h("div", { class: "empty" }, h("b", null, title + " is coming"), text + " (card " + card + ").",
    now && h("div", { class: "row", style: "justify-content:center;margin-top:16px" },
      now.map(([label, view]) => h("a", { class: "btn", href: routeHash(view) }, label))));
}

/** Today until its slice (#1687) lands: what is due, from the reminders screen. */
function todayView() {
  return h("div", null,
    note("info", "The full Today view, a daily feed and what waits on you, is coming (card #1687). Until then it shows your reminders."),
    h("div", { style: "margin-top:14px" }, remindersView()));
}

/** `#item-<id>`: one memory. The StretchText ladder replaces this (#1691). */
function itemView() {
  const it = S.item;
  return h("div", null,
    h("div", { class: "head" }, h("h2", null, "Memory"), h("a", { class: "btn", href: routeHash("search") }, "← Search")),
    !S.arg && empty("No memory named", "Open one from a list, or press " + (MAC ? "⌘K" : "Ctrl K") + " and type its id."),
    it.error && note("err", it.error),
    it.loading && h("div", { role: "status" }, spinner(), " Loading " + it.id),
    it.memory && memoryCard(it.memory));
}

function adminView() {
  const page = ADMIN_PAGES.find(p => p.id === S.arg) || ADMIN_PAGES[0];
  const body = { stats: statsView, projects: projectsView, searches: searchesView, key: keyPage }[page.id];
  return h("div", null,
    h("nav", { class: "subnav", "aria-label": "Admin" }, ADMIN_PAGES.map(p =>
      h("a", { href: routeHash("admin", p.id), "aria-current": p === page ? "page" : null }, p.label))),
    body());
}

/** The API key: change it or forget it in this browser. */
function keyPage() {
  return h("div", null,
    h("div", { class: "head" }, h("h2", null, "API key")),
    h("section", { class: "panel stack" },
      h("p", { style: "margin:0" }, apiKey ? "A key is kept in this browser. Requests send it as a bearer token." : "No key is kept in this browser. A request that needs one asks for it."),
      h("div", { class: "row" },
        h("button", { class: "primary", type: "button", onclick: () => askForKey().then(ok => ok && reloadAll()) }, apiKey ? "Change key" : "Enter key"),
        apiKey && h("button", { type: "button", onclick: () => { setApiKey(""); render(); } }, "Forget key"))));
}
