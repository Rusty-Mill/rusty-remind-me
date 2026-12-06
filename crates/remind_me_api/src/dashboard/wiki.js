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
  return h("section", { class: "compile", "aria-label": "Compile" },
    h("div", { class: "row between" },
      h("b", null, line.pending),
      h("button", { class: line.busy || !pending ? null : "primary", type: "button", disabled: line.busy || !pending || !w.run, onclick: startCompile },
        line.busy ? spinner() : icon("play"), line.busy ? "Compiling…" : "Compile now (local model)")),
    w.runError && note("err", w.runError),
    line.last && note(line.last.tone, line.last.text));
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
