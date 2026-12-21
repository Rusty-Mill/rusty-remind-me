// Browser smoke test for the dashboard: every screen and form opens without an
// error, nothing is fetched from another host, first paint is quick, text
// clears WCAG AA contrast in light and dark, and 390 px does not scroll
// sideways. The shell (#1686): every view is reachable by the rail, the
// command palette and its URL; the project chip filters the memory list; the
// palette works from the keyboard alone. Admin and wiki (#1693): compile is
// a pending count and one button, the database path shows only in Admin,
// and the maintainer brief opens from Admin's Advanced disclosure.
// Decisions (#1692): a review saves from the screen and moves the decision
// out of its group.
// Today (#1687): the landing screen's strip counts match the API, its
// tickets open their memory, and an overdue reminder's Done clears it.
//
// Needs a running server with an API key and Playwright with Chromium:
//   REMIND_ME_API_KEY=k rusty-remind-me api 8123 &
//   BASE=http://127.0.0.1:8123 KEY=k node crates/remind_me_api/tests/dashboard_js/smoke.playwright.js
// SHOTS=dir also saves a screenshot of each screen per theme (2x).
"use strict";
const { chromium } = require("playwright");
const assert = require("node:assert/strict");

const BASE = process.env.BASE || "http://127.0.0.1:8123";
const KEY = process.env.KEY || "";
const SHOTS = process.env.SHOTS || "";
const VIEWS = ["Today", "Search", "Explore", "Timeline", "Decisions", "Questions", "Candidates", "Wiki", "Dialogs", "Admin"];
const ADMIN = ["Server", "Stats", "Wiki upkeep", "Projects", "Saved searches", "Keys and clients"];
const MODALS = [["Add", "Add memory"], ["Import", "Import chat history"]];

/** Every element with its own text whose contrast against the colour behind
 * it is under 4.5:1 (3:1 for large text). Runs in the page. */
function lowContrast() {
  const rgba = c => { const m = c.match(/[\d.]+/g).map(Number); return { r: m[0], g: m[1], b: m[2], a: m.length > 3 ? m[3] : 1 }; };
  const lum = ({ r, g, b }) => {
    const f = v => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; };
    return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);
  };
  const over = (top, under) => ({ r: top.r * top.a + under.r * (1 - top.a), g: top.g * top.a + under.g * (1 - top.a), b: top.b * top.a + under.b * (1 - top.a), a: 1 });
  const background = el => {
    const layers = [];
    for (let n = el; n; n = n.parentElement) {
      const c = rgba(getComputedStyle(n).backgroundColor);
      if (c.a > 0) layers.push(c);
      if (c.a >= 1) break;
    }
    return layers.reverse().reduce((acc, c) => over(c, acc), { r: 255, g: 255, b: 255, a: 1 });
  };
  const bad = [];
  for (const el of document.querySelectorAll("body *")) {
    const own = [...el.childNodes].some(n => n.nodeType === 3 && n.textContent.trim());
    if (!own || !el.getClientRects().length) continue;
    const st = getComputedStyle(el);
    if (st.visibility === "hidden" || Number(st.opacity) === 0) continue;
    let alpha = 1;
    for (let n = el; n; n = n.parentElement) alpha *= Number(getComputedStyle(n).opacity);
    const bg = background(el);
    const fg = over({ ...rgba(st.color), a: rgba(st.color).a * alpha }, bg);
    const [l1, l2] = [lum(fg), lum(bg)].sort((a, b) => b - a);
    const ratio = (l1 + 0.05) / (l2 + 0.05);
    const large = parseFloat(st.fontSize) >= 24 || (parseFloat(st.fontSize) >= 18.66 && Number(st.fontWeight) >= 700);
    const disabled = el.closest("button:disabled,input:disabled");
    if (!disabled && ratio < (large ? 3 : 4.5)) bad.push(`${ratio.toFixed(2)} ${el.tagName.toLowerCase()}.${el.className} "${el.textContent.trim().slice(0, 40)}"`);
  }
  return bad;
}

async function open(page, name, nav = "Views") {
  const tabs = page.getByRole("navigation", { name: nav });
  await tabs.getByRole("link", { name: new RegExp("^" + name) }).click();
  await tabs.locator("[aria-current=page]", { hasText: name }).waitFor();
  await page.waitForLoadState("networkidle");
}

/** Every screen: the rail's views, then Admin's pages. */
async function eachScreen(page, visit) {
  for (const v of VIEWS) { await open(page, v); await visit(v); }
  for (const a of ADMIN) { await open(page, a, "Admin"); await visit("admin-" + a); }
}

(async () => {
  const browser = await chromium.launch();
  const failures = [];
  const foreign = [];

  // 1. No key stored: the in-page key form asks for one, and the data loads after.
  {
    const page = await browser.newPage();
    page.on("request", r => { if (!r.url().startsWith(BASE)) foreign.push(r.url()); });
    await page.goto(BASE + "/");
    const form = page.getByRole("dialog", { name: /needs an API key/ });
    await form.waitFor();
    await form.getByLabel("API key").fill(KEY);
    await form.getByRole("button", { name: "Use this key" }).click();
    await form.waitFor({ state: "detached", timeout: 2000 });
    await page.waitForLoadState("networkidle");
    assert.match(await page.locator(".brand small").innerText(), /\d+ memories/);
    const fcp = await page.evaluate(() => (performance.getEntriesByName("first-contentful-paint")[0] || {}).startTime);
    console.log("first contentful paint", Math.round(fcp), "ms");
    if (!(fcp < 300)) failures.push("first content took " + fcp + " ms");
    await page.close();
  }

  // 2. Every screen and form, in both themes, at 1440 px.
  for (const theme of ["light", "dark"]) {
    // The OS scheme picks the theme; data-theme on <html> must override it.
    const os = theme === "light" ? "dark" : "light";
    const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 }, colorScheme: os, deviceScaleFactor: SHOTS ? 2 : 1 });
    await ctx.addInitScript(key => localStorage.setItem("remind_me_api_key", key), KEY);
    const page = await ctx.newPage();
    const errors = [];
    page.on("pageerror", e => errors.push(e.message));
    page.on("console", m => { if (m.type() === "error") errors.push(m.text()); });
    page.on("request", r => { if (!r.url().startsWith(BASE)) foreign.push(r.url()); });
    await page.goto(BASE + "/", { waitUntil: "networkidle" });
    await page.evaluate(t => { document.documentElement.dataset.theme = t; }, theme);
    const ground = await page.evaluate(() => getComputedStyle(document.body).backgroundColor);
    assert.equal(ground, theme === "light" ? "rgb(244, 245, 247)" : "rgb(17, 19, 22)", "data-theme overrides the OS scheme");
    await eachScreen(page, async v => {
      const bad = await page.evaluate(lowContrast);
      if (bad.length) failures.push(`${theme} ${v} contrast: ${bad.slice(0, 5).join("; ")}`);
      if (SHOTS) await page.screenshot({ path: `${SHOTS}/${theme}-${v.toLowerCase().replace(/ /g, "-")}.png`, fullPage: true });
    });
    await open(page, "Search");
    for (const [button, title] of MODALS) {
      await page.locator("header.top").getByRole("button", { name: button }).click();
      const dialog = page.getByRole("dialog", { name: title });
      await dialog.waitFor();
      await page.waitForLoadState("networkidle");
      const bad = await page.evaluate(lowContrast);
      if (bad.length) failures.push(`${theme} ${title} contrast: ${bad.slice(0, 5).join("; ")}`);
      if (SHOTS) await page.screenshot({ path: `${SHOTS}/${theme}-modal-${button.toLowerCase()}.png` });
      await page.keyboard.press("Escape");
      await dialog.waitFor({ state: "detached", timeout: 2000 });
    }
    // A wiki page with links, the compile dialog and a memory's reminder form.
    await open(page, "Wiki");
    const firstPage = page.locator("aside .sidebtn").first();
    if (await firstPage.count()) { await firstPage.click(); await page.locator("article.panel").waitFor(); }
    await page.locator(".mem, .empty, article").first().waitFor();
    // A result's Open link: the item carries the memory's actions.
    await open(page, "Search");
    const openItem = page.locator("main article.res").getByRole("link", { name: "Open" }).first();
    if (await openItem.count()) { await openItem.click(); await page.locator("main .item").waitFor(); }
    const clock = page.getByRole("button", { name: /^(Remind me|Change reminder)$/ }).first();
    if (await clock.count()) {
      await clock.click();
      await page.getByRole("dialog", { name: "Set reminder" }).waitFor();
      await page.getByRole("button", { name: "Cancel" }).click();
    }
    // The reader (#1688): a memory unfolds to its Original and folds back.
    // Seed a capture first to see all four rungs; any memory opens it.
    const read = page.locator(".mem").filter({ hasText: "summary" }).getByRole("button", { name: "Read" }).first();
    const anyRead = page.getByRole("button", { name: "Read", exact: true }).first();
    if (await anyRead.count()) {
      await ((await read.count()) ? read : anyRead).click();
      const reader = page.getByRole("dialog", { name: "Read" });
      const depth = reader.getByRole("group", { name: "Reading depth" });
      await depth.waitFor();
      await depth.getByRole("button", { name: /^Original/ }).click();
      assert.equal(await reader.locator(".st").getAttribute("data-level"), "3");
      await page.waitForTimeout(400); // let the rungs finish unfolding
      const bad = await page.evaluate(lowContrast);
      if (bad.length) failures.push(`${theme} reader contrast: ${bad.slice(0, 5).join("; ")}`);
      if (SHOTS) await page.screenshot({ path: `${SHOTS}/${theme}-reader.png` });
      await depth.getByRole("button", { name: /^Title/ }).click();
      assert.equal(await reader.locator(".st").getAttribute("data-level"), "0");
      await page.keyboard.press("Escape");
      await reader.waitFor({ state: "detached", timeout: 2000 });
    } else failures.push("no memory to read: seed one");
    // Typing in the rail's search box keeps focus through the re-render, and
    // from another view it lands on Search.
    await open(page, "Wiki");
    await page.getByLabel("Search memories").fill("SQLite");
    await page.waitForTimeout(400);
    await page.waitForLoadState("networkidle");
    assert.equal(await page.evaluate(() => document.activeElement.id), "search", "the search box keeps focus");
    assert.equal(new URL(page.url()).hash, "#search");
    await page.getByLabel("Search memories").fill("");
    await page.waitForTimeout(400);
    await page.waitForLoadState("networkidle");

    // The palette, keyboard only: open, jump to a view by a spoken name.
    await page.keyboard.press("Control+k");
    const palette = page.getByRole("dialog", { name: "Command palette" });
    await palette.waitFor();
    // Arrow moves keep the selection visible when the list overflows its box.
    await page.setViewportSize({ width: 1440, height: 320 });
    for (let i = 0; i < 8; i++) await page.keyboard.press("ArrowDown");
    await page.waitForTimeout(100);
    const shown = await page.evaluate(() => {
      const list = document.getElementById("pal-list"), opt = list.querySelector("[aria-selected=true]");
      const a = list.getBoundingClientRect(), b = opt.getBoundingClientRect();
      return list.scrollHeight > list.clientHeight && b.top >= a.top - 1 && b.bottom <= a.bottom + 1;
    });
    if (!shown) failures.push(`${theme} palette selection is not scrolled into view`);
    await page.setViewportSize({ width: 1440, height: 900 });
    if (theme === "light" || SHOTS) {
      await page.keyboard.type("dia");
      const bad = await page.evaluate(lowContrast);
      if (bad.length) failures.push(`${theme} palette contrast: ${bad.slice(0, 5).join("; ")}`);
      if (SHOTS) await page.screenshot({ path: `${SHOTS}/${theme}-palette.png` });
      await page.keyboard.press("Control+a");
    }
    // Tab stays in the palette: the page behind it is inert.
    await page.keyboard.press("Tab");
    await page.keyboard.press("Shift+Tab");
    assert.equal(await page.evaluate(() => document.activeElement.dataset.k), "palette-q", "focus stays in the palette");
    assert.equal(await page.evaluate(() => document.getElementById("app").inert), true, "the page behind is inert");
    await page.keyboard.type("dialogs");
    await page.keyboard.press("Enter");
    await palette.waitFor({ state: "detached", timeout: 2000 });
    assert.equal(new URL(page.url()).hash, "#sources", "the palette jumps to Dialogs");

    // A memory by id, through the palette, then by its URL.
    const id = await page.evaluate(() => SRS.page.memories[0] && SRS.page.memories[0].id);
    if (id) {
      await page.keyboard.press("Control+k");
      await palette.waitFor();
      await page.keyboard.type(id);
      await page.keyboard.press("Enter");
      await page.locator("main .item").waitFor();
      assert.equal(new URL(page.url()).hash, "#item-" + id);
    }
    await page.goto(BASE + "/#wiki-dialog-store", { waitUntil: "networkidle" });
    await page.evaluate(t => { document.documentElement.dataset.theme = t; }, theme);
    if (await page.locator("aside .sidebtn").count()) await page.locator("article.panel").waitFor();

    // The project chip filters the memory list and survives a reload.
    const chips = page.getByRole("group", { name: "Project" });
    if (await chips.count()) {
      await open(page, "Search");
      const all = await page.locator("main .mem").count();
      const chip = chips.getByRole("button").nth(1);
      const name = await chip.innerText();
      await chip.click();
      await page.waitForLoadState("networkidle");
      await page.waitForTimeout(200);
      const some = await page.locator("main .mem").count();
      if (!(some < all)) failures.push(`${theme} chip ${name} did not narrow the list (${some} of ${all})`);
      if (SHOTS) await page.screenshot({ path: `${SHOTS}/${theme}-chip.png` });
      await page.reload({ waitUntil: "networkidle" });
      assert.equal(await chips.getByRole("button", { pressed: true }).innerText(), name, "the chip is kept");
      await chips.getByRole("button", { name: "All projects" }).click();
      await page.waitForLoadState("networkidle");
    }
    // Admin and wiki (#1693).
    {
      await page.goto(BASE + "/#wiki", { waitUntil: "networkidle" });
      await page.evaluate(t => { document.documentElement.dataset.theme = t; }, theme);
      const strip = page.getByRole("region", { name: "Compile" });
      assert.match(await strip.innerText(), /pending|Every memory is in the wiki/);
      await strip.getByRole("button", { name: /Compile now \(local model\)|Compiling/ }).waitFor();
      assert.equal(await page.getByText("Mark integrated").count(), 0, "no maintainer plumbing on Wiki");
      const dbPath = await page.evaluate(() => S.admin.status && S.admin.status.database_path);
      for (const v of VIEWS.filter(v => v !== "Admin")) {
        await open(page, v);
        if (dbPath && (await page.locator("#app").innerText()).includes(dbPath)) failures.push(`${theme} ${v} shows the database path`);
      }
      await open(page, "Admin");
      await open(page, "Server", "Admin");
      if (dbPath) await page.getByText(dbPath).first().waitFor();
      await page.getByRole("button", { name: "Download JSON", exact: true }).waitFor();
      await page.getByRole("button", { name: "Back up now" }).waitFor();
      await open(page, "Wiki upkeep", "Admin");
      await page.getByText(/^Advanced:/).click();
      await page.getByRole("button", { name: "Open the maintainer brief" }).click();
      const brief = page.getByRole("dialog", { name: "Wiki maintainer brief" });
      await brief.waitFor();
      await page.waitForLoadState("networkidle");
      const bad = await page.evaluate(lowContrast);
      if (bad.length) failures.push(`${theme} maintainer brief contrast: ${bad.slice(0, 5).join("; ")}`);
      if (SHOTS) await page.screenshot({ path: `${SHOTS}/${theme}-modal-brief.png` });
      await page.keyboard.press("Escape");
      await brief.waitFor({ state: "detached", timeout: 2000 });
    }
    if (errors.length) failures.push(`${theme} page errors: ${errors.join("; ")}`);
    await ctx.close();
  }

  // 2b. Decisions (#1692): the strip filters by group, a due decision's
  // review saves and moves it out of "Due for review", and the action items
  // tab opens. Skipped where the store has no due decision.
  {
    const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    await ctx.addInitScript(key => localStorage.setItem("remind_me_api_key", key), KEY);
    const page = await ctx.newPage();
    const errors = [];
    page.on("pageerror", e => errors.push(e.message));
    await page.goto(BASE + "/#decisions", { waitUntil: "networkidle" });
    const strip = page.getByRole("group", { name: "Show one group" });
    await strip.waitFor();
    const count = async label => Number(await strip.getByRole("button", { name: new RegExp("^" + label) }).locator("b").innerText());
    const due = await count("Due for review");
    if (due > 0) {
      await strip.getByRole("button", { name: /^Due for review/ }).click();
      const ticket = page.locator("article.dec-t[data-g=due]").first();
      await ticket.getByRole("button", { name: "Review" }).click();
      await ticket.getByRole("button", { name: "Held up" }).click();
      await ticket.getByLabel("Note (optional)").fill("smoke test");
      await ticket.getByRole("button", { name: "Save review" }).click();
      await page.waitForLoadState("networkidle");
      await page.waitForTimeout(200);
      const after = await count("Due for review");
      if (after !== due - 1) failures.push(`decisions: due went ${due} to ${after} after a review`);
      await strip.getByRole("button", { name: /^Due for review/ }).click();
    }
    await page.getByRole("navigation", { name: "Decisions tabs" }).getByRole("link", { name: /^Action items/ }).click();
    await page.locator("table.dec-items, main .empty").first().waitFor();
    assert.equal(new URL(page.url()).hash, "#decisions-actions");
    if (errors.length) failures.push(`decisions page errors: ${errors.join("; ")}`);
    await ctx.close();
  }

  // 2b'. While Today's data is in flight it shows loading, never a false
  // empty answer or a zero counter (#1731); and it asks for each thing once (#1727).
  {
    const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    await ctx.addInitScript(key => localStorage.setItem("remind_me_api_key", key), KEY);
    const page = await ctx.newPage();
    const calls = [];
    page.on("request", r => { const u = new URL(r.url()); if (u.pathname.startsWith("/api/")) calls.push(u.pathname + u.search); });
    await ctx.route("**/api/memories?*", async route => { await new Promise(r => setTimeout(r, 1500)); await route.continue(); });
    await page.goto(BASE + "/", { waitUntil: "domcontentloaded" });
    await page.locator(".strip").waitFor();
    const text = await page.locator("main").innerText();
    assert.doesNotMatch(text, /Nothing saved yet today|Nothing is waiting on you|nothing new yet/, "no empty state while loading");
    assert.match(await page.locator(".strip").innerText(), /…/, "counters read as loading");
    assert.equal(await page.locator(".strip").getAttribute("aria-busy"), "true");
    await page.waitForLoadState("networkidle");
    assert.equal(await page.locator(".strip").getAttribute("aria-busy"), "false");
    const dup = calls.filter((c, i) => calls.indexOf(c) !== i);
    assert.deepEqual(dup, [], "every cold-load call is made once");
    assert.ok(calls.length <= 12, "Today's cold load stays small: " + calls.length + " calls");
    assert.deepEqual(calls.filter(c => /^\/api\/(stats|vitality|analytics\/trend|entities|dialogs|saved-searches)/.test(c)), [], "no other screen's data is read at boot");
    // The reminders fold stays open once opened, through the render its load starts.
    await page.locator("details.fold summary").click();
    await page.waitForLoadState("networkidle");
    assert.equal(await page.locator("details.fold").evaluate(d => d.open), true, "All reminders stays open");
    await ctx.close();
  }

  // 2c. Today is the landing screen, and its numbers are the API's.
  {
    const ctx = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    await ctx.addInitScript(key => localStorage.setItem("remind_me_api_key", key), KEY);
    const page = await ctx.newPage();
    const errors = [];
    page.on("pageerror", e => errors.push(e.message));
    await page.goto(BASE + "/", { waitUntil: "networkidle" });
    await page.locator(".today-h").waitFor();
    assert.match(await page.locator("nav[aria-label=Views] [aria-current=page]").innerText(), /^Today/, "Today is the landing view");
    const get = path => page.evaluate(async p => (await fetch("/api" + p, { headers: { Authorization: "Bearer " + localStorage.getItem("remind_me_api_key") } })).json(), path);
    const cell = label => page.locator(".strip .cell", { hasText: label }).locator("b").evaluate(b => b.firstChild.textContent);
    const actions = (await get("/memories?memory_type=action_item&limit=100")).memories
      .filter(m => !m.outcome && !["done", "dropped"].includes(m.metadata && m.metadata.status)).length;
    assert.equal(await cell("Open actions"), String(actions), "open actions match the API");
    const reviews = (await get("/digest?since_days=1")).reviews_due.length;
    const overdue = (await get("/reminders?when=overdue&limit=100")).memories;
    assert.equal(await cell("Waiting on you"), String(reviews + overdue.length), "waiting on you matches the API");
    assert.equal(await page.locator(".wait-i").count(), reviews + overdue.length);
    const midnight = new Date(); midnight.setHours(0, 0, 0, 0);
    const recent = (await get("/memories?limit=1&since=" + encodeURIComponent(midnight.toISOString()))).total;
    assert.equal(await cell("Captured today"), String(recent), "captured today matches the API");
    assert.match(await page.locator(".health").innerText(), /^Server (healthy|needs attention)/);
    // An overdue reminder's Done clears it.
    if (overdue.length) {
      await page.locator(".wait-i", { hasText: "Overdue reminder" }).first().getByRole("button", { name: /Mark reminder done/ }).click();
      await page.waitForLoadState("networkidle");
      await page.waitForTimeout(200);
      assert.equal((await get("/reminders?when=overdue&limit=100")).memories.length, overdue.length - 1, "Done clears the reminder");
      assert.equal(await page.locator(".wait-i").count(), reviews + overdue.length - 1, "the panel drops it");
    } else {
      failures.push("today: seed an overdue reminder to exercise Done");
    }
    // Adding a memory from Today shows it in the feed without leaving the screen.
    await page.locator("header.top").getByRole("button", { name: "Add" }).click();
    const form = page.getByRole("dialog", { name: "Add memory" });
    const added = "Smoke: added from Today " + Date.now();
    await form.getByRole("textbox").first().fill(added);
    await form.getByRole("button", { name: /^(Add|Save)/ }).last().click();
    await form.waitFor({ state: "detached", timeout: 3000 });
    await page.locator("a.ticket", { hasText: added }).waitFor({ timeout: 3000 });
    assert.equal(await cell("Captured today"), String(recent + 1), "the count follows the add");
    // A ticket opens its memory, by keyboard.
    const first = page.locator("a.ticket").first();
    const href = await first.getAttribute("href");
    await first.focus();
    await page.keyboard.press("Enter");
    await page.locator("main .item").waitFor();
    assert.equal(new URL(page.url()).hash, href);
    if (errors.length) failures.push(`today page errors: ${errors.join("; ")}`);
    await ctx.close();
  }

  // 3. 390 px: nothing scrolls sideways on any screen.
  {
    const ctx = await browser.newContext({ viewport: { width: 390, height: 844 }, deviceScaleFactor: SHOTS ? 2 : 1 });
    await ctx.addInitScript(key => localStorage.setItem("remind_me_api_key", key), KEY);
    const page = await ctx.newPage();
    await page.goto(BASE + "/", { waitUntil: "networkidle" });
    await eachScreen(page, async v => {
      const wide = await page.evaluate(() => document.documentElement.scrollWidth);
      if (wide > 390) failures.push(`390px ${v} is ${wide}px wide`);
      // #1715: Decisions and Dialogs are one tap from the rail and land on their screens.
      const route = { Decisions: ["#decisions", "Decisions"], Dialogs: ["#sources", "Dialogs"] }[v];
      if (route) {
        assert.equal(new URL(page.url()).hash, route[0], `390px ${v} routes to ${route[0]}`);
        await page.locator("#main h2", { hasText: route[1] }).first().waitFor({ timeout: 5000 });
      }
      if (SHOTS && (v === "Search" || v === "Today")) await page.screenshot({ path: `${SHOTS}/mobile-${v.toLowerCase()}.png` });
    });
    await ctx.close();
  }

  // 4. The compile run, against a mocked /api/wiki/compile/auto (#1693). A
  // status read that began before Start and answers after it, with the older
  // running:false, must not stop the polling; the end of the run reloads the
  // pages and the backlog. Nothing here starts a real compile.
  {
    const ctx = await browser.newContext();
    await ctx.addInitScript(key => localStorage.setItem("remind_me_api_key", key), KEY);
    const page = await ctx.newPage();
    const idle = { running: false, max_batches: 0 };
    const running = { running: true, max_batches: 5, started_ms: Date.now() };
    const done = { running: false, max_batches: 5, started_ms: running.started_ms, finished_ms: running.started_ms + 1000,
      report: { batches: 1, sources_integrated: 2, pages_written: ["Mock page"], pending: 0 } };
    let mode = "boot", posts = 0, holdRelease, held = null, wikiReads = 0;
    const json = (route, body, status = 200) => route.fulfill({ status, contentType: "application/json", body: JSON.stringify(body) });
    page.on("request", r => { const u = new URL(r.url()); if (u.pathname === "/api/wiki" || u.pathname === "/api/wiki/status") wikiReads++; });
    await page.route("**/api/wiki/compile/auto", async route => {
      if (route.request().method() === "POST") { posts++; mode = "running"; return json(route, running, 202); }
      if (mode === "hold") { held = new Promise(r => { holdRelease = r; }); await held; return json(route, idle); }
      if (mode === "running") { mode = "finish"; return json(route, running); }
      if (mode === "finish") return json(route, done);
      return json(route, idle);
    });
    await page.goto(BASE + "/#wiki", { waitUntil: "networkidle" });
    const button = page.getByRole("region", { name: "Compile" }).getByRole("button");
    await button.waitFor();
    mode = "hold";
    await page.evaluate(() => { loadCompileRun(); }); // a status read in flight
    while (!holdRelease) await page.waitForTimeout(20);
    await page.evaluate(() => startCompile()); // Start answers first: running
    assert.equal(await page.evaluate(() => S.wiki.run.running), true);
    const before = wikiReads;
    holdRelease(); // the stale read answers now with running:false
    await page.waitForTimeout(300);
    // Taken in, it would read as the run ending: a reload of pages and backlog.
    if (wikiReads !== before || !(await page.evaluate(() => S.wiki.run.running))) failures.push("compile: a stale status read replaced the started run");
    assert.match(await button.innerText(), /Compiling/);
    // Polls every 5 s: one says running, the next says finished.
    await page.waitForFunction(() => S.wiki.run && !S.wiki.run.running && S.wiki.run.report, null, { timeout: 15000 });
    await page.waitForLoadState("networkidle");
    if (!(wikiReads > before)) failures.push("compile: the end of the run did not reload pages and backlog");
    assert.equal(posts, 1, "Start was sent once");
    assert.match(await page.getByRole("region", { name: "Compile" }).innerText(), /Compiled 1 batch/);
    await ctx.close();
  }

  await browser.close();
  if (foreign.length) failures.push("requests to other hosts: " + [...new Set(foreign)].join(", "));
  if (failures.length) { console.error("FAIL\n" + failures.join("\n")); process.exit(1); }
  console.log("ok: " + (VIEWS.length + ADMIN.length) + " screens, " + MODALS.length + " forms, light and dark, 390 px");
})().catch(e => { console.error(e); process.exit(1); });
