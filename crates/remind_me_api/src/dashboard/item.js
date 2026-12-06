// Dashboard: the Item screen, `#item-<id>` (Mill Board #1691, mockup A).
//
// Content first: the memory as StretchText, opened at Facts, with the actions
// under it and its history below. A quiet column beside it says where the
// memory came from and what it names. A sensitive memory's content, in the
// ladder and in every revision, stays hidden until the reader reveals it.
//
// Reads `S.item` (filled by loadItem in stores.js) and item_logic.js. Revert
// and helpful/unhelpful feedback have no dashboard route yet (D235): the
// screen offers the MCP call to copy instead.
"use strict";

/** `#item-<id>`: one memory. */
function itemView() {
  const it = S.item, m = it.memory;
  if (!S.arg) return h("div", null, itemHead("Memory"), empty("No memory named", "Open one from a list, or press " + (MAC ? "⌘K" : "Ctrl K") + " and type its id."));
  if (!m) return h("div", null, itemHead("Memory"), it.error && note("err", it.error),
    it.loading && h("div", { role: "status" }, spinner(), " Loading " + it.id));
  const hidden = m.sensitive && !it.revealed;
  return h("div", { class: "item" },
    itemHead(hidden ? "Sensitive memory" : (m.metadata && m.metadata.title) || firstLine(m.content, 90)),
    it.error && note("err", it.error),
    h("div", { class: "item-cols" },
      h("div", { class: "item-main" },
        hidden ? sensitiveGate(it) : itemReader(it),
        itemActions(it),
        itemHistory(it)),
      itemMeta(m, it)));
}

function itemHead(title) {
  return h("div", { class: "head" }, h("h2", { class: "title" }, title), h("a", { class: "btn", href: routeHash("search") }, "← Search"));
}

/** The content withheld, and the one control that shows it. */
function sensitiveGate(it) {
  return h("section", { class: "panel gate", "aria-label": "Hidden content" },
    h("b", null, "This memory is marked sensitive."),
    h("p", null, "Its content and its earlier versions are hidden. Reveal them only where no one else can see the screen."),
    h("button", { type: "button", k: "item-reveal", onclick: () => { it.revealed = true; render(); } }, "Reveal content"));
}

/** The StretchText ladder; the depth survives a re-render. */
function itemReader(it) {
  const m = it.memory, found = it.found;
  if (!found) return h("div", { class: "row meta", role: "status" }, spinner(), "Loading the ladder…");
  return h("section", { class: "panel", "aria-label": "Content" },
    found.error && note("err", found.error),
    stretchText(memoryLadder(m, found.error ? {} : found), { level: it.level, key: "item", label: "Reading depth", onLevel: n => { it.level = n; } }),
    m.sensitive && h("div", { class: "row", style: "margin-top:10px" },
      h("button", { type: "button", k: "item-hide", onclick: () => { it.revealed = false; render(); } }, "Hide content again")));
}

// --- Actions ------------------------------------------------------------------

function itemActions(it) {
  const m = it.memory, hidden = m.sensitive && !it.revealed;
  const type = it.type || m.memory_type || "unclassified";
  const reclassify = async () => {
    it.done = null; it.busy = true; render();
    const refusal = await reclassifyMemory(m.id, type).catch(e => "Request failed: " + e.message);
    it.busy = false; it.type = null;
    it.done = refusal ? { err: refusal } : { ok: "Type set to " + type };
    render();
  };
  return h("section", { class: "item-acts", "aria-label": "Actions" },
    h("div", { class: "row" },
      // The edit form shows the content, so a hidden memory is revealed first.
      h("button", { type: "button", disabled: hidden, title: hidden ? "Reveal the content to edit it" : null,
        onclick: () => openModal({ kind: "memory", memory: m }) }, icon("edit"), "Edit"),
      // The reminder form previews the content too.
      h("button", { type: "button", disabled: hidden, title: hidden ? "Reveal the content to set a reminder" : null,
        onclick: () => openModal({ kind: "reminder", memory: m }) }, icon("clock"), m.remind_at ? "Change reminder" : "Remind me"),
      h("label", { class: "row type" }, h("span", null, "Type"),
        h("select", { k: "item-type", onchange: e => { it.type = e.target.value; render(); } },
          MEMORY_TYPES.map(t => h("option", { value: t, selected: t === type ? true : null }, t.replace("_", " "))))),
      h("button", { type: "button", disabled: it.busy || type === (m.memory_type || "unclassified"), onclick: reclassify }, it.busy && spinner(), "Reclassify"),
      h("button", { class: "del", type: "button", onclick: () => openModal({ kind: "deleteMemory", id: m.id }) }, icon("trash"), "Delete")),
    it.done && (it.done.err ? note("err", it.done.err) : note("ok", it.done.ok)),
    m.remind_at && h("div", { class: "meta" }, (isPast(m.remind_at) ? "Due " : "Reminder ") + formatWhen(m.remind_at)),
    h("div", { class: "row agent" },
      h("span", { class: "meta" }, "Rate it from an agent (no dashboard route yet):"),
      copyButton("Copy helpful call", mcpCall("remind_me_feedback", { memory_id: m.id, signal: "helpful" })),
      copyButton("Copy unhelpful call", mcpCall("remind_me_feedback", { memory_id: m.id, signal: "unhelpful" }))));
}

/** A button that copies `text` and says so in its own label. */
function copyButton(label, text) {
  const copy = async e => {
    const btn = e.currentTarget;
    let said = "Copied";
    try { await navigator.clipboard.writeText(text); } catch (_) { said = "Copy failed: select it from the title"; }
    btn.lastChild.textContent = said;
    setTimeout(() => { btn.lastChild.textContent = label; }, 1500);
  };
  return h("button", { class: "quiet", type: "button", title: text, onclick: copy }, icon("copy"), h("span", null, label));
}

// --- History ------------------------------------------------------------------

/** Every revision, newest first, with what the edit after it replaced. A
 * version stays hidden while the memory or that version is sensitive and
 * nothing is revealed: clearing the flag must not expose what it covered. */
function itemHistory(it) {
  const trail = it.trail, m = it.memory;
  const secret = r => (m.sensitive || r.sensitive) && !it.revealed;
  const ownGate = !m.sensitive && trail && trail.revisions.some(r => r.sensitive);
  return h("section", { class: "item-hist", "aria-labelledby": "item-hist-h" },
    h("h3", { id: "item-hist-h" }, "History"),
    it.trailError && note("err", it.trailError),
    !trail && !it.trailError && h("div", { class: "meta", role: "status" }, spinner(), " Loading history"),
    trail && trail.revisions.length === 0 && h("p", { class: "meta" }, "Not edited since it was saved."),
    ownGate && h("div", { class: "row", style: "margin-bottom:8px" },
      h("span", { class: "meta" }, "Some earlier versions were marked sensitive."),
      h("button", { type: "button", k: "hist-reveal", onclick: () => { it.revealed = !it.revealed; render(); } },
        it.revealed ? "Hide earlier versions again" : "Reveal earlier versions")),
    trail && trail.revisions.length > 0 && h("ol", { class: "revs" },
      revisionChanges(it.memory, trail.revisions).map(({ revision: r, changed }) =>
        h("li", null,
          h("div", { class: "row between" },
            h("span", null, h("b", null, "Before the edit of " + formatWhen(r.edited_at)),
              h("span", { class: "meta" }, " · changed " + (changed.length ? changed.join(", ") : "nothing tracked"))),
            copyButton("Copy revert call", mcpCall("remind_me_revert", { memory_id: it.memory.id, revision_id: r.id }))),
          r.revision_reason && h("div", { class: "meta" }, r.revision_reason),
          secret(r) ? h("div", { class: "meta" }, "Content hidden: " + (m.sensitive ? "reveal it above." : "this version was marked sensitive."))
            : h("details", null, h("summary", null, "This version"),
              h("pre", { class: "rev-body" }, r.content),
              h("div", { class: "meta" }, "category " + r.category + " · tags " + (tagList(r.tags).join(", ") || "none")))))),
    trail && trail.revisions.length > 0 && h("p", { class: "meta" }, "Reverting has no dashboard route yet: copy a version's call for an agent."));
}

/** A revision's tags, stored as a JSON array string. */
function tagList(raw) {
  try { const v = JSON.parse(raw); return Array.isArray(v) ? v : []; } catch (_) { return []; }
}

// --- The metadata column --------------------------------------------------------

function itemMeta(m, it) {
  const part = p => p.route ? h("a", { href: routeHash(p.route[0], p.route[1]) }, p.text)
    : p.href ? h("a", { href: p.href, rel: "noopener noreferrer", target: "_blank" }, p.text)
    : h("span", null, p.text);
  return h("aside", { class: "item-meta", "aria-label": "About this memory" },
    h("dl", null, itemRows(m, it.trail).map(row => [h("dt", null, row.label), h("dd", null, row.parts.map(part))])),
    (m.tags || []).length > 0 && h("div", { class: "row", style: "gap:4px;margin-top:12px" }, m.tags.map(t => tagPill(t, () => filterByTag(t)))),
    h("div", { class: "meta mono", style: "margin-top:12px" }, m.id));
}
