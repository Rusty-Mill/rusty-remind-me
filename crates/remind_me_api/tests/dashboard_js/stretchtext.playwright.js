// Browser test for the StretchText component (src/dashboard/stretchtext.js,
// Mill Board #1688), on a bare page holding nothing but that file, so it also
// proves the component needs nothing from the dashboard (Mill Board reuse).
//
// Needs Playwright with Chromium and no server:
//   node crates/remind_me_api/tests/dashboard_js/stretchtext.playwright.js
"use strict";
const { chromium } = require("playwright");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const SOURCE = fs.readFileSync(path.join(__dirname, "../../src/dashboard/stretchtext.js"), "utf8");
const RUNGS = [
  { label: "Title", text: "SQLite becomes the store backend" },
  { label: "Summary", text: "Nano chose SQLite after the R3 benchmark." },
  { label: "Facts", list: [], missing: "the facts drawn from this capture cannot be listed here yet." },
  { label: "Original", verbatim: "Nano: which one?\nClaude: SQLite." },
];

/** A bare page holding only the component, in its own window. */
async function bare(browser, errors) {
  const page = await browser.newPage({ viewport: { width: 390, height: 800 } });
  page.on("pageerror", e => errors.push(e.message));
  await page.setContent("<!DOCTYPE html><html><head></head><body><main id='m'></main></body></html>");
  return page;
}

async function mount(page, opts) {
  await page.addScriptTag({ content: SOURCE });
  await page.evaluate(([rungs, opts]) => {
    window.levels = [];
    const el = stretchText(rungs, { ...opts, onLevel: n => window.levels.push(n) });
    document.getElementById("m").append(el);
  }, [RUNGS, opts]);
}

const open = page => page.evaluate(() => [...document.querySelectorAll(".st-l")].map(p => (p.classList.contains("on") && !p.inert ? 1 : 0)).join(""));

(async () => {
  const browser = await chromium.launch();
  const errors = [];

  // The only global the file adds is its own.
  {
    const page = await bare(browser, errors);
    const before = await page.evaluate(() => Object.keys(window));
    await page.addScriptTag({ content: SOURCE });
    const added = (await page.evaluate(() => Object.keys(window))).filter(k => !before.includes(k));
    // A classic script's top-level const is global but not a window property.
    assert.deepEqual(added, []);
    assert.equal(await page.evaluate(() => typeof stretchText), "function");
    await page.close();
  }

  // Four rungs, opened at Summary; the missing rung says so in words.
  const page = await bare(browser, errors);
  await mount(page, { level: 1, label: "Reading depth" });
  assert.equal(await open(page), "1100");
  const picker = page.getByRole("group", { name: "Reading depth" });
  assert.equal(await picker.getByRole("button").count(), 4);
  assert.equal(await picker.getByRole("button", { name: "Summary" }).getAttribute("aria-pressed"), "true");
  assert.match(await picker.getByRole("button", { name: /Facts/ }).innerText(), /\(none\)/);
  assert.match(await page.locator("#st1-2 .st-none").textContent(), /^Not here: the facts drawn/);

  // Unfold to Original by click, then back up by the rung's own control.
  const unfold = page.getByRole("button", { name: "Unfold to Facts" });
  assert.equal(await unfold.getAttribute("aria-expanded"), "false");
  assert.equal(await unfold.getAttribute("aria-controls"), "st1-2");
  const top = await page.evaluate(() => document.querySelector(".st-rungs").getBoundingClientRect().top);
  await unfold.click();
  await page.getByRole("button", { name: "Unfold to Original" }).click();
  assert.equal(await open(page), "1111");
  assert.equal(await page.locator("pre.st-r").textContent(), "Nano: which one?\nClaude: SQLite.");
  assert.equal(await page.getByRole("button", { name: "Unfold", exact: true }).isDisabled(), true);
  const after = await page.evaluate(() => document.querySelector(".st-rungs").getBoundingClientRect().top);
  assert.equal(after, top, "unfolding moves nothing above it");
  const foldOriginal = page.getByRole("button", { name: "Fold up to Facts" }).first();
  assert.equal(await foldOriginal.getAttribute("aria-expanded"), "true");
  await foldOriginal.click();
  assert.equal(await open(page), "1110");
  await page.getByRole("button", { name: "Fold up to Title" }).first().click();
  assert.equal(await open(page), "1000");
  assert.deepEqual(await page.evaluate(() => window.levels), [2, 3, 2, 0]);

  // Keyboard: the picker's arrows, Home and End; folded rungs take no focus.
  await picker.getByRole("button", { name: "Title" }).focus();
  await page.keyboard.press("End");
  assert.equal(await open(page), "1111");
  assert.equal(await page.evaluate(() => document.activeElement.textContent), "Original");
  await page.keyboard.press("ArrowLeft");
  assert.equal(await open(page), "1110");
  await page.keyboard.press("Home");
  assert.equal(await open(page), "1000");
  await page.keyboard.press("Enter"); // a plain button: Enter on Title stays at Title
  const tabbable = await page.evaluate(() => [...document.querySelectorAll(".st-l:not(.on) button")].every(b => b.closest("[inert]")));
  assert.equal(tabbable, true, "folded rungs are inert");

  // Reduced motion: no unfolding animation.
  await page.emulateMedia({ reducedMotion: "reduce" });
  const transition = await page.evaluate(() => getComputedStyle(document.querySelector(".st-l")).transitionDuration);
  assert.equal(transition, "0s");

  // 390 px wide: nothing scrolls sideways at the deepest rung.
  await page.evaluate(() => document.querySelector(".st").stretch.set(3));
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth) <= 390);

  // A level outside the ladder is clamped, and one rung works.
  const clamped = await bare(browser, errors);
  await mount(clamped, { level: 9 });
  assert.equal(await open(clamped), "1111");
  const one = await bare(browser, errors);
  await one.addScriptTag({ content: SOURCE });
  const single = await one.evaluate(() => { const el = stretchText([{ label: "Only", missing: "nothing" }]); document.body.append(el); return el.querySelectorAll("button:disabled").length; });
  assert.equal(single, 2, "Fold up and Unfold are both disabled on a one-rung ladder");

  await browser.close();
  if (errors.length) { console.error("FAIL page errors: " + errors.join("; ")); process.exit(1); }
  console.log("ok: StretchText rungs, missing rung, click and keyboard, inert folds, reduced motion, 390 px, standalone");
})().catch(e => { console.error(e); process.exit(1); });
