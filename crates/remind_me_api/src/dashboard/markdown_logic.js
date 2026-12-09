// Dashboard: a small, safe markdown parser (wiki pages). Pure like logic.js,
// which it uses (slugifyTitle) and which loads first; unit-tested under Node
// (tests/dashboard_js/markdown.test.js).
//
// `parseMarkdown(text)` returns plain data, never markup: blocks
//   {t:"h",level,inl} {t:"p",inl} {t:"hr"} {t:"code",lang,text}
//   {t:"quote",blocks} {t:"list",ordered,items:[blocks]}
//   {t:"table",head:[inl],align:[…],rows:[[inl]]}
// whose inlines are {t:"text"|"code",text}, {t:"strong"|"em"|"del",inl},
// {t:"a",href,inl} and {t:"wiki",slug,text}. The renderer (wiki.js) builds DOM
// nodes from it with text nodes only, so nothing a page holds can become
// markup. Links keep http(s) and mailto hrefs only; anything else is text.
// Supported: CommonMark's everyday subset. Not supported: raw HTML (shown as
// text), images, reference links, setext headings, task boxes.
"use strict";

const MD = (() => {
  const MAX_DEPTH = 6; // nested quotes and lists; deeper is plain text
  const WIKI = /\[\[([^\[\]|]+?)(?:\|([^\[\]]+?))?\]\]/y;
  const LINK = /\[([^\[\]]+)\]\(\s*<?([^\s)>]+)>?(?:\s+"[^"]*")?\s*\)/y;
  const URL_AT = /https?:\/\/[^\s<>]+/y;
  const SAFE_HREF = /^(https?:\/\/|mailto:)/i;
  const slug = typeof slugifyTitle === "function" ? slugifyTitle : require("./logic.js").slugifyTitle;

  const sticky = (re, s, i) => { re.lastIndex = i; return re.exec(s); };

  /** Inline spans of one run of text. `plain` (a link's label) keeps the
   * formatting but yields no links, so a label never nests an anchor. */
  function inline(s, plain = false) {
    const out = [];
    let buf = "";
    const flush = () => { if (buf) out.push({ t: "text", text: buf }); buf = ""; };
    const push = node => { flush(); out.push(node); };
    // Emphasis opener at i with delimiter `d`: the inline of what lies before
    // the next `d` that does not touch whitespace, or null.
    const span = (i, d, t) => {
      const body = i + d.length;
      if (/\s/.test(s[body] || " ")) return 0;
      for (let j = s.indexOf(d, body + 1); j > 0; j = s.indexOf(d, j + 1)) {
        if (/\s/.test(s[j - 1])) continue;
        if (d.length === 1 && s[j + 1] === d) { j++; continue; } // `**` inside `*`
        push({ t, inl: inline(s.slice(body, j), plain) });
        return j + d.length - i;
      }
      return 0;
    };
    for (let i = 0; i < s.length;) {
      const c = s[i];
      let used = 0;
      if (c === "\\" && /[\\`*_{}\[\]()#+\-.!|~<>]/.test(s[i + 1] || "")) { buf += s[i + 1]; i += 2; continue; }
      if (c === "`") {
        let n = 1; while (s[i + n] === "`") n++;
        const end = s.indexOf("`".repeat(n), i + n);
        if (end > 0) { push({ t: "code", text: s.slice(i + n, end).replace(/^ (.*[^ ].*) $/, "$1") }); used = end + n - i; }
      } else if (c === "[") {
        const w = sticky(WIKI, s, i);
        if (w) { push(plain ? { t: "text", text: (w[2] || w[1]).trim() } : { t: "wiki", slug: slug(w[1]), text: (w[2] || w[1]).trim() }); used = w[0].length; }
        else if (!plain) {
          const l = sticky(LINK, s, i);
          if (l) {
            push(SAFE_HREF.test(l[2]) ? { t: "a", href: l[2], inl: inline(l[1], true) } : { t: "text", text: l[1] });
            used = l[0].length;
          }
        }
      } else if (c === "*" || c === "_" || c === "~") {
        const d = s.startsWith(c + c, i) ? c + c : c;
        const flanked = c !== "_" || !/[A-Za-z0-9]/.test(s[i - 1] || " ");
        if (flanked && d !== "~") used = span(i, d, c === "~" ? "del" : d.length === 2 ? "strong" : "em");
        if (!used && d.length === 2) { buf += d; i += 2; continue; } // an unmatched pair stays literal
      } else if (c === "h" && !plain && (i === 0 || !/\w/.test(s[i - 1]))) {
        const u = sticky(URL_AT, s, i);
        if (u) {
          const href = u[0].replace(/[.,;:!?'"\])*_]+$/, "");
          push({ t: "a", href, inl: [{ t: "text", text: href }] });
          used = href.length;
        }
      }
      if (used) i += used; else { buf += c; i++; }
    }
    flush();
    return out;
  }

  const cells = row => {
    let r = row.trim();
    if (r.startsWith("|")) r = r.slice(1);
    if (r.endsWith("|") && !r.endsWith("\\|")) r = r.slice(0, -1);
    return r.split(/(?<!\\)\|/).map(c => c.trim().replace(/\\\|/g, "|"));
  };
  const DELIM = /^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$/;
  const isDelim = line => line.includes("-") && DELIM.test(line);
  const align = c => (c.startsWith(":") ? (c.endsWith(":") ? "center" : "left") : c.endsWith(":") ? "right" : null);

  const FENCE = /^ {0,3}(```+|~~~+)\s*([^\s`]*)/;
  const HEAD = /^ {0,3}(#{1,6})\s+(.*?)(?:\s+#+)?\s*$/;
  const HR = /^ {0,3}([-*_])(?:\s*\1){2,}\s*$/;
  const ITEM = /^(\s*)([-*+]|\d{1,9}[.)])\s+(.*)$/;
  const QUOTE = /^ {0,3}>\s?(.*)$/;

  const startsBlock = (line, next) =>
    FENCE.test(line) || HEAD.test(line) || HR.test(line) || QUOTE.test(line) || ITEM.test(line) ||
    (line.includes("|") && next !== undefined && isDelim(next));

  /** Blocks of `lines`. */
  function blocks(lines, depth) {
    const out = [];
    for (let i = 0; i < lines.length;) {
      const line = lines[i];
      if (!line.trim()) { i++; continue; }
      let m = FENCE.exec(line);
      if (m) {
        const body = [];
        for (i++; i < lines.length && !(lines[i].trim().startsWith(m[1]) && /^[`~]+\s*$/.test(lines[i].trim())); i++) body.push(lines[i]);
        i++;
        out.push({ t: "code", lang: m[2], text: body.join("\n") });
      } else if ((m = HEAD.exec(line))) {
        out.push({ t: "h", level: m[1].length, inl: inline(m[2]) });
        i++;
      } else if (HR.test(line)) {
        out.push({ t: "hr" });
        i++;
      } else if (line.includes("|") && i + 1 < lines.length && isDelim(lines[i + 1]) && cells(line).length === cells(lines[i + 1]).length) {
        const head = cells(line), al = cells(lines[i + 1]).map(align), rows = [];
        for (i += 2; i < lines.length && lines[i].trim() && lines[i].includes("|"); i++) {
          const r = cells(lines[i]);
          rows.push(head.map((_, k) => inline(r[k] || "")));
        }
        out.push({ t: "table", head: head.map(c => inline(c)), align: al, rows });
      } else if (QUOTE.test(line) && depth < MAX_DEPTH) {
        const body = [];
        for (; i < lines.length && lines[i].trim() && (QUOTE.test(lines[i]) || !startsBlock(lines[i], lines[i + 1])); i++) {
          body.push((QUOTE.exec(lines[i]) || [0, lines[i]])[1]);
        }
        out.push({ t: "quote", blocks: blocks(body, depth + 1) });
      } else if (ITEM.test(line) && depth < MAX_DEPTH) {
        i = list(lines, i, depth, out);
      } else {
        const body = [line.trim()];
        for (i++; i < lines.length && lines[i].trim() && !startsBlock(lines[i], lines[i + 1]); i++) body.push(lines[i].trim());
        out.push({ t: "p", inl: inline(body.join("\n")) });
      }
    }
    return out;
  }

  /** One list starting at lines[i]; pushes it to `out`, returns the next index. */
  function list(lines, i, depth, out) {
    const first = ITEM.exec(lines[i]);
    const base = first[1].length, ordered = /\d/.test(first[2]);
    const items = [];
    for (; i < lines.length; i++) {
      const line = lines[i];
      const m = ITEM.exec(line);
      if (!line.trim()) {
        // A blank continues the list only when an item or an indented line follows.
        const n = lines.slice(i + 1).findIndex(l => l.trim());
        if (n < 0) break;
        const next = lines[i + 1 + n], nm = ITEM.exec(next);
        if (nm ? nm[1].length < base || (nm[1].length === base && /\d/.test(nm[2]) !== ordered) : next.search(/\S/) <= base) break;
        if (items.length) items[items.length - 1].push("");
        continue;
      }
      if (m && m[1].length === base && /\d/.test(m[2]) === ordered) items.push([m[3]]);
      else if (m && m[1].length < base) break;
      else if (items.length && (line.search(/\S/) > base || (!m && !startsBlock(line, lines[i + 1])))) items[items.length - 1].push(line);
      else break;
    }
    const strip = body => {
      const rest = body.slice(1).filter(l => l.trim()), pad = Math.min(...rest.map(l => l.search(/\S/)), Infinity);
      return [body[0], ...body.slice(1).map(l => (Number.isFinite(pad) ? l.slice(Math.min(pad, l.search(/\S|$/))) : l))];
    };
    out.push({ t: "list", ordered, items: items.map(b => blocks(strip(b), depth + 1)) });
    return i;
  }

  /** Markdown text as blocks (see the file header). */
  const parseMarkdown = text => blocks(String(text || "").replace(/\r\n?/g, "\n").replace(/\t/g, "    ").split("\n"), 0);

  return { parseMarkdown, inline };
})();

if (typeof module !== "undefined") module.exports = MD;
