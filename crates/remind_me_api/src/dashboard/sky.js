// Dashboard: Explore's constellation (#1315, D220, D242). Zoomed out, the
// top-level topics are a few large stars in a dark inset; a click, or a
// scroll in over a star, goes one level deeper (its subtopics and its own
// memories), and scrolling out at the widest zoom goes back up. A memory
// opens its Item, an entity its Explore page, and the cluster star for
// members the cap left out lists them beside the sky. Filters: the project
// chip, category, source and time, all read server-side by /api/graph.
//
// One canvas lives for the page: a render moves it, never rebuilds it, so the
// view keeps its zoom and pan across renders. Under it, the same stars as a
// list of buttons, for the keyboard and screen readers.
"use strict";

S.sky = {
  path: [{ kind: "root", id: "", label: "All topics" }], // crumbs; the last is the focus
  filters: { category: "", source: "", since: "" },
  graph: null, key: "", loading: false, error: null,
  members: null, // the cluster's list: {topic, key, page, loading, error}
};

const SKY = { canvas: null, ctx: null, stars: [], labels: new Set(), W: 0, H: 0, zoom: 1, panX: 0, panY: 0, hover: -1, frame: 0, drag: null };
const SKY_ZOOM_IN = 2.4;  // scrolled in this far over a topic: go into it
const SKY_ZOOM_OUT = 0.7; // scrolled out this far: go up a level
const reducedMotion = () => window.matchMedia && matchMedia("(prefers-reduced-motion: reduce)").matches;

/** What the current level depends on; a change means read it again. */
function skyKey() {
  const f = S.sky.filters, focus = S.sky.path[S.sky.path.length - 1];
  return [focus.kind, focus.id, S.project, f.category, f.source, f.since].join("\u0001");
}

let skyTicket = 0;
/** Read the focus's neighbourhood. Only the latest request may land. */
async function loadSky() {
  const sky = S.sky, key = skyKey(), ticket = ++skyTicket;
  sky.key = key; sky.loading = true; sky.error = null;
  if (sky.members && sky.members.key !== key) sky.members = null;
  render();
  try {
    const focus = sky.path[sky.path.length - 1];
    const graph = await api(skyQuery(focus, { ...sky.filters, project: S.project }));
    if (ticket !== skyTicket) return;
    if (!graph.error && focus.kind === "topic" && graph.truncated) graph.memberTotal = await skyMemberTotal(focus.id);
    if (ticket !== skyTicket) return;
    if (graph.error) { sky.error = graph.error; sky.graph = null; } else { graph.key = key; sky.graph = graph; }
  } catch (e) { if (ticket === skyTicket) { sky.error = "Could not read the graph: " + e.message; sky.graph = null; } }
  if (ticket !== skyTicket) return;
  sky.loading = false;
  SKY.zoom = 1; SKY.panX = 0; SKY.panY = 0; SKY.hover = -1;
  skyRelayout();
  render();
}

/** Go to `path`, the crumbs down to a new focus. */
function skyGo(path) {
  S.sky.path = path;
  S.sky.members = null;
  loadSky();
}

function skyAct(star) {
  if (S.sky.loading) return; // the stars on show belong to the level being left
  const act = skyAction(star);
  if (!act) return;
  if (act.type === "focus") skyGo([...S.sky.path, act.focus]);
  else if (act.type === "item") go("item", act.id);
  else if (act.type === "entity") go("explore", act.name);
  else if (act.type === "members") skyMembers(act.topic, 0);
}

/** The /topics/members query for `topic` under the project and filters. */
function skyMembersQuery(topic, limit, offset) {
  const q = new URLSearchParams({ topic, limit: String(limit), offset: String(offset) });
  for (const [k, v] of Object.entries({ project: S.project, ...S.sky.filters })) if (v) q.set(k, v);
  return "/topics/members?" + q;
}

/** How many direct members `topic` has under the filters, or undefined. */
async function skyMemberTotal(topic) {
  try {
    const page = await api(skyMembersQuery(topic, 1, 0));
    return page.error ? undefined : page.total;
  } catch (e) {
    console.warn("sky: could not count the members of " + topic, e);
    return undefined;
  }
}

/** One page of a topic's members, for its cluster star. A reply for a
 * panel since closed or replaced is dropped. */
async function skyMembers(topic, offset) {
  const prev = S.sky.members, key = skyKey();
  const m = S.sky.members = { topic, key, page: prev && prev.topic === topic && prev.key === key ? prev.page : null, loading: true, error: null };
  render();
  try {
    const page = await api(skyMembersQuery(topic, 50, offset));
    if (S.sky.members !== m) return;
    if (page.error) m.error = page.error; else m.page = page;
  } catch (e) { if (S.sky.members !== m) return; m.error = "Could not list the members: " + e.message; }
  m.loading = false; render();
}

// --- The canvas -----------------------------------------------------------------

function skyCanvas() {
  if (SKY.canvas) return SKY.canvas;
  const c = h("canvas", { class: "sky-canvas", "aria-hidden": "true" });
  SKY.canvas = c; SKY.ctx = c.getContext("2d");
  new ResizeObserver(skyResize).observe(c);
  c.addEventListener("pointermove", skyPointerMove);
  c.addEventListener("pointerdown", e => { SKY.drag = { x: e.clientX, y: e.clientY, panX: SKY.panX, panY: SKY.panY, moved: false }; });
  c.addEventListener("pointerup", skyPointerUp);
  c.addEventListener("pointerleave", () => { SKY.drag = null; if (SKY.hover !== -1) { SKY.hover = -1; skyDraw(); } });
  c.addEventListener("wheel", skyWheel, { passive: false });
  return c;
}

function skyResize() {
  const c = SKY.canvas, r = c.getBoundingClientRect(), d = window.devicePixelRatio || 1;
  if (!r.width || !r.height) return;
  SKY.W = r.width; SKY.H = r.height;
  c.width = Math.round(r.width * d); c.height = Math.round(r.height * d);
  SKY.ctx.setTransform(d, 0, 0, d, 0, 0);
  skyRelayout();
}

function skyRelayout() {
  if (!SKY.W) return;
  SKY.stars = skyLayout(skyStars(S.sky.graph), SKY.W, SKY.H);
  SKY.labels = skyLabelled(SKY.stars, SKY.zoom);
  skyDraw();
}

/** Screen point to layout point, through zoom about the centre and pan. */
function skyToLayout(px, py) {
  const cx = SKY.W / 2, cy = SKY.H / 2;
  return [(px - cx - SKY.panX) / SKY.zoom + cx, (py - cy - SKY.panY) / SKY.zoom + cy];
}

function skyPoint(e) {
  const r = SKY.canvas.getBoundingClientRect();
  return [e.clientX - r.left, e.clientY - r.top];
}

function skyPointerMove(e) {
  const d = SKY.drag;
  if (d && (Math.abs(e.clientX - d.x) + Math.abs(e.clientY - d.y) > 4 || d.moved)) {
    d.moved = true;
    SKY.panX = d.panX + e.clientX - d.x; SKY.panY = d.panY + e.clientY - d.y;
    skyDraw();
    return;
  }
  const i = skyHit(SKY.stars, ...skyToLayout(...skyPoint(e)), 8 / SKY.zoom);
  if (i !== SKY.hover) { SKY.hover = i; SKY.canvas.style.cursor = i >= 0 ? "pointer" : "grab"; skyDraw(); }
}

function skyPointerUp(e) {
  const d = SKY.drag; SKY.drag = null;
  if (d && d.moved) return;
  const i = skyHit(SKY.stars, ...skyToLayout(...skyPoint(e)), (e.pointerType === "touch" ? 16 : 8) / SKY.zoom);
  if (i >= 0) skyAct(SKY.stars[i]);
}

/** Zoom about the pointer; past the thresholds, go in or up a level. */
function skyWheel(e) {
  e.preventDefault();
  if (S.sky.loading) return;
  const [px, py] = skyPoint(e), [lx, ly] = skyToLayout(px, py);
  const zoom = Math.min(6, Math.max(0.5, SKY.zoom * Math.exp(-e.deltaY * 0.0015)));
  const hovered = SKY.stars[SKY.hover];
  if (zoom >= SKY_ZOOM_IN && hovered && hovered.kind === "topic") return skyAct(hovered);
  if (zoom <= SKY_ZOOM_OUT && S.sky.path.length > 1) return skyGo(S.sky.path.slice(0, -1));
  const cx = SKY.W / 2, cy = SKY.H / 2;
  SKY.zoom = zoom;
  SKY.panX = px - cx - (lx - cx) * zoom; SKY.panY = py - cy - (ly - cy) * zoom;
  SKY.labels = skyLabelled(SKY.stars, zoom);
  skyDraw();
}

/** Draw on the next frame, once however often asked. */
function skyDraw() {
  if (SKY.frame) return;
  SKY.frame = requestAnimationFrame(() => { SKY.frame = 0; skyPaint(); });
}

function skyTokens() {
  const st = getComputedStyle(SKY.canvas);
  const v = n => st.getPropertyValue(n).trim();
  return { bg: v("--sky-bg"), ink: v("--sky-ink"), mute: v("--sky-mute"), line: v("--sky-line"), core: v("--sky-core"), font: v("--ui") || "system-ui" };
}

function skyPaint() {
  const ctx = SKY.ctx, W = SKY.W, H = SKY.H;
  if (!ctx || !W) return;
  const t = skyTokens(), cx = W / 2, cy = H / 2, k = SKY.zoom;
  ctx.clearRect(0, 0, W, H);
  ctx.save();
  ctx.translate(cx + SKY.panX, cy + SKY.panY); ctx.scale(k, k); ctx.translate(-cx, -cy);
  const focusHue = S.sky.path.length > 1 ? skyHue(S.sky.path[1].id) : null;
  // Edges from the focus, faint: the level hangs off it.
  ctx.strokeStyle = t.line; ctx.lineWidth = 1 / k;
  for (const s of SKY.stars) { ctx.beginPath(); ctx.moveTo(cx, cy); ctx.lineTo(s.x, s.y); ctx.stroke(); }
  SKY.stars.forEach((s, i) => {
    const hue = focusHue === null ? skyHue(s.id) : focusHue;
    const big = s.kind === "topic" || s.kind === "more";
    if (big && !reducedMotion()) {
      const g = ctx.createRadialGradient(s.x, s.y, 0, s.x, s.y, s.r * 2.6);
      g.addColorStop(0, `hsla(${hue},80%,62%,.5)`); g.addColorStop(1, `hsla(${hue},80%,62%,0)`);
      ctx.fillStyle = g; ctx.beginPath(); ctx.arc(s.x, s.y, s.r * 2.6, 0, 7); ctx.fill();
    }
    ctx.fillStyle = s.kind === "memory" ? `hsl(${hue},70%,72%)` : s.kind === "more" ? t.mute : t.core;
    ctx.beginPath(); ctx.arc(s.x, s.y, big ? s.r * 0.5 : s.r, 0, 7); ctx.fill();
    if (i === SKY.hover) { ctx.strokeStyle = t.ink; ctx.lineWidth = 2 / k; ctx.beginPath(); ctx.arc(s.x, s.y, s.r + 5 / k, 0, 7); ctx.stroke(); }
    if (!SKY.labels.has(s.id) && i !== SKY.hover) return;
    const label = s.kind === "memory" ? truncate(s.label, 48) : s.label;
    ctx.font = `${big ? 600 : 500} ${(big ? 14 : 12) / k}px ${t.font}`; ctx.textAlign = "center";
    ctx.lineWidth = 4 / k; ctx.strokeStyle = t.bg; ctx.fillStyle = t.ink;
    const y = s.y + s.r + 16 / k;
    ctx.strokeText(label, s.x, y); ctx.fillText(label, s.x, y);
    if (s.kind === "topic") {
      ctx.font = `${12 / k}px ${t.font}`; ctx.fillStyle = t.mute;
      const n = s.count.toLocaleString("en-US");
      ctx.strokeText(n, s.x, y + 15 / k); ctx.fillText(n, s.x, y + 15 / k);
    }
  });
  ctx.restore();
}

// --- The view -------------------------------------------------------------------

function skyCrumbs() {
  const path = S.sky.path;
  return h("nav", { class: "sky-crumbs", "aria-label": "Topic path" }, path.map((p, i) => [
    i > 0 && h("span", { "aria-hidden": "true" }, "›"),
    h("button", { type: "button", "aria-current": i === path.length - 1 ? "location" : null, onclick: () => skyGo(path.slice(0, i + 1)) }, p.label),
  ]));
}

function skyFilters() {
  const f = S.sky.filters, st = S.mem.stats;
  const pick = (key, label, options) => h("label", { class: "row" }, h("span", { class: "lbl" }, label),
    h("select", { k: "sky-" + key, onchange: e => { f[key] = e.target.value; S.sky.members = null; loadSky(); } },
      options.map(([v, text]) => h("option", { value: v, selected: f[key] === v }, text))));
  const keys = obj => Object.keys(obj || {}).sort().map(k => [k, k]);
  return h("div", { class: "row sky-filters" },
    pick("category", "Category", [["", "Every category"], ...keys(st.categories)]),
    pick("source", "Source", [["", "Every source"], ...keys(st.sources)]),
    pick("since", "Time", SKY_SINCE));
}

function skyMembersPanel() {
  const m = S.sky.members;
  if (!m) return null;
  const p = m.page;
  return h("section", { class: "panel sky-members", "aria-label": "Members" },
    h("div", { class: "row between" }, h("h3", { style: "margin:0" }, (p ? p.total.toLocaleString("en-US") + " memories in " : "Memories in ") + m.topic.replace(/^topic:/, "")),
      h("button", { class: "icon", type: "button", onclick: () => { S.sky.members = null; render(); }, title: "Close", "aria-label": "Close" }, icon("x"))),
    m.error && note("err", m.error),
    m.loading && h("div", { role: "status", class: "meta" }, spinner(), " Loading"),
    p && h("div", { class: "stack tight" }, p.members.map(x =>
      h("a", { class: "sky-member", href: routeHash("item", x.id) }, catBadge(x.category), h("span", null, x.snippet)))),
    p && h("div", { class: "row between", style: "margin-top:10px" },
      h("span", { class: "meta" }, (p.offset + 1) + "–" + (p.offset + p.count) + " of " + p.total),
      h("div", { class: "row" },
        p.offset > 0 && h("button", { type: "button", disabled: m.loading, onclick: () => skyMembers(m.topic, Math.max(0, p.offset - p.limit)) }, "Newer"),
        p.has_more && h("button", { type: "button", disabled: m.loading, onclick: () => skyMembers(m.topic, p.offset + p.count) }, "Older"))));
}

/** Explore with no entity open: the constellation. */
/** Whether the project chip or a sky filter narrows what is shown. */
const skyFiltered = () => !!(S.project || Object.values(S.sky.filters).some(Boolean));

function skyView() {
  const sky = S.sky;
  if (sky.key !== skyKey() && !sky.loading) queueMicrotask(loadSky);
  const stars = skyStars(sky.graph);
  return h("div", null,
    h("div", { class: "head" }, h("h2", null, "Explore by topic"), skyFilters()),
    sky.error && note("err", sky.error),
    h("div", { class: "sky" },
      skyCanvas(),
      skyCrumbs(),
      sky.loading && h("div", { class: "sky-status", role: "status" }, spinner(), "Reading the graph"),
      h("div", { class: "sky-hint" }, "Click or scroll into a star to go deeper; scroll out to go up. Drag to pan.")),
    h("div", { class: "row between", style: "margin-top:8px" },
      h("span", { class: "meta", role: "status" }, skyStatusLine(sky, skyKey(), skyFiltered())),
      sky.graph && sky.graph.truncated && h("span", { class: "meta" }, "Capped at " + sky.graph.cap + " stars: narrow with the filters.")),
    skyMembersPanel(),
    h("nav", { class: "sky-list", "aria-label": "Stars" }, stars.map(s =>
      h("button", { type: "button", class: "sky-star k-" + s.kind, onclick: () => skyAct(s) },
        s.kind === "memory" ? truncate(s.label, 80) : s.label,
        s.kind === "topic" && h("span", { class: "n" }, s.count.toLocaleString("en-US"))))));
}
