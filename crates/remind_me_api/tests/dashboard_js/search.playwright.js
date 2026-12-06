// Browser test for the Search screen (#1689): a query with two chips gives
// paged results, chips come off cleanly, results page past 20 and a
// project chip goes back to page 1, a result
// card moves through its StretchText rungs, a saved search with its chips
// runs again, WCAG AA contrast in both themes, and 390 px.
//
// Needs a running server with an API key whose store holds, in project
// rusty-remind-me, more than 20 memories matching "store" (one a decision
// tagged r3, one a fact tagged r3), and Playwright with Chromium:
//   REMIND_ME_API_KEY=k rusty-remind-me api 8123 &
//   BASE=http://127.0.0.1:8123 KEY=k node crates/remind_me_api/tests/dashboard_js/search.playwright.js
// SHOTS=dir saves light and dark screenshots at 1440 and 390 px (2x).
"use strict";
const { chromium } = require("playwright");
const assert = require("node:assert/strict");

const BASE = process.env.BASE || "http://127.0.0.1:8123";
const KEY = process.env.KEY || "";
const SHOTS = process.env.SHOTS || "";

/** Text under 4.5:1 (3:1 when large) against what is behind it. Runs in the page. */
function lowContrast() {
  const rgba = c => { const m = c.match(/[\d.]+/g).map(Number); return { r: m[0], g: m[1], b: m[2], a: m.length > 3 ? m[3] : 1 }; };
  const lum = ({ r, g, b }) => { const f = v => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }; return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b); };
  const over = (t, u) => ({ r: t.r * t.a + u.r * (1 - t.a), g: t.g * t.a + u.g * (1 - t.a), b: t.b * t.a + u.b * (1 - t.a), a: 1 });
  const back = el => { const l = []; for (let n = el; n; n = n.parentElement) { const c = rgba(getComputedStyle(n).backgroundColor); if (c.a > 0) l.push(c); if (c.a >= 1) break; } return l.reverse().reduce((a, c) => over(c, a), { r: 255, g: 255, b: 255, a: 1 }); };
  const bad = [];
  for (const el of document.querySelectorAll("main *, aside *")) {
    if (![...el.childNodes].some(n => n.nodeType === 3 && n.textContent.trim())) continue;
    const s = getComputedStyle(el);
    if (s.visibility === "hidden" || s.display === "none" || el.closest("[inert]") || el.closest(":disabled")) continue;
    const fg = over(rgba(s.color), back(el)), bg = back(el);
    const [a, b] = [lum(fg), lum(bg)].sort((x, y) => y - x);
    const ratio = (a + 0.05) / (b + 0.05);
    const large = parseFloat(s.fontSize) >= 24 || (parseFloat(s.fontSize) >= 18.66 && Number(s.fontWeight) >= 700);
    if (ratio < (large ? 3 : 4.5)) bad.push(el.tagName + "." + el.className + " " + ratio.toFixed(2));
  }
  return bad;
}

/** Wait for the search in flight to land. */
async function settled(page) {
  await page.waitForTimeout(350); // the rail box waits 250 ms before it searches
  await page.waitForLoadState("networkidle");
  await page.waitForFunction(() => !SRS.loading);
}

const status = page => page.locator("main .head [role=status]").innerText();
const chipLabels = page => page.getByRole("group", { name: "Filters" }).locator(".fchip:not(.add)").allInnerTexts();

/** Add a chip through the "+ Filter" form, keyboard and pointer alike. */
async function addChip(page, kind, value, select) {
  await page.getByRole("button", { name: "Filter", exact: true }).click();
  const form = page.getByRole("form", { name: "Add a filter" });
  await form.getByLabel("Filter by").selectOption(kind);
  // The value control follows the kind on the next frame.
  const control = form.locator((select ? "select" : "input") + "[aria-label=Value]");
  if (select) await control.selectOption(value);
  else await control.fill(value);
  await form.getByRole("button", { name: "Add" }).click();
  await settled(page);
}

(async () => {
  const browser = await chromium.launch();
  const failures = [];
  const errors = [];
  const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: SHOTS ? 2 : 1 });
  await ctx.addInitScript(key => { localStorage.setItem("remind_me_api_key", key); localStorage.removeItem("remind_me_project"); }, KEY);
  const page = await ctx.newPage();
  page.on("pageerror", e => errors.push(e.message));
  page.on("console", m => { if (m.type() === "error") errors.push(m.text()); });
  await page.goto(BASE + "/#search", { waitUntil: "networkidle" });
  await settled(page);
  assert.equal(await page.locator("main h2").innerText(), "Memories");
  assert.match(await status(page), /^1–20 of \d+$/, "the first page of everything, 20 at a time");

  // A query and two chips: one paged search.
  await page.getByLabel("Search memories").fill("store");
  await settled(page);
  assert.equal(await page.locator("main h2").innerText(), "Results for “store”");
  await addChip(page, "project", "rusty-remind-me");
  await addChip(page, "tags", "r3");
  assert.deepEqual(await chipLabels(page), ["project: rusty-remind-me", "#r3"]);
  assert.equal(await status(page), "1–2 of 2");
  await addChip(page, "type", "decision", true);
  assert.equal(await status(page), "1–1 of 1");
  const card = page.locator("main article.res").first();
  assert.match(await card.innerText(), /SQLite chosen/);
  assert.match(await card.locator(".res-by").innerText(), /·/, "writer, surface and time");
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/search-chips-light.png`, fullPage: true });

  // StretchText: the card opens below its title and moves rung by rung.
  const depth = card.getByRole("group", { name: "Reading depth" });
  assert.notEqual(await card.locator(".st").getAttribute("data-level"), "0");
  await depth.getByRole("button", { name: /^Title/ }).click();
  assert.equal(await card.locator(".st").getAttribute("data-level"), "0");
  await depth.getByRole("button", { name: /^Title/ }).press("End");
  assert.equal(await card.locator(".st").getAttribute("data-level"), "3", "End goes to the bottom rung");

  // Chips come off cleanly, one at a time.
  await page.getByRole("button", { name: "Remove filter type: decision" }).click();
  await settled(page);
  assert.deepEqual(await chipLabels(page), ["project: rusty-remind-me", "#r3"]);
  assert.equal(await status(page), "1–2 of 2");

  // Save it with its chips, and watch it.
  await page.getByRole("button", { name: "Watch for new matches" }).click();
  const dialog = page.getByRole("dialog", { name: "Save search" });
  await dialog.waitFor();
  assert.match(await dialog.innerText(), /Also kept: project: rusty-remind-me/);
  await dialog.getByLabel("Name").fill("r3 store");
  await dialog.getByRole("button", { name: "Save search" }).click();
  await dialog.waitFor({ state: "detached" });
  await page.waitForLoadState("networkidle");
  const savedBtn = page.locator("aside").getByRole("button", { name: /^r3 store/ });
  assert.match(await savedBtn.innerText(), /watching/);

  // Clear everything; page past the first 20.
  await page.getByRole("button", { name: "Clear all" }).click();
  await page.getByLabel("Search memories").fill("");
  await settled(page);
  assert.deepEqual(await chipLabels(page), []);
  await page.getByLabel("Search memories").fill("store");
  await settled(page);
  const pages = page.getByRole("navigation", { name: "Pages" });
  await pages.getByRole("button", { name: "Next →" }).click();
  await settled(page);
  assert.match(await status(page), /^21–\d+ of \d+$/);
  assert.equal(await pages.getByRole("button", { name: "← Previous" }).isEnabled(), true);
  // A project chip is a new search: back to its first page.
  await addChip(page, "project", "rusty-remind-me");
  assert.match(await status(page), /^1–/, "the project chip resets paging");

  // The saved search runs again with its query and chips.
  await savedBtn.click();
  await settled(page);
  assert.deepEqual(await chipLabels(page), ["project: rusty-remind-me", "#r3"]);
  assert.equal(await page.getByLabel("Search memories").inputValue(), "store");
  assert.equal(await status(page), "1–2 of 2");

  // Contrast in both themes, with the add-filter form open.
  await page.getByRole("button", { name: "Filter", exact: true }).click();
  for (const theme of ["light", "dark"]) {
    await page.evaluate(t => { document.documentElement.dataset.theme = t; }, theme);
    await page.waitForTimeout(100);
    const bad = await page.evaluate(lowContrast);
    if (bad.length) failures.push(`${theme} contrast: ${bad.slice(0, 5).join("; ")}`);
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/search-${theme}.png`, fullPage: true });
  }

  // 390 px: nothing scrolls sideways, and the chips still come off.
  await page.setViewportSize({ width: 390, height: 844 });
  await page.waitForTimeout(150);
  const wide = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
  if (wide > 0) failures.push(`390 px scrolls sideways by ${wide}px`);
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/search-mobile.png`, fullPage: true });
  await page.getByRole("button", { name: "Remove filter #r3" }).click();
  await settled(page);
  assert.deepEqual(await chipLabels(page), ["project: rusty-remind-me"]);

  if (errors.length) failures.push("page errors: " + errors.join("; "));
  await browser.close();
  if (failures.length) { console.error(failures.join("\n")); process.exit(1); }
  console.log("search: ok");
})().catch(e => { console.error(e); process.exit(1); });
