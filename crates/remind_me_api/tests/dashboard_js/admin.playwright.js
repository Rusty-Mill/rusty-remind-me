// Browser test for Admin's buttons on POST /api/admin/{verb} (Mill Board #1696).
//
// The admin key is typed per admin session and held in memory only. With
// the flat key typed there, the session is refused and the page shows the
// host command that issues an admin key. With an admin key Back up now and
// the archive dry run report what they did, a real prune asks first, a key
// is issued and shown once, and revoking it asks first. The admin key never
// reaches localStorage, and leaving Admin ends the session and drops the
// issued key. Light and dark at 1440 and 390.
//
// Needs a running server with an API key, an admin key issued on the host,
// and Playwright with Chromium:
//   REMIND_ME_API_KEY=k rusty-remind-me api 8123 &
//   rusty-remind-me admin api-key '{"action":"issue","name":"ops","scope":"admin"}'
//   BASE=http://127.0.0.1:8123 KEY=k ADMIN_KEY=<printed key> node crates/remind_me_api/tests/dashboard_js/admin.playwright.js
// SHOTS=dir also saves screenshots (2x).
"use strict";
const { chromium } = require("playwright");
const assert = require("node:assert/strict");

const BASE = process.env.BASE || "http://127.0.0.1:8123";
const KEY = process.env.KEY || "";
const ADMIN_KEY = process.env.ADMIN_KEY || "";
const SHOTS = process.env.SHOTS || "";

async function withKey(browser, key, theme, width) {
  const ctx = await browser.newContext({ viewport: { width, height: 900 }, deviceScaleFactor: SHOTS ? 2 : 1, colorScheme: theme });
  await ctx.addInitScript(k => localStorage.setItem("remind_me_api_key", k), key);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", e => errors.push(e.message));
  return { ctx, page, errors };
}

/** Start an admin session with `key` through its form. */
async function startSession(page, key) {
  await page.getByRole("button", { name: "Start admin session" }).first().click();
  const form = page.getByRole("dialog", { name: "Start an admin session" });
  await form.getByLabel("Admin key").fill(key);
  await form.getByRole("button", { name: "Start session" }).click();
  await form.waitFor({ state: "detached" });
}

/** Every value in localStorage, to check the admin key is not among them. */
const stored = page => page.evaluate(() => Object.keys(localStorage).map(k => localStorage.getItem(k)));

(async () => {
  assert.ok(ADMIN_KEY, "set ADMIN_KEY to a key issued with scope admin");
  const browser = await chromium.launch();
  const failures = [];

  // The flat key is not an admin key: refused, with the command to fix it.
  {
    const { ctx, page, errors } = await withKey(browser, KEY, "light", 1440);
    await page.goto(BASE + "/#admin-server", { waitUntil: "networkidle" });
    assert.ok(await page.getByRole("button", { name: "Back up now" }).isDisabled(), "no session: buttons are off");
    await startSession(page, KEY);
    await page.getByRole("button", { name: "Back up now" }).click();
    await page.getByText("That key is not an admin key").waitFor();
    await page.getByRole("button", { name: "Start admin session" }).first().waitFor(); // the refused session ended
    await page.getByText(`rusty-remind-me admin api-key '{"action":"issue","name":"dashboard-admin","scope":"admin"}'`).first().waitFor();
    await page.getByText(/admin route requires an admin key/).waitFor();
    if (errors.length) failures.push("flat key page errors: " + errors.join("; "));
    await ctx.close();
  }

  for (const theme of ["light", "dark"]) {
    for (const width of [1440, 390]) {
      const tag = `${theme}-${width}`;
      const { ctx, page, errors } = await withKey(browser, KEY, theme, width);
      await page.goto(BASE + "/#admin-server", { waitUntil: "networkidle" });
      await startSession(page, ADMIN_KEY);

      await page.getByRole("button", { name: "Back up now" }).click();
      await page.getByText(/^Backed up to .* kept, \d+ pruned\.$/).waitFor();
      await page.getByRole("button", { name: "Check transcript archives" }).click();
      await page.getByText(/Would remove|No archive retention limit/).waitFor();

      // A real prune asks first; Cancel leaves it unrun.
      await page.getByRole("button", { name: "Prune transcript archives" }).click();
      const confirm = page.getByRole("dialog", { name: "Prune transcript archives" });
      await confirm.getByText("cannot be undone").waitFor();
      await confirm.getByRole("button", { name: "Cancel" }).click();
      await confirm.waitFor({ state: "detached" });
      const scroll = await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
      if (scroll > 0) failures.push(`${tag} server page scrolls sideways by ${scroll}px`);
      if (SHOTS) await page.screenshot({ path: `${SHOTS}/${tag}-admin-server.png`, fullPage: true });

      // Issue a key: shown once, listed by name, then revoked after a confirm.
      const name = "pw-" + tag + "-" + Date.now();
      await page.goto(BASE + "/#admin-key", { waitUntil: "networkidle" });
      await page.getByRole("button", { name: "Issue a key" }).click();
      const form = page.getByRole("dialog", { name: "Issue an API key" });
      await form.getByLabel("Name").fill(name);
      await form.getByLabel("Read and write").check();
      await form.getByRole("button", { name: "Issue key" }).click();
      await form.waitFor({ state: "detached" });
      const issued = await page.evaluate(() => S.admin.issued && S.admin.issued.key);
      assert.ok(issued && issued.length > 20, "the issued key is shown");
      await page.getByText(issued).waitFor();
      await page.locator(".row.between", { hasText: name }).waitFor();
      if (SHOTS) await page.screenshot({ path: `${SHOTS}/${tag}-admin-key-issued.png`, fullPage: true });
      if ((await stored(page)).some(v => v.includes(ADMIN_KEY))) failures.push(`${tag} the admin key reached localStorage`);
      // Leaving Admin ends the session: the issued key and the admin key go.
      await page.goto(BASE + "/#today", { waitUntil: "networkidle" });
      await page.goto(BASE + "/#admin-key", { waitUntil: "networkidle" });
      await page.getByRole("button", { name: "Start admin session" }).first().waitFor();
      if (await page.getByText(issued).count()) failures.push(`${tag} the issued key outlived the admin session`);
      if (await page.evaluate(() => adminKey !== "")) failures.push(`${tag} the admin key outlived the admin session`);
      await startSession(page, ADMIN_KEY);
      await page.getByRole("button", { name: "Show keys and clients" }).click();
      const row = page.locator(".row.between", { hasText: name });
      await row.getByRole("button", { name: "Revoke" }).click();
      const revoke = page.getByRole("dialog", { name: "Revoke API key" });
      await revoke.getByRole("button", { name: "Revoke" }).click();
      await revoke.waitFor({ state: "detached" });
      await page.getByText("Revoked the key " + name + ".").waitFor();

      if (errors.length) failures.push(`${tag} page errors: ${errors.join("; ")}`);
      await ctx.close();
    }
  }

  await browser.close();
  if (failures.length) { console.error(failures.join("\n")); process.exit(1); }
  console.log("admin buttons: ok");
})().catch(e => { console.error(e); process.exit(1); });
