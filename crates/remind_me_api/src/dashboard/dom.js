// Dashboard: the rendering core. `h` builds real DOM nodes; `mount` swaps a
// region's children for a fresh render and keeps the caret where it was.
//
// Views are functions of the state object that return nodes. Text always goes
// in as text nodes, never through innerHTML, so nothing a memory holds can
// become markup.
"use strict";

/** An element. `attrs`: `class`, `on<event>` handlers, `style` (a string),
 * `k` (a stable key that keeps focus across re-renders), booleans as
 * properties, the rest as attributes. Children: nodes, strings, numbers,
 * arrays; null, undefined and false are skipped. */
function h(tag, attrs, ...children) {
  const el = tag.startsWith("svg:")
    ? document.createElementNS("http://www.w3.org/2000/svg", tag.slice(4))
    : document.createElement(tag);
  for (const [name, value] of Object.entries(attrs || {})) {
    if (value === null || value === undefined || value === false) continue;
    if (name.startsWith("on")) el.addEventListener(name.slice(2), value);
    else if (name === "k") el.dataset.k = value;
    else if (name === "value" || name === "checked") el[name] = value;
    else el.setAttribute(name, value === true ? "" : value);
  }
  append(el, children);
  return el;
}

function append(el, children) {
  for (const c of children) {
    if (c === null || c === undefined || c === false) continue;
    if (Array.isArray(c)) append(el, c);
    else el.append(c instanceof Node ? c : String(c));
  }
}

/** Replace `region`'s children with `node`. Whatever element had focus comes
 * back focused, by its `k`, with its caret, so typing survives a render. */
function mount(region, node) {
  const active = document.activeElement;
  const key = active && region.contains(active) ? active.dataset.k : null;
  const caret = key && "selectionStart" in active ? [active.selectionStart, active.selectionEnd] : null;
  region.replaceChildren(node);
  if (!key) return;
  const again = region.querySelector(`[data-k="${CSS.escape(key)}"]`);
  if (!again) return;
  again.focus();
  if (caret && again.setSelectionRange) {
    try { again.setSelectionRange(caret[0], caret[1]); } catch (_) { /* type has no caret */ }
  }
}

// Inline SVG icons (paths from the old icon set). Decorative: every button
// that shows one also has a text label or a title.
const ICON_PATHS = {
  search: '<circle cx="11" cy="11" r="8"/><path d="m21 21-4.35-4.35"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  trash: '<polyline points="3 6 5 6 21 6"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/>',
  edit: '<path d="M11 4H4a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7"/><path d="M18.5 2.5a2.121 2.121 0 0 1 3 3L12 15l-4 1 1-4 9.5-9.5z"/>',
  brain: '<path d="M12 2a7 7 0 0 0-7 7c0 3 2 5.5 4 7l3 3 3-3c2-1.5 4-4 4-7a7 7 0 0 0-7-7z"/><path d="M12 2v10"/><path d="M8 6c1.5 1 3 1.5 4 1.5s2.5-.5 4-1.5"/>',
  upload: '<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="17 8 12 3 7 8"/><line x1="12" y1="3" x2="12" y2="15"/>',
  download: '<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" y1="15" x2="12" y2="3"/>',
  x: '<path d="M18 6 6 18M6 6l12 12"/>',
  copy: '<rect x="9" y="9" width="13" height="13" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/>',
  check: '<polyline points="20 6 9 17 4 12"/>',
  link: '<path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/>',
  loader: '<path d="M21 12a9 9 0 1 1-6.219-8.56"/>',
  clock: '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>',
  bookmark: '<path d="M19 21l-7-5-7 5V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2z"/>',
  play: '<path d="M6 4l14 8-14 8z"/>',
};

/** An icon by name; `spin` for the loader. */
function icon(name, spin) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("class", "i" + (spin ? " spin" : ""));
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  svg.innerHTML = ICON_PATHS[name]; // constant markup above, never data
  return svg;
}

const spinner = () => icon("loader", true);
