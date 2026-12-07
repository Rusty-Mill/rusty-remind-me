// Dashboard: the Explore constellation's pure logic (#1315). No DOM, so Node
// unit-tests it: the /api/graph query for a focus and the filters, where each
// star sits, how big it is, which stars get a label at a zoom, the cluster
// star for members the cap left out, and hit-testing.
//
// Scale comes from never drawing everything: every level is one capped
// /api/graph read around a focus (at most SKY_CAP nodes), members past the
// cap fold into one cluster star, and labels thin out as the view zooms out.
"use strict";

/** Nodes one level asks for; the server clamps to 500. */
const SKY_CAP = 300;
/** Labels drawn at zoom 1; more appear as the view zooms in. */
const SKY_LABELS = 24;
/** Time filter choices: [value, label]; the value is a `since` phrase. */
const SKY_SINCE = [["", "Any time"], ["7d", "Past week"], ["30d", "Past month"], ["365d", "Past year"]];

/** The /api/graph query for `focus` ({kind, id}) under `filters`. */
function skyQuery(focus, filters = {}) {
  const q = new URLSearchParams({ kind: focus.kind, depth: "1", cap: String(SKY_CAP) });
  if (focus.kind !== "root") q.set("id", focus.id);
  for (const k of ["project", "category", "source", "since"]) if (filters[k]) q.set(k, filters[k]);
  return "/graph?" + q;
}

/** A stable number for `s`, so a star keeps its place and hue across renders. */
function skyHash(s) {
  let h = 2166136261;
  for (const c of String(s)) h = Math.imul(h ^ c.codePointAt(0), 16777619);
  return h >>> 0;
}

/** A topic's hue, 0-359, from its id. */
const skyHue = id => skyHash(id) % 360;

/** The children of the focus, as stars: everything but the focus itself.
 * When the focus is a topic whose members the cap cut, one cluster star
 * stands for the rest. `graph.memberTotal` is the topic's direct members
 * under the filters, as /topics/members counts them (the focus node's own
 * count spans its subtree and ignores filters); without it, no cluster. */
function skyStars(graph) {
  if (!graph || !graph.nodes) return [];
  const stars = graph.nodes.filter(n => n.id !== graph.focus);
  const focus = graph.nodes.find(n => n.id === graph.focus);
  const shownMembers = stars.filter(n => n.kind === "memory").length;
  if (focus && focus.kind === "topic" && graph.truncated && Number.isFinite(graph.memberTotal)) {
    const rest = Math.max(0, graph.memberTotal - shownMembers);
    if (rest > 0) stars.push({ id: "more:" + focus.id, kind: "more", label: rest.toLocaleString("en-US") + " more", count: rest, topic: focus.id });
  }
  return stars;
}

/** A star's radius in px at zoom 1. Topics and clusters by the square root
 * of their size against the largest; memories and entities small and even. */
function skyRadius(star, maxCount, R) {
  const unit = R / 600;
  if (star.kind === "memory") return 4 * unit;
  if (star.kind === "entity") return 6 * unit;
  return (10 + 34 * Math.sqrt((star.count || 1) / Math.max(1, maxCount))) * unit;
}

/** Positions for `stars` in a W×H box. Topics (and the cluster) on a ring,
 * biggest first; memories and entities on a sunflower spiral inside it, so
 * 500 of them still do not overlap. Deterministic: the same graph lays out
 * the same way. */
function skyLayout(stars, W, H) {
  const cx = W / 2, cy = H / 2, R = Math.min(W, H);
  const big = stars.filter(s => s.kind === "topic" || s.kind === "more");
  const small = stars.filter(s => s.kind !== "topic" && s.kind !== "more");
  const maxCount = Math.max(1, ...big.map(s => s.count || 1));
  const ring = small.length ? 0.46 : 0.3;
  const out = [];
  big.forEach((s, i) => {
    const a = (i / big.length) * Math.PI * 2 + 0.4;
    const r = R * ring * (big.length < 4 && !small.length ? 0.7 : 1) * (0.85 + (skyHash(s.id) % 100) / 400);
    out.push({ ...s, x: cx + Math.cos(a) * r * 1.3, y: cy + Math.sin(a) * r, r: skyRadius(s, maxCount, R) });
  });
  const golden = Math.PI * (3 - Math.sqrt(5));
  const spread = R * (big.length ? 0.27 : 0.42);
  small.forEach((s, i) => {
    const d = spread * Math.sqrt((i + 0.5) / small.length), a = i * golden;
    out.push({ ...s, x: cx + Math.cos(a) * d * 1.3, y: cy + Math.sin(a) * d, r: skyRadius(s, maxCount, R) });
  });
  return out;
}

/** Memories labelled at zoom 1 when a level has no more than this many. */
const SKY_FEW = 12;
/** Zoom past which every star is labelled. */
const SKY_ALL_LABELS = 3;

/** The ids of stars that get a label at `zoom`. Topics and clusters, the
 * biggest first, more as the view zooms in; memories and entities only when
 * there are few of them, or once zoomed in past SKY_ALL_LABELS, so a dense
 * level is not a pile of text. The star under the pointer is always
 * labelled by the painter. */
function skyLabelled(stars, zoom) {
  if (zoom >= SKY_ALL_LABELS) return new Set(stars.map(s => s.id));
  const big = stars.filter(s => s.kind === "topic" || s.kind === "more");
  const small = stars.filter(s => s.kind !== "topic" && s.kind !== "more");
  const n = Math.max(6, Math.round(SKY_LABELS * zoom * zoom));
  const order = big.map((s, i) => [s, i]).sort((a, b) => (b[0].r - a[0].r) || (a[1] - b[1]));
  const ids = order.slice(0, n).map(([s]) => s.id);
  if (small.length <= SKY_FEW) ids.push(...small.map(s => s.id));
  return new Set(ids);
}

/** The star under (x, y) in layout space, the smallest first when they
 * overlap; -1 for none. `slack` widens the target for a finger. */
function skyHit(stars, x, y, slack = 8) {
  let best = -1, bestR = Infinity;
  stars.forEach((s, i) => {
    if (Math.hypot(s.x - x, s.y - y) <= s.r + slack && s.r < bestR) { best = i; bestR = s.r; }
  });
  return best;
}

/** What a click on `star` does: go deeper, open a memory or entity, or list
 * a cluster's members. */
function skyAction(star) {
  if (!star) return null;
  if (star.kind === "topic") return { type: "focus", focus: { kind: "topic", id: star.id, label: star.label } };
  if (star.kind === "memory") return { type: "item", id: star.id };
  if (star.kind === "entity") return { type: "entity", name: star.label };
  if (star.kind === "more") return { type: "members", topic: star.topic };
  return null;
}

const skyCount = (n, word, many = word + "s") => n + " " + (n === 1 ? word : many);

/** A line saying what the level shows. An empty unfiltered root means the
 * server has no topic tree yet, not that the filters hid everything. */
function skySummary(graph, stars, filtered = false) {
  if (!graph) return "";
  const topics = stars.filter(s => s.kind === "topic").length;
  const mems = stars.filter(s => s.kind === "memory").length;
  const parts = [];
  if (topics) parts.push(skyCount(topics, "topic"));
  if (mems) parts.push(skyCount(mems, "memory", "memories"));
  const more = stars.find(s => s.kind === "more");
  if (more) parts.push(more.label);
  if (parts.length) return parts.join(" · ");
  if (graph.focus === "root" && !filtered) return "No topics yet: this server's topic tree has not been built.";
  return filtered ? "Nothing here under these filters." : "Nothing here.";
}

/** The status line under the sky: `skySummary` of a graph read for the
 * current state (`key`), or nothing while a read is in flight, after one
 * failed, or for a graph an older state read: a stale empty graph must not
 * claim the topic tree is unbuilt. */
function skyStatusLine(sky, key, filtered) {
  if (sky.loading || sky.error || !sky.graph || sky.graph.key !== key) return "";
  return skySummary(sky.graph, skyStars(sky.graph), filtered);
}

if (typeof module !== "undefined") {
  module.exports = { SKY_CAP, SKY_LABELS, SKY_FEW, SKY_ALL_LABELS, SKY_SINCE, skyQuery, skyHash, skyHue, skyStars, skyRadius, skyLayout, skyLabelled, skyHit, skyAction, skySummary, skyStatusLine };
}
