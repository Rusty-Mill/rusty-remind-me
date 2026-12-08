// Unit tests for the wiki's markdown parser (src/dashboard/markdown_logic.js).
// Run: node --test crates/remind_me_api/tests/dashboard_js/markdown.test.js
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const { parseMarkdown: parse, inline } = require("../../src/dashboard/markdown_logic.js");

const text = t => ({ t: "text", text: t });

test("headings one to six; seven hashes are text", () => {
  assert.deepEqual(parse("## Two"), [{ t: "h", level: 2, inl: [text("Two")] }]);
  assert.equal(parse("###### Six")[0].level, 6);
  assert.equal(parse("####### seven")[0].t, "p");
});

test("inline: code, bold, italic, strike, escapes, snake_case stays literal", () => {
  assert.deepEqual(inline("`rusty_mill` and **bold** *it* ~~x~~"), [
    { t: "code", text: "rusty_mill" }, text(" and "), { t: "strong", inl: [text("bold")] }, text(" "),
    { t: "em", inl: [text("it")] }, text(" "), { t: "del", inl: [text("x")] },
  ]);
  assert.deepEqual(inline("a_b_c \\*x\\* 2 * 3 * 4"), [text("a_b_c *x* 2 * 3 * 4")]);
  assert.deepEqual(inline("**unclosed"), [text("**unclosed")]);
});

test("wiki links with and without labels use the slug rule", () => {
  assert.deepEqual(inline("See [[VLAN Setup]] and [[Home Lab|the lab]]."), [
    text("See "), { t: "wiki", slug: "vlan-setup", text: "VLAN Setup" },
    text(" and "), { t: "wiki", slug: "home-lab", text: "the lab" }, text("."),
  ]);
});

test("links: only http(s) and mailto survive; bare URLs lose trailing punctuation", () => {
  assert.deepEqual(inline("[a](https://x.io/p)"), [{ t: "a", href: "https://x.io/p", inl: [text("a")] }]);
  assert.deepEqual(inline("[a](javascript:alert)"), [text("a")]);
  assert.deepEqual(inline("[a](data:text/html,x)"), [text("a")]);
  assert.deepEqual(inline("see https://x.io/a."), [text("see "), { t: "a", href: "https://x.io/a", inl: [text("https://x.io/a")] }, text(".")]);
  assert.deepEqual(inline("[m](mailto:a@b.c)")[0].href, "mailto:a@b.c");
});

test("a link label is never interactive: a URL label renders one link", () => {
  const anchors = spans => spans.flatMap(x => (x.t === "a" || x.t === "wiki" ? [x] : x.inl ? anchors(x.inl) : []));
  assert.deepEqual(inline("[https://x.io](https://x.io)"), [{ t: "a", href: "https://x.io", inl: [text("https://x.io")] }]);
  assert.equal(anchors(inline("[**https://a.io** see https://b.io](https://x.io)")).length, 1);
  assert.deepEqual(inline("[**bold** _it_](https://x.io)")[0].inl, [{ t: "strong", inl: [text("bold")] }, text(" "), { t: "em", inl: [text("it")] }]);
});

test("raw HTML is only ever text", () => {
  assert.deepEqual(inline('<script>alert(1)</script><img src=x onerror=y>'), [text('<script>alert(1)</script><img src=x onerror=y>')]);
  const [code] = parse("```\n<b>x</b>\n```");
  assert.deepEqual(code, { t: "code", lang: "", text: "<b>x</b>" });
});

test("the table from the Swarm OS page", () => {
  const [t] = parse("| Crate | Path |\n|---|:-:|\n| `rusty_mill` | **a** \\| b |\n| x |");
  assert.equal(t.t, "table");
  assert.deepEqual(t.align, [null, "center"]);
  assert.deepEqual(t.head, [[text("Crate")], [text("Path")]]);
  assert.deepEqual(t.rows[0][0], [{ t: "code", text: "rusty_mill" }]);
  assert.deepEqual(t.rows[0][1], [{ t: "strong", inl: [text("a")] }, text(" | b")]);
  assert.deepEqual(t.rows[1][1], [], "a short row is padded");
});

test("links in any header cell stay links", () => {
  const [t] = parse("| a | [[Home]] | https://x.io |\n|---|---|---|\n| 1 | 2 | 3 |");
  assert.equal(t.head[1][0].t, "wiki");
  assert.equal(t.head[2][0].t, "a");
});

test("a pipe line with no delimiter row is a paragraph", () => {
  assert.equal(parse("a | b\nc | d")[0].t, "p");
});

test("rules, fenced code that keeps blank lines, and quotes", () => {
  assert.deepEqual(parse("---\n***"), [{ t: "hr" }, { t: "hr" }]);
  assert.deepEqual(parse("```rust\na\n\nb\n```"), [{ t: "code", lang: "rust", text: "a\n\nb" }]);
  assert.deepEqual(parse("> one\n> two"), [{ t: "quote", blocks: [{ t: "p", inl: [text("one\ntwo")] }] }]);
  assert.equal(parse("```\nnever closed")[0].text, "never closed");
});

test("lists: nested, ordered, loose, and a blank ends them", () => {
  const [l] = parse("- one\n  - nested\n- two");
  assert.equal(l.items.length, 2);
  assert.equal(l.items[0][1].t, "list");
  assert.equal(parse("1. a\n2. b")[0].ordered, true);
  assert.equal(parse("- a\n\n- b")[0].items.length, 2, "a loose list stays one list");
  assert.equal(parse("- a\n\nafter").length, 2);
  assert.equal(parse("- a\n1. b").length, 2, "a new marker kind starts a new list");
});

test("a paragraph runs until a block starts; soft breaks stay in the text", () => {
  const out = parse("one\ntwo\n# H\nthree");
  assert.deepEqual(out.map(b => b.t), ["p", "h", "p"]);
  assert.equal(out[0].inl[0].text, "one\ntwo");
});

test("empty, CRLF and deep nesting do not throw", () => {
  assert.deepEqual(parse(""), []);
  assert.deepEqual(parse(null), []);
  assert.equal(parse("# a\r\n\r\nb").length, 2);
  assert.doesNotThrow(() => parse(">".repeat(500) + " x"));
  assert.doesNotThrow(() => parse(Array.from({ length: 200 }, (_, i) => " ".repeat(i) + "- x").join("\n")));
});
