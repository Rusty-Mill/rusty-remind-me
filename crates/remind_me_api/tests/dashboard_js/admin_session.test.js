// The admin session's key lifecycle (#1696), in isolation: the dashboard's
// logic, fetch layer and state (logic.js, api.js, panels.js, stores.js) run in a VM
// with a fake localStorage and fetch, without the DOM or a server.
// Run: node --test crates/remind_me_api/tests/dashboard_js/admin_session.test.js
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const DIR = path.join(__dirname, "../../src/dashboard");
const SOURCES = ["logic.js", "api.js", "panels.js", "stores.js"].map(f => fs.readFileSync(path.join(DIR, f), "utf8"));

/** A held reply: `release(status, body)` lets the fetch it answers finish. */
function deferred() {
  let release;
  const reply = new Promise(r => { release = (status, body) => r({ status, ok: status < 400, json: async () => body }); });
  return { reply, release };
}

/** A fresh dashboard with `stored` in localStorage. `reply(url, auth)`
 * answers each fetch (default: 200 {}); `sent` records each request's url
 * and Authorization header. */
function load(stored = {}, reply = () => ({ status: 200, ok: true, json: async () => ({}) })) {
  const store = new Map(Object.entries(stored));
  const sent = [];
  const ctx = vm.createContext({
    window: { location: { origin: "http://dash" }, addEventListener() {} },
    localStorage: { getItem: k => store.get(k) ?? null, setItem: (k, v) => store.set(k, String(v)) },
    fetch: async (url, init) => { const auth = init.headers.Authorization || ""; sent.push({ url, auth }); return reply(url, auth); },
    render: () => {},
    renderModal: () => {},
    console,
    URLSearchParams,
  });
  for (const src of SOURCES) vm.runInContext(src, ctx);
  return { ctx, store, sent, run: code => vm.runInContext(code, ctx) };
}

const flush = () => new Promise(r => setImmediate(r));

test("the ordinary key is read from and kept in storage, as before", async () => {
  const { store, sent, run } = load({ remind_me_api_key: "flat" });
  await run('api("/stats")');
  assert.equal(sent[0].auth, "Bearer flat");
  run('setApiKey("other")');
  assert.equal(store.get("remind_me_api_key"), "other");
});

test("a 401 retries once with the key typed into the key form, not the old one", async () => {
  const { ctx, sent, run } = load({ remind_me_api_key: "old" }, (url, auth) =>
    auth === "Bearer new" ? { status: 200, ok: true, json: async () => ({ fine: true }) } : { status: 401, ok: false, json: async () => ({}) });
  ctx.renderModal = () => { const S = run("S"); if (S.keyAsk) { run('setApiKey("new")'); const { resolve } = S.keyAsk; S.keyAsk = null; resolve(true); } };
  const body = await run('api("/stats")');
  assert.deepEqual(sent.map(s => s.auth), ["Bearer old", "Bearer new"]);
  assert.equal(body.fine, true);
});

test("an admin session sends its key on admin calls only, and never stores it", async () => {
  const { store, sent, run } = load({ remind_me_api_key: "flat" });
  assert.equal(run('startAdminSession("  admin-secret ")'), true);
  assert.equal(run("S.admin.notAdmin"), false);
  await run('adminCall("backup", {})');
  await run('api("/stats")');
  assert.deepEqual(sent.map(s => s.auth), ["Bearer admin-secret", "Bearer flat"]);
  assert.ok(![...store.values()].some(v => v.includes("admin-secret")), "the admin key reached storage");
  assert.equal(store.get("remind_me_api_key"), "flat");
});

test("a blank admin key starts no session", () => {
  const { run } = load();
  assert.equal(run('startAdminSession("   ")'), false);
  assert.equal(run("adminKey"), "");
});

test("ending the session drops the key and what it showed, the issued key first", async () => {
  const { sent, run } = load({ remind_me_api_key: "flat" });
  run('startAdminSession("admin-secret")');
  run('S.admin.issued = { name: "laptop", scope: "read", key: "rmk_plain" }; S.admin.keys = []; S.admin.outcomes.keys = { ok: "x" }');
  run("endAdminSession()");
  assert.equal(run("adminKey"), "");
  assert.equal(run("S.admin.issued"), null);
  assert.equal(run("S.admin.keys"), null);
  assert.equal(run("Object.keys(S.admin.outcomes).length"), 0);
  await assert.rejects(run('adminCall("backup", {})'), /Start an admin session first/);
  assert.equal(sent.length, 0, "no admin call goes out without a session");
});

test("a reload forgets the admin session: a fresh page has no admin key", () => {
  const first = load();
  first.run('startAdminSession("admin-secret")');
  const reloaded = load(Object.fromEntries(first.store));
  assert.equal(reloaded.run("adminKey"), "");
});

test("a refused admin key ends the session and does not open the ordinary key form", async () => {
  const { ctx, run } = load({ remind_me_api_key: "flat" }, () => ({ status: 403, ok: false, json: async () => ({ error: "needs an admin key" }) }));
  let asked = 0;
  ctx.renderModal = () => { asked++; };
  run('startAdminSession("flat")');
  await assert.rejects(run('adminCall("backup", {})'), /needs an admin key/);
  assert.equal(run("adminKey"), "");
  assert.equal(run("S.admin.notAdmin"), true);
  assert.equal(asked, 0);
});

test("an issued key that lands after the session ended is dropped, not shown", async () => {
  const held = deferred();
  const { run } = load({}, () => held.reply);
  run('startAdminSession("admin-secret")');
  const issuing = run('issueKey("laptop", "read")');
  await flush();
  run("endAdminSession()");
  held.release(200, { result: { name: "laptop", scope: "read", key: "rmk_plain" } });
  await assert.rejects(issuing, /admin session ended/);
  assert.equal(run("S.admin.issued"), null);
});

test("an issued key that lands after the session was replaced is dropped too", async () => {
  const held = deferred();
  const { run } = load({}, () => held.reply);
  run('startAdminSession("first")');
  const issuing = run('issueKey("laptop", "read")');
  await flush();
  run('startAdminSession("second")');
  held.release(200, { result: { name: "laptop", scope: "read", key: "rmk_plain" } });
  await assert.rejects(issuing, /admin session ended/);
  assert.equal(run("S.admin.issued"), null);
  assert.equal(run("adminKey"), "second");
});

test("an action's outcome and the key list from an ended session land nowhere", async () => {
  const held = deferred();
  const { run } = load({}, () => held.reply);
  run('startAdminSession("first")');
  const action = run('runAdminAction(ADMIN_ACTIONS[0])');
  const listing = run("loadKeysAndClients()");
  await flush();
  run('startAdminSession("second")');
  run('S.admin.running = "Back up now"'); // the new session's own run
  held.release(200, { result: { keys: [{ name: "old" }], clients: [], path: "/b", kept: 1, pruned: 0 } });
  await action; await listing;
  assert.equal(run("Object.keys(S.admin.outcomes).length"), 0);
  assert.equal(run("S.admin.keys"), null);
  assert.equal(run("S.admin.running"), "Back up now", "a stale reply does not clear the new session's run");
});

test("an action's outcome in a live session lands beside its button", async () => {
  const { run } = load({}, () => ({ status: 200, ok: true, json: async () => ({ result: { removed: 0, would_remove: 2, dry_run: true } }) }));
  run('startAdminSession("admin-secret")');
  const check = run('ADMIN_ACTIONS.find(a => a.verb === "archive-prune" && a.args.dry_run)');
  await run("runAdminAction")(check);
  assert.ok(run("S.admin.outcomes")[check.label].ok, "the outcome is shown");
  assert.equal(run("S.admin.running"), "");
});
