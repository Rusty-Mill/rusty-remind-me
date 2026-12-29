// Dashboard: Admin (#1693), the one quiet place for plumbing. Server status,
// backups and export; stats and vitality; wiki upkeep (the maintainer brief,
// watermark and Mark integrated); projects; saved searches; keys and clients.
// Nothing here shows on an everyday screen, and the database path shows
// nowhere else.
//
// Backup, reindex, archive pruning, API keys and client revocation are
// buttons on POST /api/admin/{verb} (card #1696, D233). The route takes only
// an admin-scoped key, issued on the host and typed here for one admin
// session: held in memory, never stored, dropped on leaving Admin (api.js).
// A key that is not one gets the command that issues it.
"use strict";

function adminView() {
  const page = ADMIN_PAGES.find(p => p.id === S.arg) || ADMIN_PAGES[0];
  const body = { server: serverPage, stats: statsView, wiki: wikiUpkeepPage, projects: projectsView, searches: searchesView, key: keyPage }[page.id];
  return h("div", null,
    h("nav", { class: "subnav", "aria-label": "Admin" }, ADMIN_PAGES.map(p =>
      h("a", { href: routeHash("admin", p.id), "aria-current": p === page ? "page" : null }, p.label))),
    body());
}

const adminPanel = (title, ...body) => h("section", { class: "panel", style: "margin-top:14px" }, h("h3", null, title), ...body);
const kv = (label, value, extra) => h("div", null, label + " ", h("code", null, value), extra || "");

/** A copyable command, for the one thing only the host can do. */
function copyCommand(cmd) {
  const copy = async e => {
    const btn = e.currentTarget;
    try { await navigator.clipboard.writeText(cmd); btn.textContent = "Copied"; }
    catch (_) { btn.textContent = "Select and copy"; }
    setTimeout(() => { btn.textContent = "Copy"; }, 1500);
  };
  return h("div", { class: "row copy" }, h("code", { class: "grow" }, cmd), h("button", { type: "button", onclick: copy, "aria-label": "Copy the command" }, "Copy"));
}

/** Shown once a key was refused as not an admin key. */
function notAdminNote() {
  if (!S.admin.notAdmin) return null;
  return h("div", { class: "note warn stack tight", role: "status" },
    h("div", null, "That key is not an admin key. Issue one on the server, then start the session with it."),
    copyCommand(adminCommand("api-key", ADMIN_KEY_ARGS)));
}

/** The admin session: start it with an admin key, or end it. */
function adminSessionBar() {
  const on = !!adminKey;
  return h("div", { class: "row between", style: "margin-bottom:10px" },
    h("div", { class: "grow meta" }, on
      ? "Admin session on. The admin key is held in this tab only, and leaving Admin ends the session."
      : "These buttons need an admin key for this session. It is never stored: a reload or leaving Admin forgets it."),
    on
      ? h("button", { type: "button", disabled: !!S.admin.running, onclick: () => { endAdminSession(); render(); } }, "End admin session")
      : h("button", { class: "primary", type: "button", onclick: () => openModal({ kind: "adminKey" }) }, "Start admin session"));
}

/** What an action did last, or why it failed. */
function outcomeNote(o) {
  if (!o) return null;
  return o.err ? note("err", o.err) : note("ok", o.ok);
}

/** A maintenance button, with what it does and its last outcome. */
function actionRow(action) {
  const a = S.admin, busy = a.running === action.label;
  const run = () => action.confirm ? openModal({ kind: "adminConfirm", action }) : runAdminAction(action);
  return h("div", { class: "cmd" },
    h("div", { class: "row between" },
      h("div", { class: "grow" }, h("b", null, action.label), h("div", { class: "meta" }, action.text)),
      h("button", { type: "button", class: action.confirm && action.args.dry_run === false ? "danger" : null, disabled: !!a.running || !adminKey, onclick: run },
        busy ? spinner() : icon("play"), action.label)),
    outcomeNote(a.outcomes[action.label]));
}

/** Subsystem state as words: a subsystem this build never had says "not
 * implemented", not "stopped". */
function subsystem(label, s) {
  if (!s) return null;
  if (typeof s.running === "boolean") return kv(label, s.running ? "running" : (s.enabled === false ? "off" : "stopped"));
  return h("div", { title: s.reason || "" }, label + " ", h("code", null, s.state === "active" ? "active" : "not implemented"));
}

function serverPage() {
  const a = S.admin, s = a.status;
  return h("div", null,
    h("div", { class: "head" }, h("h2", null, "Server"),
      h("button", { type: "button", disabled: a.loading, onclick: loadServerStatus }, a.loading && spinner(), "Refresh")),
    a.error && note("err", a.error),
    !s && !a.error && h("div", { role: "status", class: "meta" }, spinner(), " Reading the server status"),
    s && h("div", { class: "grid2" },
      h("section", { class: "panel" }, h("h3", null, "Status"), h("div", { class: "kv" },
        kv("Version", s.version),
        kv("Commit", s.commit),
        kv("Memories", s.memory_count),
        kv("Schema", s.schema_version, s.schema_current ? " (current)" : h("b", { style: "color:var(--red)" }, " not current: this build expects " + s.expected_schema_version)),
        subsystem("Scheduler", s.scheduler), subsystem("Watcher", s.watcher),
        subsystem("MCP", s.mcp), subsystem("Embeddings", s.embeddings))),
      h("section", { class: "panel" }, h("h3", null, "Storage and backups"), h("div", { class: "kv" },
        kv("Database", s.database_path || "in memory", s.database_exists ? "" : " (missing)"),
        s.database_bytes != null && kv("Size", (s.database_bytes / 1048576).toFixed(1) + " MB"),
        kv("Backups", s.backup_count, s.latest_backup ? " · latest " + formatWhen(s.latest_backup.created_at) : ""),
        s.backup_dir && kv("Backup folder", s.backup_dir),
        kv("API", window.location.origin)))),
    adminPanel("Export",
      h("p", { class: "meta", style: "margin:-6px 0 10px" }, "Every live memory with the entity graph; deleted and superseded ones are left out, so an export can be imported again."),
      a.exportError && note("err", a.exportError),
      h("div", { class: "row" }, ["json", "jsonl"].map(f =>
        h("button", { type: "button", disabled: !!a.exporting, onclick: () => exportMemories(f) }, a.exporting === f ? spinner() : icon("download"), "Download " + f.toUpperCase())))),
    adminPanel("Maintenance",
      h("p", { class: "meta", style: "margin:-6px 0 10px" }, "These run on the server."),
      adminSessionBar(),
      notAdminNote(),
      h("div", { class: "stack" }, ADMIN_ACTIONS.map(actionRow))));
}

/** The wiki's plumbing: the brief for a Claude session, the watermark and
 * Mark integrated, behind a disclosure. The Wiki screen has the one button. */
function wikiUpkeepPage() {
  const w = S.wiki.status;
  return h("div", null,
    h("div", { class: "head" }, h("h2", null, "Wiki upkeep")),
    h("section", { class: "panel" }, h("div", { class: "kv" },
      kv("Pages", w.pages || 0), kv("Pending memories", w.pending_compile || 0)),
      h("p", { class: "meta" }, "Compile with the local model from the Wiki screen. ", h("a", { href: routeHash("wiki") }, "Go to Wiki"))),
    h("details", { class: "panel adv", style: "margin-top:14px" },
      h("summary", null, "Advanced: maintainer brief, watermark and Mark integrated"),
      h("p", null, "The brief lists the pending memories for a Claude session to write up with ", h("code", null, "remind_me_wiki_write"),
        ". Mark integrated moves the watermark past that batch once its pages exist."),
      h("button", { type: "button", onclick: () => openModal({ kind: "compile" }) }, icon("edit"), "Open the maintainer brief")));
}

/** The browser's own key, then the server's keys and connected clients. */
function keyPage() {
  const a = S.admin;
  return h("div", null,
    h("div", { class: "head" }, h("h2", null, "Keys and clients")),
    h("section", { class: "panel stack" },
      h("h3", { style: "margin:0" }, "This browser"),
      h("p", { style: "margin:0" }, apiKey ? "A key is kept in this browser. Requests send it as a bearer token." : "No key is kept in this browser. A request that needs one asks for it."),
      h("div", { class: "row" },
        h("button", { class: "primary", type: "button", onclick: () => askForKey().then(ok => ok && reloadAll()) }, apiKey ? "Change key" : "Enter key"),
        apiKey && h("button", { type: "button", onclick: () => { setApiKey(""); render(); } }, "Forget key"))),
    adminPanel("API keys and connected clients",
      h("p", { class: "meta", style: "margin:-6px 0 10px" }, "Named keys and the remote connector's clients."),
      adminSessionBar(),
      notAdminNote(),
      issuedNote(a.issued),
      outcomeNote(a.outcomes.keys),
      adminKey && h("div", { class: "row" },
        h("button", { type: "button", disabled: !!a.running, onclick: loadKeysAndClients }, a.running === "keys" ? spinner() : null, a.keys ? "Refresh" : "Show keys and clients"),
        h("button", { class: "primary", type: "button", disabled: !!a.running, onclick: () => openModal({ kind: "issueKey" }) }, icon("plus"), "Issue a key")),
      a.keys && keyList(a.keys),
      a.clients && clientList(a.clients)));
}

/** A key just issued: shown here once, until dismissed. Only its hash is
 * stored, so it cannot be shown again. */
function issuedNote(k) {
  if (!k) return null;
  return h("div", { class: "note ok stack tight", role: "status" },
    h("div", null, "Issued ", h("b", null, k.name), " (" + k.scope + "). Copy it now: it is shown only this once."),
    copyCommand(k.key),
    h("div", null, h("button", { type: "button", onclick: () => { S.admin.issued = null; render(); } }, "I have copied it")));
}

function keyList(keys) {
  return h("div", { class: "stack tight", style: "margin-top:12px" },
    h("span", { class: "lbl" }, plural(keys.length, "named key")),
    keys.map(k => h("div", { class: "row between" },
      h("div", { class: "grow" }, h("b", null, k.name), h("span", { class: "meta" }, " " + k.scope + " · " + formatDay(k.created_at))),
      h("button", { class: "danger", type: "button", onclick: () => openModal({ kind: "revokeKey", name: k.name }) }, "Revoke"))),
    keys.length === 0 && h("div", { class: "meta" }, "No named keys. The flat key in the server's configuration always works."));
}

function clientList(clients) {
  return h("div", { class: "stack tight", style: "margin-top:12px" },
    h("span", { class: "lbl" }, plural(clients.length, "connected client")),
    clients.map(c => h("div", { class: "row between" },
      h("div", { class: "grow" }, h("b", null, c.client_name || c.client_id), h("span", { class: "meta" }, " " + plural((c.access_tokens || 0) + (c.refresh_tokens || 0), "token"))),
      h("button", { class: "danger", type: "button", onclick: () => openModal({ kind: "revokeClient", client: c }) }, "Revoke"))),
    clients.length === 0 && h("div", { class: "meta" }, "No clients have connected through the remote connector."));
}

// --- Stats --------------------------------------------------------------------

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
  // Until the first read lands a tile reads "…", not a false 0 (#1731); a
  // failed read reads "unavailable", with a Retry (the next visit retries too).
  const state = panelState("stats");
  const tile = (label, value) => h("div", { class: "tile" }, h("span", { class: "lbl" }, label),
    h("div", { class: "v" }, state === "loaded" ? value : state === "failed" ? "unavailable" : "…"));
  const failed = PANEL_KEYS.filter(k => panelState(k) === "failed");
  const panel = (title, ...body) => h("section", { class: "panel", style: "margin-top:14px" }, h("h3", null, title), ...body);
  return h("div", null,
    h("div", { class: "head" }, h("h2", null, "Memory statistics")),
    failed.length > 0 && h("div", { class: "row between" }, note("err", "Could not load: " + failed.join(", ") + "."),
      h("button", { type: "button", onclick: () => ensurePanels() }, "Retry")),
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
    digestPanel());
}

/** remind_me_digest, on demand: what is new and what is due. */
function digestPanel() {
  const o = S.ops, d = o.digest;
  return h("section", { class: "panel", style: "margin-top:14px" },
    h("div", { class: "row between", style: "margin-bottom:12px" }, h("h3", { style: "margin:0" }, "Digest"),
      h("button", { class: "primary", type: "button", disabled: o.running, onclick: runDigest }, o.running ? spinner() : icon("play"), d ? "Run again" : "Run")),
    o.error && note("err", o.error),
    !d && !o.error && h("div", { class: "meta" }, "Runs remind_me_digest. A digest never includes sensitive memories."),
    d && h("div", { class: "grid2" },
      h("div", null, h("span", { class: "lbl" }, (d.recent_total || 0) + " new in " + d.since_days + " days"),
        h("div", { class: "stack tight facts" }, (d.recent_memories || []).map(m => h("div", null, catBadge(m.category), h("div", null, truncate(m.content, 160)))),
          (d.recent_memories || []).length === 0 && h("div", { class: "meta" }, "Nothing new in this window."))),
      h("div", null, h("span", { class: "lbl" }, "Reminders"),
        h("div", { class: "kv" },
          h("div", null, (d.reminders_overdue || []).length + " overdue · " + (d.reminders_upcoming || []).length + " upcoming"),
          (d.reminders_overdue || []).map(r => h("div", null, "Overdue " + formatWhen(r.remind_at) + ": " + r.content)),
          (d.reminders_upcoming || []).map(r => h("div", null, "Upcoming " + formatWhen(r.remind_at) + ": " + r.content))))));
}
