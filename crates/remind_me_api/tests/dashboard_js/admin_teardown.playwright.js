// Browser regression for the admin session at page teardown (#1696): a page
// put away (pagehide, as for the back-forward cache) must not keep the admin
// key or a just-issued key, in JavaScript state or in the rendered page, and
// a restored page shows the signed-out Admin.
//
// Fake values only: the session and the issued key are set in the page, so
// no admin call is made and no real key exists. Each run uses its own
// disposable browser context. Needs a running server with an API key:
//   REMIND_ME_API_KEY=k rusty-remind-me api 8123 &
//   BASE=http://127.0.0.1:8123 KEY=k node crates/remind_me_api/tests/dashboard_js/admin_teardown.playwright.js
"use strict";
const { chromium } = require("playwright");
const assert = require("node:assert/strict");

const BASE = process.env.BASE || "http://127.0.0.1:8123";
const KEY = process.env.KEY || "";
const FAKE_ADMIN = "fake-admin-key-0000-not-real";
const FAKE_ISSUED = "fake-issued-value-0000-not-real";
const FAKE_TYPED = "fake-typed-admin-key-0000";

/** Fake an admin session showing a just-issued key, then wait for it. */
async function fakeSession(page) {
  await page.evaluate(([admin, issued]) => {
    startAdminSession(admin);
    S.admin.issued = { name: "fake", scope: "read", key: issued };
    render();
  }, [FAKE_ADMIN, FAKE_ISSUED]);
  await page.getByText(FAKE_ISSUED).waitFor();
  await page.getByRole("button", { name: "End admin session" }).first().waitFor();
}

(async () => {
  const browser = await chromium.launch();
  const failures = [];
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  await ctx.addInitScript(k => { try { localStorage.setItem("remind_me_api_key", k); } catch (_) { /* about:blank has no storage */ } }, KEY);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", e => errors.push(e.message));
  await page.goto(BASE + "/#admin-key", { waitUntil: "networkidle" });

  // 1. pagehide clears state and the rendered page in the same task, before
  //    any frame: what the back-forward cache would keep.
  await fakeSession(page);
  const afterHide = await page.evaluate(([typed]) => {
    openModal({ kind: "adminKey", value: typed });
    window.dispatchEvent(new PageTransitionEvent("pagehide", { persisted: true }));
    const html = document.body.innerHTML;
    return {
      key: adminKey, issued: S.admin.issued, modal: S.modal && S.modal.kind, html,
      signedOut: [...document.querySelectorAll("button")].some(b => b.textContent.includes("Start admin session")),
    };
  }, [FAKE_TYPED]);
  if (afterHide.key !== "") failures.push("pagehide left the admin key in memory");
  if (afterHide.issued !== null) failures.push("pagehide left the issued key in state");
  if (afterHide.modal) failures.push("pagehide left the admin key form open: " + afterHide.modal);
  for (const v of [FAKE_ADMIN, FAKE_ISSUED, FAKE_TYPED]) if (afterHide.html.includes(v)) failures.push("pagehide left a fake value rendered: " + v);
  if (!afterHide.signedOut) failures.push("pagehide did not render the signed-out Admin");

  // 2. A restored page (pageshow, persisted) shows the signed-out Admin.
  await page.evaluate(() => window.dispatchEvent(new PageTransitionEvent("pageshow", { persisted: true })));
  await page.getByRole("button", { name: "Start admin session" }).first().waitFor();

  // 3. Away and back through history, whether or not the browser kept the
  //    page in its cache: the issued value is not on the page.
  await fakeSession(page);
  await page.goto("about:blank");
  await page.goBack({ waitUntil: "networkidle" });
  await page.getByRole("button", { name: "Start admin session" }).first().waitFor();
  if ((await page.content()).includes(FAKE_ISSUED)) failures.push("back navigation showed the issued value again");
  if (await page.evaluate(() => adminKey !== "")) failures.push("back navigation restored the admin key");

  if (errors.length) failures.push("page errors: " + errors.join("; "));
  await ctx.close();
  await browser.close();
  if (failures.length) { console.error(failures.join("\n")); process.exit(1); }
  console.log("admin teardown: ok");
})().catch(e => { console.error(e); process.exit(1); });
