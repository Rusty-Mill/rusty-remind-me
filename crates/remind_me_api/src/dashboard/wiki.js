// Dashboard: the Wiki screen (#1693). Browse and read pages with their links
// and backlinks, write and delete them, and compile the backlog with one
// button. The maintainer brief, the watermark and "Mark integrated" are
// plumbing: they live in Admin, Wiki upkeep (admin.js).
"use strict";

function wikiNavigate(slug) { S.wiki.q = ""; S.wiki.results = null; go("wiki", slug); }

function wikiSide() {
  const w = S.wiki, list = w.results || w.pages;
  return h("aside", { class: "side" },
    h("input", { type: "search", k: "wiki-q", value: w.q, placeholder: "Search wiki…", "aria-label": "Search wiki", style: "margin-bottom:10px",
      oninput: e => { w.q = e.target.value; wikiQueryChanged(); } }),
    h("button", { type: "button", style: "width:100%;justify-content:center;margin-bottom:12px", onclick: () => openModal({ kind: "wikiPage", page: null }) }, icon("plus"), "New page"),
    h("span", { class: "lbl" }, plural(list.length, "page")),
    h("div", { class: "stack tight" }, list.map(p =>
      h("button", { class: "sidebtn", type: "button", style: "display:block", "aria-current": String(!!w.current && w.current.slug === p.slug), onclick: () => wikiNavigate(p.slug) },
        p.title,
        p.summary && h("span", { class: "sub" }, p.snippet ? snippetParts(p.snippet).map(s => (s.bold ? h("b", null, s.text) : s.text)) : p.summary))),
      !w.loading && list.length === 0 && h("div", { class: "meta" }, w.q ? "No matches." : "No pages yet.")));
}

/** What waits to be compiled, one button, and the run's progress. */
function compileStrip() {
  const w = S.wiki, pending = w.status.pending_compile || 0;
  const line = compileLine(pending, w.run);
  // With a recent lane, a run takes only the lane's memories.
  const ready = w.status.since ? w.status.recent : pending;
  return h("section", { class: "compile", "aria-label": "Compile" },
    h("div", { class: "row between" },
      h("b", null, line.pending),
      h("button", { class: line.busy || !ready ? null : "primary", type: "button", disabled: line.busy || !ready || !w.run, onclick: startCompile },
        line.busy ? spinner() : icon("play"), line.busy ? "Compiling…" : "Compile now (local model)")),
    recentLane(),
    w.runError && note("err", w.runError),
    line.last && note(line.last.tone, line.last.text),
    compileLog());
}

/** The latest runs' steps, newest last. Times are the server's, in UTC. */
function compileLog() {
  if (!S.wiki.log.length) return null;
  return h("div", { class: "meta", "aria-label": "Compile log" },
    S.wiki.log.map(entry => h("div", null, logLine(entry))));
}

/** The date field that starts the recent lane, or what the lane holds. */
function recentLane() {
  const w = S.wiki, st = w.status, l = w.lane;
  if (st.since) return h("div", { class: "row between" },
    h("span", { class: "meta" }, laneLine(st)),
    h("button", { type: "button", onclick: () => setSince("none", false) }, "Drop recent lane"));
  return h("div", { class: "row", style: "gap:8px" },
    h("label", { class: "lbl", for: "wiki-since" }, "Compile recent first, since"),
    h("input", { type: "date", id: "wiki-since", k: "wiki-since", value: l.since, style: "width:auto",
      oninput: e => { l.since = e.target.value; l.preview = null; render(); } }),
    h("button", { type: "button", disabled: !l.since, onclick: () => setSince(l.since, true) }, "Count"),
    l.preview && h("span", { class: "meta" }, laneLine(l.preview)),
    l.preview && h("button", { type: "button", onclick: () => setSince(l.since, false) }, "Start"),
    l.error && note("err", l.error));
}

/** Inline spans as nodes: text nodes and elements only, so a page's content
 * can never become markup. [[links]] navigate; external links open apart. */
function mdInline(spans) {
  return spans.map(x => {
    switch (x.t) {
      case "code": return h("code", null, x.text);
      case "strong": return h("strong", null, mdInline(x.inl));
      case "em": return h("em", null, mdInline(x.inl));
      case "del": return h("del", null, mdInline(x.inl));
      case "a": return h("a", { href: x.href, target: "_blank", rel: "noopener noreferrer nofollow" }, mdInline(x.inl));
      case "wiki": return h("button", { class: "link", type: "button", onclick: () => wikiNavigate(x.slug) }, x.text);
      default: return x.text;
    }
  });
}

function mdBlocks(blocks) {
  return blocks.map(b => {
    switch (b.t) {
      case "h": return h("h" + b.level, null, mdInline(b.inl));
      case "hr": return h("hr");
      case "code": return h("pre", { class: "md-code" }, h("code", null, b.text));
      case "quote": return h("blockquote", null, mdBlocks(b.blocks));
      case "list": return h(b.ordered ? "ol" : "ul", null, b.items.map(it => h("li", null, mdBlocks(it))));
      case "table": return h("div", { class: "md-table" }, h("table", null,
        h("thead", null, h("tr", null, b.head.map((c, k) => h("th", { style: b.align[k] && "text-align:" + b.align[k] }, mdInline(c))))),
        h("tbody", null, b.rows.map(r => h("tr", null, r.map((c, k) => h("td", { style: b.align[k] && "text-align:" + b.align[k] }, mdInline(c))))))));
      default: return h("p", null, mdInline(b.inl));
    }
  });
}

const wikiBody = content => h("div", { class: "wiki" }, mdBlocks(MD.parseMarkdown(content)));

const linkList = (label, items, go) => items && items.length > 0 && h("div", { style: "margin-top:16px" },
  h("span", { class: "lbl" }, label), h("div", { class: "row", style: "gap:6px" }, items.map(it => linkPill(it.title || it.name, () => go(it)))));

function wikiPage(cur) {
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

function wikiView() {
  const w = S.wiki, cur = w.current;
  const none = w.pages.length === 0;
  return h("div", null,
    compileStrip(),
    cur ? wikiPage(cur) : h("div", { class: "empty" },
      h("b", null, none ? "The wiki has no pages yet" : "Pick a page"),
      none ? "Compile pages from your memories, or write the first one yourself." : "Choose a page from the list.",
      none && h("div", { class: "row", style: "justify-content:center;margin-top:16px" },
        h("button", { type: "button", onclick: () => openModal({ kind: "wikiPage", page: null }) }, icon("plus"), "New page"))));
}
