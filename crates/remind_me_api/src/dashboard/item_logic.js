// Dashboard: the Item screen's pure logic (Mill Board #1691). No DOM here.
//
// What the metadata column says about one memory, which fields each revision
// replaced, and where a reference links. The screen (item.js) renders what
// these return; Node tests load this file on its own
// (tests/dashboard_js/item.test.js).
"use strict";

/** The memory types `POST /api/memories/bulk/reclassify` takes (kinds.rs). */
const MEMORY_TYPES = ["decision", "action_item", "preference", "fact", "reference", "insight",
  "learning", "blocker", "work_log", "dead_end", "question", "unclassified"];

/** The fields a revision snapshots (history.rs), in display order. */
const TRACKED = ["content", "category", "tags", "metadata", "sensitive", "project"];

/** A JSON string or a value, parsed; what does not parse stays as it is. */
function parsed(v) {
  if (typeof v !== "string") return v;
  try { return JSON.parse(v); } catch (_) { return v; }
}

/** Key order does not make two objects differ. */
function canonical(v) {
  if (Array.isArray(v)) return "[" + v.map(canonical).join(",") + "]";
  if (v && typeof v === "object") return "{" + Object.keys(v).sort().map(k => JSON.stringify(k) + ":" + canonical(v[k])).join(",") + "}";
  return JSON.stringify(v === undefined ? null : v);
}

/** One tracked field of a memory or a revision, comparable across both: a
 * revision keeps tags and metadata as JSON strings, a memory as values. */
function trackedValue(row, field) {
  if (field === "tags") return canonical(parsed(row.tags) || []);
  if (field === "metadata") return canonical(parsed(row.metadata) || {});
  if (field === "sensitive") return Boolean(row.sensitive);
  if (field === "project") return row.project || "";
  return row[field] === undefined || row[field] === null ? "" : row[field];
}

/**
 * Each revision with what the edit after it replaced. `revisions` are newest
 * first, each the state *before* an edit (history.rs), so the state after
 * revision i is revision i-1, and after the newest it is the memory itself.
 * A revision from before schema v33 has no `project`: it is not compared.
 * Returns [{ revision, changed: [field…] }].
 */
function revisionChanges(memory, revisions) {
  return (revisions || []).map((rev, i) => {
    const after = i === 0 ? memory : revisions[i - 1];
    const changed = TRACKED.filter(f => {
      if (f === "project" && !("project" in rev)) return false;
      return trackedValue(rev, f) !== trackedValue(after, f);
    });
    return { revision: rev, changed };
  });
}

const GITHUB_REF = /^([\w.-]+)\/([\w.-]+)#(\d+)$/;

/** Where a stored reference links, or "" when it names nothing openable. An
 * issue or PR is `owner/repo#123` (references.rs); a URL must be http(s). */
function referenceHref(ref) {
  const value = String((ref && ref.value) || "");
  if (ref.kind === "url") return /^https?:\/\//i.test(value) ? value : "";
  const gh = (ref.kind === "issue" || ref.kind === "pull") && value.match(GITHUB_REF);
  if (gh) return `https://github.com/${gh[1]}/${gh[2]}/${ref.kind === "pull" ? "pull" : "issues"}/${gh[3]}`;
  return "";
}

/** What a reference reads as: its label, else its value; a commit is cut to 10. */
function referenceText(ref) {
  if (ref.label) return ref.label;
  if (ref.kind === "commit") return String(ref.value).slice(0, 10);
  return String(ref.value);
}

/** "0.92" for a 0..1 score, "" for anything else. */
function score(v) {
  return typeof v === "number" && Number.isFinite(v) ? v.toFixed(2) : "";
}

/** The validity window in words, and whether it has ended. */
function validity(m, now = Date.now()) {
  const from = m.valid_from || "", until = m.valid_until || "";
  if (!from && !until) return { text: "Always", ended: false };
  const ended = Boolean(until) && Date.parse(until) <= now;
  const day = iso => formatDay(iso);
  if (from && until) return { text: day(from) + " to " + day(until), ended };
  if (from) return { text: "From " + day(from), ended };
  return { text: "Until " + day(until), ended };
}

/**
 * The metadata column for memory `m` and its trail (`GET
 * /api/memories/{id}/history`; null while loading or when it failed). Each
 * row is { label, parts: [{ text, href?, route? }] }; a row with nothing to
 * say is left out. `route` is [view, arg] for a dashboard link.
 */
function itemRows(m, trail, now = Date.now()) {
  const t = trail || {};
  const plain = text => ({ text: String(text) });
  const rows = [];
  const add = (label, parts) => { const kept = parts.filter(p => p && p.text); if (kept.length) rows.push({ label, parts: kept }); };

  add("Written by", [plain(m.written_by && m.written_by !== "unknown" ? m.written_by : "Unknown writer"),
    m.client && m.client !== "unknown" && plain("via " + m.client), m.capture_method && m.capture_method !== "manual" && plain(m.capture_method)]);
  add("Session", [m.session_id && plain(m.session_id), m.git_branch && plain("branch " + m.git_branch)]);
  add("Rung and source", [plain(memoryKind(m)), m.source && plain("source " + m.source),
    captureOf(m) && { text: "dialog", route: ["sources", captureOf(m)] }]);
  add("Type", [plain(m.memory_type || "unclassified"), m.category && plain("category " + m.category),
    m.outcome && plain("outcome " + m.outcome)]);
  add("Project", [m.project ? plain(m.project) : plain("None")]);
  add("Topics", (t.topics || []).map(plain));
  add("Entities", (t.entities || []).map(e => ({ text: e.name, route: ["explore", e.name] })));
  add("References", (t.references || []).map(r => ({ text: r.kind + " " + referenceText(r), href: referenceHref(r) || undefined })));
  const v = score(m.vitality), c = score(m.confidence);
  add("Vitality", [v && plain(v), c && plain("confidence " + c)]);
  const w = validity(m, now);
  add("Valid", [plain(w.text), w.ended && plain("ended")]);
  add("Sensitive", [plain(m.sensitive ? "Yes, hidden until revealed" : "No")]);
  add("Saved", [plain(formatDay(m.created_at)), m.updated_at && m.updated_at !== m.created_at && plain("edited " + formatDay(m.updated_at))]);
  return rows;
}

/** What a revert answered (`POST /api/memories/{id}/revert`), in words:
 * { ok } or { err }. */
function revertMessage(o, revisionId) {
  if (!o || o.error) return { err: (o && o.error) || "No answer from the server" };
  if (o.status === "reverted") return { ok: "Restored the version from before that edit. The replaced text is now the newest version in History." };
  if (o.status === "no_change") return { ok: "Nothing changed: the memory already holds that version." };
  return { err: "Unexpected answer to restoring version " + revisionId };
}

/** What feedback answered (`POST /api/memories/{id}/feedback`), in words. */
function feedbackMessage(o) {
  if (!o || o.error) return { err: (o && o.error) || "No answer from the server" };
  const v = score(o.vitality);
  return { ok: "Marked " + o.signal + (v ? ". Vitality is now " + v + "." : ".") };
}

if (typeof module !== "undefined") {
  module.exports = { MEMORY_TYPES, revisionChanges, referenceHref, referenceText, score, validity, itemRows, revertMessage, feedbackMessage };
}
