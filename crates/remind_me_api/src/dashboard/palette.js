// Dashboard: the command palette (Ctrl+K or ⌘K). Jump to a view, an Admin
// page, a project chip, a wiki page, or a memory by id; any other text
// searches memories. What matches is paletteItems (logic.js); this file only
// draws it and runs the pick. It renders in the modal layer, so typing does
// not rebuild the page behind it.
"use strict";

function openPalette() {
  if (S.modal) closeModal();
  S.palette = { q: "", sel: 0, back: document.activeElement };
  renderModal();
  // After the render this frame schedules; later renders keep focus by `k`.
  requestAnimationFrame(() => { const box = document.querySelector("[data-k=palette-q]"); if (box) box.focus(); });
}

/** Close, and hand focus back to where it was unless a jump moved on. */
function closePalette() {
  const back = S.palette && S.palette.back;
  S.palette = null;
  renderModal();
  // After the frame that lifts `inert` off the page; until then it cannot take focus.
  requestAnimationFrame(() => { if (back && back.isConnected && back !== document.body) back.focus(); });
}

function paletteEntries() {
  return paletteItems(S.palette.q, { projects: activeProjects(S.proj.byStage), pages: S.wiki.pages });
}

/** Do what an entry names, then close. */
function runPaletteEntry(it) {
  closePalette();
  if (it.kind === "project") { setProject(it.project); return; }
  if (it.kind === "search") { S.browse.q = it.query; go("search"); browseChanged(); return; }
  go(it.view, it.arg);
}

/** Arrows and Enter. The entries are worked out afresh: a key pressed before
 * the next frame's render must act on what was typed, not what was drawn. */
function paletteKey(e) {
  const p = S.palette, items = paletteEntries();
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    e.preventDefault();
    const step = e.key === "ArrowDown" ? 1 : -1;
    p.sel = (p.sel + step + items.length) % items.length;
    p.reveal = true;
    renderModal();
  } else if (e.key === "Tab") {
    e.preventDefault(); // the input is the palette's one stop; the page behind is inert
  } else if (e.key === "Enter") {
    e.preventDefault();
    if (items[p.sel]) runPaletteEntry(items[p.sel]);
  }
}

/** After each render: the list keeps where it was scrolled (a render
 * replaces it), and an arrow move scrolls the new selection into view. */
function syncPaletteScroll() {
  const p = S.palette, list = document.getElementById("pal-list");
  if (!p || !list) return;
  list.scrollTop = p.scroll || 0;
  if (!p.reveal) return;
  p.reveal = false;
  const opt = document.getElementById("pal-" + p.sel);
  if (opt) opt.scrollIntoView({ block: "nearest" });
  p.scroll = list.scrollTop;
}

const PALETTE_KIND = { view: "Go to", project: "Filter", wiki: "Page", memory: "Memory", search: "Search" };

/** A combobox over a listbox: the input keeps focus, arrows move the
 * selection, Enter runs it, Escape closes (app.js). */
function paletteLayer() {
  const p = S.palette;
  const items = paletteEntries();
  if (p.sel >= items.length) p.sel = 0;
  const optId = i => "pal-" + i;
  return h("div", { class: "scrim top", onclick: e => { if (e.target === e.currentTarget) closePalette(); } },
    h("div", { class: "dialog palette", role: "dialog", "aria-modal": "true", "aria-label": "Command palette" },
      h("input", { type: "text", k: "palette-q", value: p.q, autocomplete: "off", spellcheck: "false",
        placeholder: "Jump to a view, project, wiki page or memory id…", "aria-label": "Command",
        role: "combobox", "aria-expanded": "true", "aria-controls": "pal-list", "aria-autocomplete": "list",
        "aria-activedescendant": items.length ? optId(p.sel) : null,
        oninput: e => { p.q = e.target.value; p.sel = 0; p.scroll = 0; renderModal(); }, onkeydown: paletteKey }),
      h("ul", { id: "pal-list", role: "listbox", "aria-label": "Matches", onscroll: e => { p.scroll = e.target.scrollTop; } }, items.map((it, i) =>
        h("li", { id: optId(i), role: "option", "aria-selected": String(i === p.sel),
          onclick: () => runPaletteEntry(it), onmousemove: () => { if (p.sel !== i) { p.sel = i; renderModal(); } } },
          h("span", { class: "kind" }, PALETTE_KIND[it.kind]), h("span", null, it.label)))),
      h("div", { class: "meta hint" }, "↑ ↓ to move · Enter to go · Esc to close")));
}
