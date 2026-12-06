// Browser test for the Item screen, `#item-<id>` (Mill Board #1691). It
// writes its own memories through the API, so any store will do.
//
// Content first, at the Facts rung; the metadata column; one revision per
// edit with what it changed; reclassify; a sensitive memory hidden until
// revealed, in the ladder and in its history; WCAG AA contrast in light and
// dark; 390 px does not scroll sideways; the keyboard reaches every action.
//
// Needs a running server with an API key and Playwright with Chromium:
//   REMIND_ME_API_KEY=k rusty-remind-me api 8123 &
//   BASE=http://127.0.0.1:8123 KEY=k node crates/remind_me_api/tests/dashboard_js/item.playwright.js
// SHOTS=dir also saves screenshots (2x).
"use strict";
const { chromium } = require("playwright");
const assert = require("node:assert/strict");

const BASE = process.env.BASE || "http://127.0.0.1:8123";
const KEY = process.env.KEY || "";
const SHOTS = process.env.SHOTS || "";

/** Text under 4.5:1 (3:1 large) against what is behind it; as in smoke.playwright.js. */
function lowContrast() {
  const rgba = c => { const m = c.match(/[\d.]+/g).map(Number); return { r: m[0], g: m[1], b: m[2], a: m.length > 3 ? m[3] : 1 }; };
  const lum = ({ r, g, b }) => { const f = v => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b); };
  const over = (t, u) => ({ r: t.r * t.a + u.r * (1 - t.a), g: t.g * t.a + u.g * (1 - t.a), b: t.b * t.a + u.b * (1 - t.a), a: 1 });
  const background = el => {
    const layers = [];
    for (let n = el; n; n = n.parentElement) { const c = rgba(getComputedStyle(n).backgroundColor); if (c.a > 0) layers.push(c); if (c.a >= 1) break; }
    return layers.reverse().reduce((acc, c) => over(c, acc), { r: 255, g: 255, b: 255, a: 1 });
  };
  const bad = [];
  for (const el of document.querySelectorAll("#app *")) {
    if (![...el.childNodes].some(n => n.nodeType === 3 && n.textContent.trim()) || !el.getClientRects().length) continue;
    const st = getComputedStyle(el);
    if (st.visibility === "hidden" || el.closest("button:disabled,[inert]")) continue;
    const bg = background(el), fg = over(rgba(st.color), bg);
    const [l1, l2] = [lum(fg), lum(bg)].sort((a, b) => b - a);
    const ratio = (l1 + 0.05) / (l2 + 0.05);
    const large = parseFloat(st.fontSize) >= 24 || (parseFloat(st.fontSize) >= 18.66 && Number(st.fontWeight) >= 700);
    if (ratio < (large ? 3 : 4.5)) bad.push(`${ratio.toFixed(2)} ${el.tagName.toLowerCase()}.${el.className} "${el.textContent.trim().slice(0, 40)}"`);
  }
  return bad;
}

async function call(method, path, body) {
  const res = await fetch(BASE + "/api" + path, {
    method, headers: { "Content-Type": "application/json", Authorization: "Bearer " + KEY }, body: body ? JSON.stringify(body) : undefined,
  });
  const json = await res.json();
  assert.ok(res.ok, `${method} ${path}: ${JSON.stringify(json)}`);
  return json;
}

(async () => {
  const plain = await call("POST", "/memories", { content: "SQLite becomes the store backend, see Rusty-Mill/rusty-remind-me#425", category: "decision", tags: ["store"] });
  await call("PUT", "/memories/" + plain.id, { content: "SQLite is the store backend (R4), see Rusty-Mill/rusty-remind-me#425" });
  const secret = await call("POST", "/memories", { content: "The router admin password hint is the dog's name", sensitive: true });
  await call("PUT", "/memories/" + secret.id, { content: "The router admin password hint is the cat's name" });
  // Sanitised later: no longer sensitive, but its earlier versions were.
  const cleaned = await call("POST", "/memories", { content: "Door code is 4417", sensitive: true });
  await call("PUT", "/memories/" + cleaned.id, { content: "Door code is kept in the safe", sensitive: false });

  const browser = await chromium.launch();
  const failures = [];
  for (const theme of ["light", "dark"]) {
    const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, colorScheme: theme, deviceScaleFactor: SHOTS ? 2 : 1 });
    await ctx.addInitScript(key => localStorage.setItem("remind_me_api_key", key), KEY);
    const page = await ctx.newPage();
    const errors = [];
    page.on("pageerror", e => errors.push(e.message));
    // The unknown-id step answers 404 on purpose; the browser logs that.
    page.on("console", m => { if (m.type() === "error" && !/status of 404/.test(m.text())) errors.push(m.text()); });

    // A plain memory: content first, at Facts, with its metadata and history.
    await page.goto(`${BASE}/#item-${plain.id}`, { waitUntil: "networkidle" });
    await page.locator(".item .st").waitFor();
    assert.equal(await page.locator(".item .st").getAttribute("data-level"), "2", "opens at Facts");
    assert.match(await page.locator(".item .st-l.on").last().innerText(), /SQLite is the store backend \(R4\)/);
    const meta = page.getByRole("complementary", { name: "About this memory" });
    for (const label of ["Written by", "Rung and source", "Type", "Project", "Vitality", "Valid", "Sensitive"]) {
      assert.equal(await meta.locator("dt", { hasText: label }).count(), 1, label + " row");
    }
    const ref = meta.locator("a[href='https://github.com/Rusty-Mill/rusty-remind-me/issues/425'], a[href='https://github.com/Rusty-Mill/rusty-remind-me/pull/425']");
    if (!(await ref.count())) console.log("note: no reference was extracted from the content on this store");
    const revs = page.locator(".revs li");
    assert.equal(await revs.count(), 1, "one edit, one revision");
    assert.match(await revs.first().innerText(), /changed content/);
    await revs.first().locator("summary").click();
    assert.match(await revs.first().locator(".rev-body").innerText(), /SQLite becomes the store backend/);
    let bad = await page.evaluate(lowContrast);
    if (bad.length) failures.push(`${theme} item contrast: ${bad.slice(0, 5).join("; ")}`);
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/${theme}-item.png`, fullPage: true });

    // Reclassify, from the keyboard.
    const type = page.getByRole("combobox");
    await type.focus();
    await type.selectOption("insight");
    // The change re-renders the page; press the button that render left.
    await page.waitForFunction(() => [...document.querySelectorAll(".item-acts button")].some(b => b.textContent === "Reclassify" && !b.disabled));
    await page.getByRole("button", { name: "Reclassify" }).press("Enter");
    await page.locator(".item-acts .note.ok", { hasText: "Type set to insight" }).waitFor();
    assert.equal((await call("GET", "/memories/" + plain.id)).memory_type, "insight");
    await call("POST", "/memories/bulk/reclassify", { classifications: [{ memory_id: plain.id, memory_type: "decision" }] });

    // Every action is a button the keyboard reaches.
    for (const name of ["Edit", "Remind me", "Delete", "Helpful", "Unhelpful", "Restore this version"]) {
      assert.ok(await page.getByRole("button", { name }).first().isVisible(), name);
    }
    // Rate it and restore a version (D238). Last pass only: a restore adds a
    // revision, and the first pass counts exactly one.
    if (theme === "dark") {
      await page.getByRole("button", { name: "Helpful", exact: true }).click();
      await page.locator(".item-acts .note.ok", { hasText: "Marked helpful" }).waitFor();
      await page.getByRole("button", { name: "Restore this version" }).first().click();
      await page.locator(".item-acts .note.ok", { hasText: "Restored" }).waitFor();
      await page.locator(".revs li").nth(1).waitFor();
      assert.match((await call("GET", "/memories/" + plain.id)).content, /SQLite becomes the store backend/);
      assert.match(await page.locator(".item .st").innerText(), /SQLite becomes the store backend/);
    }
    await page.getByRole("button", { name: "Delete" }).click();
    await page.getByRole("dialog", { name: "Delete memory" }).waitFor();
    await page.keyboard.press("Escape");

    // A sensitive memory: hidden in the ladder and in its history until revealed.
    await page.goto(`${BASE}/#item-${secret.id}`, { waitUntil: "networkidle" });
    await page.getByRole("button", { name: "Reveal content" }).waitFor();
    const text = await page.locator("#app").innerText();
    assert.doesNotMatch(text, /password hint/, "nothing of the content shows");
    assert.match(text, /Content hidden: reveal it above/);
    assert.ok(await page.getByRole("button", { name: "Edit" }).isDisabled(), "the edit form would show the content");
    assert.ok(await page.getByRole("button", { name: "Remind me" }).isDisabled(), "the reminder form previews the content");
    bad = await page.evaluate(lowContrast);
    if (bad.length) failures.push(`${theme} sensitive contrast: ${bad.slice(0, 5).join("; ")}`);
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/${theme}-item-sensitive.png`, fullPage: true });
    await page.getByRole("button", { name: "Reveal content" }).click();
    await page.locator(".item .st").waitFor();
    assert.match(await page.locator("#app").innerText(), /cat's name/);
    await page.getByRole("button", { name: "Hide content again" }).click();
    await page.getByRole("button", { name: "Reveal content" }).waitFor();
    assert.doesNotMatch(await page.locator("#app").innerText(), /password hint/);

    // A sanitised memory: its sensitive earlier version stays hidden.
    // Only the hash changes, so the page is not reloaded: wait for this memory.
    await page.goto(`${BASE}/#item-${cleaned.id}`, { waitUntil: "networkidle" });
    await page.locator(".item-meta", { hasText: cleaned.id }).waitFor();
    await page.locator(".revs li").first().waitFor();
    assert.match(await page.locator("#app").innerText(), /kept in the safe/);
    assert.doesNotMatch(await page.locator("#app").innerText(), /4417/);
    await page.getByRole("button", { name: "Reveal earlier versions" }).click();
    await page.getByRole("button", { name: "Hide earlier versions again" }).waitFor();
    await page.locator(".revs summary").first().click();
    assert.match(await page.locator(".revs").innerText(), /4417/);

    // An unknown id says so.
    await page.goto(`${BASE}/#item-mem_does_not_exist`, { waitUntil: "networkidle" });
    await page.getByText("No memory mem_does_not_exist").waitFor();

    if (errors.length) failures.push(`${theme} page errors: ${errors.join("; ")}`);
    await ctx.close();
  }

  // From Search to the Item and back: a reclassify shows on the results.
  {
    const token = "zebracrossing" + Date.now();
    const found = await call("POST", "/memories", { content: "Search opens " + token, category: "fact" });
    const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    await ctx.addInitScript(key => localStorage.setItem("remind_me_api_key", key), KEY);
    const page = await ctx.newPage();
    await page.goto(`${BASE}/#search`, { waitUntil: "networkidle" });
    await page.locator("#search").fill(token);
    const open = page.locator(`a.res-open[href$='${found.id}']`);
    await open.click();
    await page.locator(".item-meta", { hasText: found.id }).waitFor();
    await page.getByRole("combobox").selectOption("insight");
    await page.waitForFunction(() => [...document.querySelectorAll(".item-acts button")].some(b => b.textContent === "Reclassify" && !b.disabled));
    await page.getByRole("button", { name: "Reclassify" }).click();
    await page.locator(".item-acts .note.ok", { hasText: "Type set to insight" }).waitFor();
    await page.goBack();
    await open.waitFor();
    await page.locator("aside .pill", { hasText: /^insight 1$/ }).waitFor();
    await ctx.close();
  }

  // 390 px: one column, nothing scrolls sideways.
  {
    const ctx = await browser.newContext({ viewport: { width: 390, height: 844 }, deviceScaleFactor: SHOTS ? 2 : 1 });
    await ctx.addInitScript(key => localStorage.setItem("remind_me_api_key", key), KEY);
    const page = await ctx.newPage();
    await page.goto(`${BASE}/#item-${plain.id}`, { waitUntil: "networkidle" });
    await page.locator(".item .st").waitFor();
    const wide = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
    if (wide > 0) failures.push(`390 px scrolls sideways by ${wide}px`);
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/mobile-item.png`, fullPage: true });
    await ctx.close();
  }

  await browser.close();
  if (failures.length) { console.error(failures.join("\n")); process.exit(1); }
  console.log("item screen: all checks passed");
})().catch(e => { console.error(e); process.exit(1); });
