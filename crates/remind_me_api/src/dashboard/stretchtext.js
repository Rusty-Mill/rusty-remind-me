// StretchText: text that unfolds in place, rung by rung (Mill Board #1688).
//
// Ted Nelson's stretchtext. Instead of a "read more" link the reader moves
// down a ladder of rungs (in remind-me: Title, Summary, Facts, Original), and
// each deeper rung opens below the ones above it, in place.
//
// Standalone on purpose, so Mill Board can take this one file as is: it reads
// no page global, needs no other file and no build step, and adds one global,
// `stretchText`. Its styles are injected once, as a <style id="stretchtext">,
// and use the host's tokens where they exist (--card, --ink, --mute, --line,
// --sunk, --focus, --mono), with fallbacks where they do not. Text always goes
// in as text nodes, never through innerHTML.
//
// Inputs:
//   stretchText(rungs, opts) -> HTMLElement
//   rungs: an array, shallow to deep, of
//     { label: string,          // the rung's name, on its button and header
//       text?: string,          // a paragraph
//       list?: string[],        // a bulleted list (an empty list is missing)
//       verbatim?: string,      // preformatted, wrapped, as it was written
//       node?: Node,            // anything the host renders itself
//       missing?: string }      // why there is nothing, shown when the rung
//                               // has no text, list, verbatim or node
//   opts (all optional):
//     level: number             // deepest rung open at first; default 0
//     label: string             // accessible name of the rung picker; "Depth"
//     onLevel: (n) => void      // after the reader changes the depth
//     key: string               // prefix for data-k on the controls, for hosts
//                               // that put focus back by data-k after a render
// The element carries `stretch`: { level() -> number, set(n) }.
//
// Keyboard: every control is a button. In the rung picker, ArrowLeft and
// ArrowRight step a rung, Home and End go to the top and the bottom. Each open
// rung below the first has a "Fold up" button with aria-expanded="true"; the
// "Unfold" button below the ladder has aria-expanded="false" and controls the
// next rung. Folded rungs are inert, so neither Tab nor a screen reader lands
// in them. prefers-reduced-motion turns the unfolding animation off.
"use strict";

const stretchText = (() => {
  const CSS = `
.st{display:block}
.st-rungs{display:flex;flex-wrap:wrap;border:1px solid var(--line,#c7ccd3);border-radius:6px;overflow:hidden;width:max-content;max-width:100%;margin:0 0 12px}
.st-rungs button{border:0;border-radius:0;border-right:1px solid var(--line,#c7ccd3);background:var(--card,#fff);color:var(--mute,#555c66);padding:6px 12px;min-height:36px;font:inherit;font-size:13px;font-weight:600;cursor:pointer;transition:none}
.st-rungs button:last-child{border-right:0}
.st-rungs button[aria-pressed=true]{background:var(--ink,#15171a);color:var(--card,#fff)}
.st-rungs .st-gap{font-weight:400;margin-left:4px}
.st-l{display:grid;grid-template-rows:0fr;transition:grid-template-rows .3s ease}
.st-l.on{grid-template-rows:1fr}
.st-in{overflow:hidden;min-width:0}
.st-h{display:flex;align-items:center;justify-content:space-between;gap:8px;margin:10px 0 4px;font-size:12px;font-weight:600;letter-spacing:.05em;text-transform:uppercase;color:var(--mute,#555c66)}
.st-h button,.st-nav button{border:1px solid var(--line,#c7ccd3);background:var(--card,#fff);color:var(--ink,#15171a);border-radius:5px;padding:4px 10px;min-height:32px;font:inherit;font-size:13px;letter-spacing:0;text-transform:none;font-weight:500;cursor:pointer}
.st-h button:hover:not(:disabled),.st-nav button:hover:not(:disabled){border-color:var(--ink,#15171a)}
.st button:focus-visible{outline:2px solid var(--focus,#12a3dc);outline-offset:2px}
.st button:disabled{opacity:.5;cursor:not-allowed}
.st-t{font-size:20px;font-weight:700;line-height:1.3;margin:0 0 4px;overflow-wrap:anywhere}
.st-p{margin:0 0 8px;line-height:1.6;overflow-wrap:anywhere;white-space:pre-wrap}
.st-f{margin:0 0 8px;padding-left:20px;line-height:1.55;overflow-wrap:anywhere}
.st-f li{margin:3px 0}
.st-r{margin:0 0 8px;padding:12px;border-radius:6px;background:var(--sunk,#eceef1);white-space:pre-wrap;overflow-wrap:anywhere;font:13px/1.6 var(--mono,ui-monospace,monospace);max-height:60vh;overflow-y:auto}
.st-none{margin:0 0 8px;color:var(--mute,#555c66);font-style:italic}
.st-nav{display:flex;gap:8px;margin-top:10px}
@media (prefers-reduced-motion:reduce){.st-l{transition:none}}`;

  let made = 0;

  function injectStyles(doc) {
    if (doc.getElementById("stretchtext")) return;
    const style = doc.createElement("style");
    style.id = "stretchtext";
    style.textContent = CSS;
    doc.head.append(style);
  }

  function el(doc, tag, cls, text) {
    const node = doc.createElement(tag);
    if (cls) node.className = cls;
    if (text !== undefined) node.textContent = text;
    return node;
  }

  /** Whether a rung has anything to show. */
  function present(rung) {
    return Boolean(rung.node || rung.text || rung.verbatim || (rung.list && rung.list.length));
  }

  /** A rung's body: what it holds, or why it holds nothing. */
  function body(doc, rung, first) {
    if (rung.node) return rung.node;
    if (rung.list && rung.list.length) {
      const ul = el(doc, "ul", "st-f");
      for (const item of rung.list) ul.append(el(doc, "li", null, String(item)));
      return ul;
    }
    if (rung.verbatim) return el(doc, "pre", "st-r", String(rung.verbatim));
    if (rung.text) return el(doc, "p", first ? "st-t" : "st-p", String(rung.text));
    return el(doc, "p", "st-none", "Not here: " + (rung.missing || "nothing at this depth yet."));
  }

  function button(doc, text, key, k) {
    const b = el(doc, "button", null, text);
    b.type = "button";
    if (key) b.dataset.k = key + "-" + k;
    return b;
  }

  return function stretchText(rungs, opts = {}) {
    if (!Array.isArray(rungs) || rungs.length === 0) throw new TypeError("stretchText needs at least one rung");
    const doc = (typeof document !== "undefined") ? document : null;
    if (!doc) throw new Error("stretchText needs a document");
    injectStyles(doc);
    const id = "st" + (++made);
    const last = rungs.length - 1;
    const clamp = n => Math.max(0, Math.min(last, Number.isFinite(n) ? Math.trunc(n) : 0));
    let level = clamp(opts.level);

    const root = el(doc, "div", "st");
    const picker = el(doc, "div", "st-rungs");
    picker.setAttribute("role", "group");
    picker.setAttribute("aria-label", opts.label || "Depth");
    const pick = rungs.map((rung, i) => {
      const b = button(doc, rung.label, opts.key, "rung-" + i);
      b.setAttribute("aria-controls", id + "-" + i);
      if (!present(rung)) b.append(el(doc, "span", "st-gap", "(none)"));
      b.addEventListener("click", () => change(i));
      picker.append(b);
      return b;
    });
    picker.addEventListener("keydown", e => {
      const to = { ArrowLeft: level - 1, ArrowRight: level + 1, Home: 0, End: last }[e.key];
      if (to === undefined) return;
      e.preventDefault();
      change(to);
      pick[level].focus();
    });
    root.append(picker);

    const panels = rungs.map((rung, i) => {
      const panel = el(doc, "section", "st-l");
      panel.id = id + "-" + i;
      panel.setAttribute("aria-label", rung.label);
      const inner = el(doc, "div", "st-in");
      let fold = null;
      if (i > 0) {
        const head = el(doc, "div", "st-h");
        head.append(el(doc, "span", null, rung.label));
        fold = button(doc, "Fold up to " + rungs[i - 1].label, opts.key, "fold-" + i);
        fold.setAttribute("aria-expanded", "true");
        fold.setAttribute("aria-controls", panel.id);
        fold.addEventListener("click", () => { change(i - 1); unfold.focus({ preventScroll: true }); });
        head.append(fold);
        inner.append(head);
      }
      inner.append(body(doc, rung, i === 0));
      panel.append(inner);
      root.append(panel);
      return panel;
    });

    const nav = el(doc, "div", "st-nav");
    const up = button(doc, "Fold up", opts.key, "up");
    const unfold = button(doc, "Unfold", opts.key, "unfold");
    unfold.setAttribute("aria-expanded", "false");
    up.addEventListener("click", () => change(level - 1));
    unfold.addEventListener("click", () => change(level + 1));
    nav.append(up, unfold);
    root.append(nav);

    /** Show rungs 0..n, fold the rest; no scroll, nothing moves above. */
    function set(n) {
      level = clamp(n);
      panels.forEach((panel, i) => {
        const open = i <= level;
        panel.classList.toggle("on", open);
        panel.inert = !open;
      });
      pick.forEach((b, i) => b.setAttribute("aria-pressed", String(i === level)));
      up.disabled = level === 0;
      up.textContent = level === 0 ? "Fold up" : "Fold up to " + rungs[level - 1].label;
      unfold.disabled = level === last;
      unfold.textContent = level === last ? "Unfold" : "Unfold to " + rungs[level + 1].label;
      if (level < last) unfold.setAttribute("aria-controls", panels[level + 1].id);
      else unfold.removeAttribute("aria-controls");
      root.dataset.level = String(level);
    }

    function change(n) {
      const before = level;
      set(n);
      if (level !== before && typeof opts.onLevel === "function") opts.onLevel(level);
    }

    set(level);
    root.stretch = { level: () => level, set: change };
    return root;
  };
})();

if (typeof module !== "undefined") module.exports = { stretchText };
