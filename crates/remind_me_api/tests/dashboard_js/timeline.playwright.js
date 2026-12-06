// Browser test for the Timeline screen (#1690): the day rail with counts,
// hanging times, a conversation that unfolds through StretchText to its
// dialog and folds back, the project chip and the writer filter, day steps
// from the keyboard, WCAG AA contrast in both themes, and 390 px.
//
// Needs a running server with an API key whose store holds, written today,
// at least one captured conversation and one memory in another project or
// by another writer (scripts or tests can seed it with remind_me_add and
// remind_me_auto_capture), and Playwright with Chromium:
//   REMIND_ME_API_KEY=k rusty-remind-me api 8123 &
//   BASE=http://127.0.0.1:8123 KEY=k node crates/remind_me_api/tests/dashboard_js/timeline.playwright.js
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

(async () => {
  const browser = await chromium.launch();
  const errors = [];
  const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, deviceScaleFactor: SHOTS ? 2 : 1 });
  await ctx.addInitScript(key => { localStorage.setItem("remind_me_api_key", key); localStorage.removeItem("remind_me_project"); }, KEY);
  const page = await ctx.newPage();
  page.on("pageerror", e => errors.push(e.message));
  page.on("console", m => { if (m.type() === "error") errors.push(m.text()); });
  await page.goto(BASE + "/#timeline", { waitUntil: "networkidle" });

  // The rail: seven days and the week before, today current, with a count.
  const rail = page.getByRole("navigation", { name: "Days" });
  assert.equal(await rail.getByRole("link").count(), 8);
  const todayLink = rail.locator("[aria-current=page]");
  assert.match(await todayLink.innerText(), /^Today\s*\d+$/);
  assert.match(await rail.getByRole("link").last().innerText(), /^Last week/);
  assert.equal(await page.locator("main h2").innerText(), "Today");

  // The journal: hanging times, a kind word on every entry.
  const entries = page.locator("article.tl-e");
  const n = await entries.count();
  assert.ok(n >= 2, "seed at least two entries today");
  for (const t of await page.locator("time.tl-t").allInnerTexts()) assert.match(t, /^\d\d:\d\d$/);
  assert.equal(await page.locator(".tl-k").count(), n);

  // A conversation is one entry that unfolds to its dialog and folds back.
  const conv = entries.filter({ has: page.locator(".tl-k", { hasText: /^conversation/ }) }).first();
  const unfold = conv.getByRole("button", { name: "Unfold", exact: true });
  assert.equal(await unfold.getAttribute("aria-expanded"), "false");
  await unfold.click();
  const picker = conv.getByRole("group", { name: "Reading depth" });
  await picker.waitFor();
  await picker.getByRole("button", { name: /^Original/ }).click();
  assert.ok((await conv.locator("pre.st-r").innerText()).length > 0, "the dialog shows at Original");
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/timeline-light-unfolded.png`, fullPage: true });
  await conv.getByRole("button", { name: "Fold", exact: true }).click();
  await conv.locator(".st").waitFor({ state: "detached", timeout: 2000 });

  // The writer filter narrows the page and Everyone brings it back.
  const writers = page.getByRole("group", { name: "Writer" });
  assert.equal(await writers.count(), 1, "seed two writers today");
  {
    const chips = writers.getByRole("button");
    await chips.nth(1).click();
    await page.waitForFunction(() => document.querySelectorAll(".tl-writers button")[1].getAttribute("aria-pressed") === "true");
    assert.equal(await chips.nth(1).getAttribute("aria-pressed"), "true");
    assert.ok(await entries.count() < n, "one writer shows fewer entries");
    await chips.first().click();
    await page.waitForFunction(k => document.querySelectorAll("article.tl-e").length === k, n);
  }

  // The project chip reloads the day for that project only.
  const chip = page.getByRole("group", { name: "Project" }).getByRole("button").nth(1);
  assert.equal(await chip.count(), 1, "seed an active project with a memory today");
  {
    const project = await chip.innerText();
    const allToday = await rail.locator("[aria-current=page] .n").innerText();
    // Hold the rail's count reads (limit=1) so the switch is caught midway:
    // the old project's counts must not stay up under the new chip.
    let release;
    const held = new Promise(r => { release = r; });
    const isCount = u => /\/api\/memories\?/.test(u) && new URL(u).searchParams.get("limit") === "1";
    await page.route(u => isCount(u.href), async r => { await held; await r.continue(); });
    await chip.click();
    await page.waitForFunction(() => document.querySelector(".pchip[aria-pressed=true]") && document.querySelector(".pchip[aria-pressed=true]").textContent !== "All projects");
    await page.waitForTimeout(300);
    assert.equal(await rail.locator(".n").count(), 0, "no counts while the new project's are on their way (was " + allToday + ")");
    release();
    await page.unroute(u => isCount(u.href));
    const since = await page.evaluate(() => TL.periodWindow(TL.parsePeriod("", TL.dayKey(new Date()))));
    const want = await page.evaluate(async ([p, w]) => {
      const r = await fetch("/api/memories?" + new URLSearchParams({ ...w, project: p, limit: "1" }), { headers: { Authorization: "Bearer " + localStorage.getItem("remind_me_api_key") } });
      return (await r.json()).total;
    }, [project, since]);
    await page.waitForFunction(w => { const n = document.querySelector(".tl-days [aria-current=page] .n"); return n && n.textContent.trim() === String(w); }, want, { timeout: 5000 });
    // Every entry left is in that project, and some are.
    await page.waitForFunction(p => {
      const metas = [...document.querySelectorAll(".tl-who .meta")].map(m => m.textContent);
      return !document.querySelector("main [role=status]") && metas.length > 0 && metas.every(m => m.includes(p));
    }, project, { timeout: 5000 });
    assert.ok(await entries.count() < n, "the chip narrows the day");
    assert.equal(await page.locator(".chips-bar .scope").count(), 0, "Timeline honours the chip");
    await page.getByRole("group", { name: "Project" }).getByRole("button", { name: "All projects" }).click();
    await page.waitForLoadState("networkidle");
  }

  // Keyboard: ← goes a day back, → comes back; nothing after today.
  await page.locator("main h2").click();
  await page.keyboard.press("ArrowLeft");
  await page.waitForFunction(() => document.querySelector("main h2").textContent === "Yesterday");
  assert.match(page.url(), /#timeline-\d{4}-\d\d-\d\d$/);
  await page.keyboard.press("ArrowRight");
  await page.waitForFunction(() => document.querySelector("main h2").textContent === "Today");
  assert.equal(await page.getByRole("button", { name: /^Newer day/ }).isDisabled(), true);

  // A write anywhere refreshes the loaded day (Codex on #492): add from
  // another screen and come back, add while here, a refused add changes
  // nothing, and a delete from the memory's own screen is gone on return.
  {
    const todayCount = async () => Number((await rail.locator("[aria-current=page] .n").innerText()).trim());
    const entryCount = () => page.locator("article.tl-e").count();
    const settled = async (count, entries) => page.waitForFunction(([c, e]) => {
      const n = document.querySelector(".tl-days [aria-current=page] .n");
      return n && Number(n.textContent) === c && document.querySelectorAll("article.tl-e").length === e;
    }, [count, entries], { timeout: 5000 });
    const addFromRail = async text => {
      await page.locator("header.top").getByRole("button", { name: "Add" }).click();
      const form = page.getByRole("dialog", { name: "Add memory" });
      await form.getByRole("textbox").first().fill(text);
      await form.getByRole("button", { name: /^(Add|Save)/ }).last().click();
      await form.waitFor({ state: "detached", timeout: 3000 });
    };
    const c0 = await todayCount(), e0 = await entryCount();
    const before = errors.length;

    const away = "Timeline test: added from Search " + Date.now();
    await page.goto(BASE + "/#search");
    await page.locator("main").waitFor();
    await addFromRail(away);
    await page.goto(BASE + "/#timeline");
    await page.locator("article.tl-e h3", { hasText: away }).waitFor({ timeout: 5000 });
    await settled(c0 + 1, e0 + 1);

    const here = "Timeline test: added on the Timeline " + Date.now();
    // A refresh of the same project and day keeps its counts up meanwhile.
    let releaseSame;
    const heldSame = new Promise(r => { releaseSame = r; });
    const isCount = u => /\/api\/memories\?/.test(u) && new URL(u).searchParams.get("limit") === "1";
    await page.route(u => isCount(u.href), async r => { await heldSame; await r.continue(); });
    await addFromRail(here);
    await page.locator("article.tl-e h3", { hasText: here }).waitFor({ timeout: 5000 });
    assert.equal(await todayCount(), c0 + 1, "the old count stays up while the refresh is held");
    releaseSame();
    await page.unroute(u => isCount(u.href));
    await settled(c0 + 2, e0 + 2);

    await page.route("**/api/memories", r => (r.request().method() === "POST"
      ? r.fulfill({ status: 500, contentType: "application/json", body: JSON.stringify({ error: "refused by the test" }) })
      : r.continue()));
    const refused = "Timeline test: refused " + Date.now();
    await addFromRail(refused);
    await page.waitForLoadState("networkidle");
    await settled(c0 + 2, e0 + 2);
    assert.equal(await page.locator("article.tl-e h3", { hasText: refused }).count(), 0, "a refused add shows nothing");
    await page.unroute("**/api/memories");

    await page.locator("article.tl-e", { has: page.locator("h3", { hasText: here }) }).getByRole("link", { name: /^Open/ }).click();
    await page.locator("main").getByRole("button", { name: "Delete" }).first().click();
    const confirm = page.getByRole("dialog", { name: "Delete memory" });
    await confirm.getByRole("button", { name: "Delete" }).click();
    await confirm.waitFor({ state: "detached", timeout: 3000 });
    await page.goto(BASE + "/#timeline");
    await settled(c0 + 1, e0 + 1);
    assert.equal(await page.locator("article.tl-e h3", { hasText: here }).count(), 0, "the deleted entry is gone");
    // Expected here and nowhere else: the refused add's 500, and the 404 of
    // the deleted memory's own screen re-reading it after the delete.
    const block = errors.splice(before);
    const unexpected = block.filter(m => !/status of (500|404)/.test(m));
    assert.deepEqual(unexpected, [], "page errors while writing");
    assert.ok(block.some(m => /status of 500/.test(m)), "the refused add was sent");
  }

  // Any past day opens as a page; the week before last groups by day.
  await page.goto(BASE + "/#timeline-2020-01-15", { waitUntil: "networkidle" });
  await page.waitForFunction(() => document.querySelector("main h2").textContent === "Wednesday 15 January 2020");
  await page.getByText("Nothing saved").waitFor();
  await rail.getByRole("link").last().click();
  await page.waitForFunction(() => document.querySelector("main h2").textContent === "Last week");

  // Contrast in both themes, and no sideways scroll at 390 px.
  await page.goto(BASE + "/#timeline", { waitUntil: "networkidle" });
  await entries.filter({ has: page.getByRole("button", { name: "Unfold", exact: true }) }).first().getByRole("button", { name: "Unfold", exact: true }).click();
  await page.locator(".st").waitFor();
  for (const theme of ["light", "dark"]) {
    await page.evaluate(t => { document.documentElement.dataset.theme = t; }, theme);
    await page.waitForTimeout(300); // buttons ease their background between themes
    const bad = await page.evaluate(lowContrast);
    assert.deepEqual(bad, [], theme + " contrast");
    if (SHOTS) await page.screenshot({ path: `${SHOTS}/timeline-${theme}.png`, fullPage: true });
  }
  await page.setViewportSize({ width: 390, height: 844 });
  assert.ok(await page.evaluate(() => document.documentElement.scrollWidth) <= 390, "no sideways scroll at 390 px");
  if (SHOTS) {
    for (const theme of ["light", "dark"]) {
      await page.evaluate(t => { document.documentElement.dataset.theme = t; }, theme);
      await page.waitForTimeout(300);
      await page.screenshot({ path: `${SHOTS}/timeline-${theme}-390.png`, fullPage: true });
    }
  }

  await browser.close();
  if (errors.length) { console.error("FAIL page errors: " + errors.join("; ")); process.exit(1); }
  console.log("ok: Timeline rail and counts, hanging times, unfold and fold, writer and project filters, keyboard, any day, contrast, 390 px");
})().catch(e => { console.error(e); process.exit(1); });
