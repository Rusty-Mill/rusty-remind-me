// Dashboard: the Search screen's pure logic (#1689). No DOM, no fetch, no
// state, like logic.js, and unit-tested under Node (tests/dashboard_js/
// search.test.js). Uses memoryKind and addTag from logic.js, which loads
// first.
//
// A search is the rail's query plus filter chips. `filters` is
// `{ category, tags, entity, since, until, writer, type }`; the project is
// the shell's chip. `since` and `until` are kept as the server reads them,
// so a saved window no date chip names (an RFC 3339 time, `2d`) runs as
// stored. Every chip is a parameter of GET /api/memories/search
// (D237); with no query and no chip the screen lists GET /api/memories,
// newest first.
"use strict";

const SL = (() => {
  const L = typeof module !== "undefined" ? require("./logic.js") : { memoryKind, addTag };

  /** Results per page. The routes cap a page at 100. */
  const PAGE = 20;

  /** Date chips: id, label, and the date phrase the server resolves in its
   * own calendar (REMIND_ME_TZ), so a saved "Past 7 days" stays rolling. */
  const WHEN = [
    ["today", "Today", "today"],
    ["yesterday", "Yesterday", "yesterday"],
    ["7d", "Past 7 days", "past 7 days"],
    ["last-week", "Last week", "last week"],
    ["30d", "Past 30 days", "past 30 days"],
  ];

  const emptyFilters = () => ({ category: "", tags: [], entity: "", since: "", until: "", writer: "", type: "" });

  const whenOf = id => WHEN.find(([w]) => w === id);
  const whenPhrase = id => (whenOf(id) || [])[2] || "";
  /** What the date chip says for a window: the chip's own label when one
   * names it, else the bounds as given. "" when there is no window. */
  function windowLabel(since, until) {
    const chip = !until && WHEN.find(([, , p]) => p === since);
    if (chip) return chip[1].toLowerCase();
    if (since && until) return since + " to " + until;
    return since ? "since " + since : until ? "until " + until : "";
  }

  /** Whether anything narrows the search. */
  const narrowed = (q, f, project) =>
    Boolean(String(q).trim() || project || f.category || f.tags.length || f.entity || f.since || f.until || f.writer || f.type);

  /** An entity as the search route's `entity:` token, quoted when it has a
   * space (fts::extract_entity_token). */
  function entityToken(entity) {
    const e = String(entity || "").trim().replace(/"/g, "");
    if (!e) return "";
    return "entity:" + (/\s/.test(e) ? '"' + e + '"' : e);
  }

  /** The text the search route gets: the query, then the entity token. */
  const searchText = (q, entity) => [String(q).trim(), entityToken(entity)].filter(Boolean).join(" ");

  /** Who wrote it: `human` reads as "You", a model as its id. */
  function writerLabel(writtenBy) {
    const w = String(writtenBy || "unknown");
    if (w === "human") return "You";
    if (w.startsWith("model:")) return w.slice(6) || "a model";
    if (w.startsWith("importer:")) return "import: " + w.slice(9);
    return w;
  }

  /** The chips to show, project first, each `{ key, value, label }`. */
  function chips(f, project = "") {
    const chip = (key, value, label) => ({ key, value, label });
    return [
      project && chip("project", project, "project: " + project),
      f.category && chip("category", f.category, "category: " + f.category),
      ...f.tags.map(t => chip("tags", t, "#" + t)),
      f.entity && chip("entity", f.entity, "entity: " + f.entity),
      f.type && chip("type", f.type, "type: " + f.type),
      f.writer && chip("writer", f.writer, "writer: " + writerLabel(f.writer)),
      (f.since || f.until) && chip("when", f.since, "when: " + windowLabel(f.since, f.until)),
    ].filter(Boolean);
  }

  /** `f` with one chip set. A tag adds (lower-cased, once); a date chip,
   * by its id, replaces the whole window; the rest replace. */
  function withChip(f, key, value) {
    const v = String(value || "").trim();
    if (!v) return f;
    if (key === "tags") return { ...f, tags: L.addTag(f.tags, v) };
    if (key === "when") return whenPhrase(v) ? { ...f, since: whenPhrase(v), until: "" } : f;
    return { ...f, [key]: v };
  }

  /** `f` with one chip taken off. */
  function withoutChip(f, key, value) {
    if (key === "tags") return { ...f, tags: f.tags.filter(t => t !== value) };
    if (key === "when") return { ...f, since: "", until: "" };
    return { ...f, [key]: "" };
  }

  /** The request for one page, as a path under /api. */
  function request(q, f, project, offset) {
    const qs = new URLSearchParams();
    const search = narrowed(q, f, project);
    if (search) {
      const set = (name, v) => { if (v) qs.set(name, v); };
      set("q", searchText(q, f.entity));
      set("project", project);
      set("category", f.category);
      set("tags", f.tags.join(","));
      set("memory_type", f.type);
      set("written_by", f.writer);
      set("since", f.since);
      set("until", f.until);
    }
    qs.set("limit", String(PAGE));
    qs.set("offset", String(Math.max(0, offset | 0)));
    return (search ? "/memories/search?" : "/memories?") + qs.toString();
  }

  /** "21–40 of 57", or "No results". */
  function pageLabel(total, offset, count) {
    if (!total || !count) return "No results";
    return (offset + 1) + "–" + (offset + count) + " of " + total;
  }

  /** The body for POST /api/saved-searches: the query and every chip. */
  function savedInput(name, q, f, project, watch) {
    const blank = v => v || null;
    return {
      name: String(name).trim(),
      query: String(q).trim(),
      category: blank(f.category),
      tags: f.tags.length ? [...f.tags] : null,
      entity: blank(f.entity),
      project: blank(project),
      written_by: blank(f.writer),
      memory_type: blank(f.type),
      since: blank(f.since),
      until: blank(f.until),
      watch: Boolean(watch),
    };
  }

  /** A saved search as the screen's query, chips and project, its window
   * kept as stored. */
  function fromSaved(saved) {
    const fl = saved.filters || {};
    return {
      q: String(saved.query || "").trim(),
      project: fl.project || "",
      filters: {
        ...emptyFilters(),
        category: fl.category || "",
        tags: [...(fl.tags || [])],
        entity: fl.entity || "",
        writer: fl.written_by || "",
        type: fl.memory_type || "",
        since: fl.since || "",
        until: fl.until || "",
      },
    };
  }

  /** Where it came in: the client, else the source. */
  const surfaceOf = m => [m.client, m.source].find(v => v && v !== "unknown") || "";

  /** What a result card says above its text. */
  function resultMeta(m) {
    return { kind: L.memoryKind(m), writer: writerLabel(m.written_by), surface: surfaceOf(m), at: m.created_at || "" };
  }

  /** Counts on this page, most first, each `[value, label, n]`. Type and
   * writer values are chip values; surface is shown only. */
  function facets(memories) {
    const count = (pick, label = v => v) => {
      const n = new Map();
      for (const m of memories) { const k = pick(m); if (k) n.set(k, (n.get(k) || 0) + 1); }
      return [...n].sort((a, b) => b[1] - a[1] || String(a[0]).localeCompare(String(b[0]))).map(([v, c]) => [v, label(v), c]);
    };
    return { type: count(m => m.memory_type), writer: count(m => m.written_by, writerLabel), surface: count(surfaceOf) };
  }

  return {
    PAGE, WHEN, emptyFilters, whenPhrase, windowLabel, narrowed, entityToken, searchText, writerLabel, chips,
    withChip, withoutChip, request, pageLabel, savedInput, fromSaved, surfaceOf, resultMeta, facets,
  };
})();

if (typeof module !== "undefined") module.exports = SL;
