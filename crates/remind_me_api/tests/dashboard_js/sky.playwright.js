// Browser test for Explore's constellation (Mill Board #1315). The sky renders
// the top-level topics, expands one level by a click on a star (on the
// canvas and from the list), shows a cluster star for members past the cap
// and lists them, scrolls out to go up, opens a memory's Item, and filters
// server-side. Light and dark at 1440 and 390: no page errors, nothing
// scrolls sideways, and text off the canvas clears WCAG AA.
//
// Needs the fixture store, a server on it, and Playwright with Chromium:
//   REMIND_ME_SKY_FIXTURE=/tmp/sky/remind_me.db cargo test -p remind_me_api --test graph_test -- --ignored sky_fixture
//   REMIND_ME_DB_PATH=/tmp/sky/remind_me.db REMIND_ME_API_KEY=k rusty-remind-me api 8124 &
//   BASE=http://127.0.0.1:8124 KEY=k node crates/remind_me_api/tests/dashboard_js/sky.playwright.js
// SHOTS=dir also saves screenshots (2x).
"use strict";
const { chromium } = require("playwright");
const assert = require("node:assert/strict");

const BASE = process.env.BASE || "http://127.0.0.1:8124";
const KEY = process.env.KEY || "";
const SHOTS = process.env.SHOTS || "";

/** Text under 4.5:1 (3:1 large) against what is behind it; as in item.playwright.js. */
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

/** Where a star sits on screen, from the layout the page drew. */
async function starPoint(page, label) {
  return page.evaluate(label => {
    const s = SKY.stars.find(x => x.label === label);
    if (!s) return null;
    const r = SKY.canvas.getBoundingClientRect(), cx = SKY.W / 2, cy = SKY.H / 2;
    return { x: r.left + (s.x - cx) * SKY.zoom + cx + SKY.panX, y: r.top + (s.y - cy) * SKY.zoom + cy + SKY.panY };
  }, label);
}

const stars = page => page.getByRole("navigation", { name: "Stars" });
const crumbs = page => page.getByRole("navigation", { name: "Topic path" });

(async () => {
  const browser = await chromium.launch();
  const failures = [];
  for (const theme of ["light", "dark"]) {
    for (const width of [1440, 390]) {
      const tag = `${theme}-${width}`;
      const ctx = await browser.newContext({ viewport: { width, height: 900 }, deviceScaleFactor: SHOTS ? 2 : 1, colorScheme: theme });
      await ctx.addInitScript(k => localStorage.setItem("remind_me_api_key", k), KEY);
      const page = await ctx.newPage();
      const errors = [];
      page.on("pageerror", e => errors.push(e.message));
      page.on("response", r => { if (r.status() >= 400) errors.push(`${r.status()} ${r.url()}`); });

      // Zoomed out: the three top-level topics, biggest first in the list.
      await page.goto(BASE + "/#explore", { waitUntil: "networkidle" });
      await stars(page).getByRole("button", { name: /^Engineering/ }).waitFor();
      assert.deepEqual(await page.evaluate(() => SKY.stars.map(s => s.label)), ["Engineering", "Mill Board", "Reading"]);
      await page.getByText("3 topics").waitFor();
      if (SHOTS) await page.screenshot({ path: `${SHOTS}/${tag}-sky-root.png` });

      // A click on the canvas star expands one level.
      await page.locator(".sky-canvas").scrollIntoViewIfNeeded();
      const p = await starPoint(page, "Engineering");
      await page.mouse.click(p.x, p.y);
      await crumbs(page).getByRole("button", { name: "Engineering" }).waitFor();
      await stars(page).getByRole("button", { name: /^Rust/ }).waitFor();

      // From the list, into Rust: memory stars up to the cap and a cluster for the rest.
      await stars(page).getByRole("button", { name: /^Rust/ }).click();
      const more = stars(page).getByRole("button", { name: /^\d+ more$/ });
      await more.waitFor();
      // The cap counts the focus: 299 memories, and the cluster holds the rest.
      assert.deepEqual(await page.evaluate(() => [SKY.stars.filter(s => s.kind === "memory").length, SKY.stars.find(s => s.kind === "more").count]), [299, 101]);
      await page.getByText("Capped at 300 stars").waitFor();
      if (SHOTS) await page.screenshot({ path: `${SHOTS}/${tag}-sky-rust.png` });
      await more.click();
      const members = page.getByRole("region", { name: "Members" });
      await members.getByText("400 memories in Rust").waitFor();
      await members.getByRole("button", { name: "Older" }).click();
      await members.getByText("51–100 of 400").waitFor();

      // Category filter, read server-side: decisions only.
      await page.getByLabel("Category").selectOption("decision");
      await page.waitForFunction(() => !S.sky.loading && SKY.stars.length > 0 && SKY.stars.every(s => s.kind !== "memory" || s.memory.category === "decision"));
      await page.getByLabel("Category").selectOption("");
      await page.waitForFunction(() => !S.sky.loading && SKY.stars.length > 100);

      const bad = await page.evaluate(lowContrast);
      if (bad.length) failures.push(`${tag} contrast: ${bad.slice(0, 5).join("; ")}`);
      const scroll = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
      if (scroll > 0) failures.push(`${tag} scrolls sideways by ${scroll}px`);

      // Scrolling out goes up a level; the crumbs go back to the root.
      await page.locator(".sky-canvas").scrollIntoViewIfNeeded();
      const box = await page.locator(".sky-canvas").boundingBox();
      await page.mouse.move(box.x + 5, box.y + box.height - 5);
      for (let i = 0; i < 4 && (await page.evaluate(() => S.sky.path.length)) === 3; i++) await page.mouse.wheel(0, 400);
      await page.waitForFunction(() => S.sky.path.length === 2 && !S.sky.loading);
      await crumbs(page).getByRole("button", { name: "All topics" }).click();
      await page.waitForFunction(() => S.sky.path.length === 1 && !S.sky.loading);

      // A memory star opens its Item.
      await stars(page).getByRole("button", { name: /^Reading/ }).click();
      await stars(page).getByRole("button", { name: /Sky fixture memory/ }).first().click();
      await page.waitForURL(/#item-mem_sky_/);

      if (errors.length) failures.push(`${tag} errors: ${errors.join("; ")}`);
      await ctx.close();
    }
  }
  await browser.close();
  if (failures.length) { console.error(failures.join("\n")); process.exit(1); }
  console.log("sky: ok");
})().catch(e => { console.error(e); process.exit(1); });
