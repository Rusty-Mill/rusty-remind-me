// The admin session's key lifecycle (#1696), in isolation: api.js runs in a
// VM with a fake localStorage and fetch, nothing else of the dashboard.
// Run: node --test crates/remind_me_api/tests/dashboard_js/admin_session.test.js
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const SOURCE = fs.readFileSync(path.join(__dirname, "../../src/dashboard/api.js"), "utf8");

/** A fresh api.js with `stored` in localStorage. Returns the VM's globals,
 * what storage holds, and each request's Authorization header. */
function load(stored = {}) {
  const store = new Map(Object.entries(stored));
  const sent = [];
  const ctx = vm.createContext({
    window: { location: { origin: "http://dash" } },
    localStorage: { getItem: k => store.get(k) ?? null, setItem: (k, v) => store.set(k, String(v)) },
    fetch: async (url, init) => { sent.push({ url, auth: init.headers.Authorization || "" }); return { status: 200, ok: true, json: async () => ({}) }; },
    S: { admin: { issued: { name: "laptop", scope: "read", key: "rmk_plain" }, keys: [{ name: "laptop" }], clients: [], outcomes: { keys: { ok: "x" } }, running: "", notAdmin: true } },
    renderModal: () => {},
  });
  vm.runInContext(SOURCE, ctx);
  return { ctx, store, sent, run: code => vm.runInContext(code, ctx) };
}

test("the ordinary key is read from and kept in storage, as before", async () => {
  const { store, sent, run } = load({ remind_me_api_key: "flat" });
  await run('api("/stats")');
  assert.equal(sent[0].auth, "Bearer flat");
  run('setApiKey("other")');
  assert.equal(store.get("remind_me_api_key"), "other");
});

test("an admin session sends its key on admin calls only, and never stores it", async () => {
  const { store, sent, run } = load({ remind_me_api_key: "flat" });
  assert.equal(run('startAdminSession("  admin-secret ")'), true);
  assert.equal(run("S.admin.notAdmin"), false);
  await run('api("/admin/backup", { method: "POST", body: {}, admin: true })');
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
  run("endAdminSession()");
  assert.equal(run("adminKey"), "");
  const a = run("S.admin");
  assert.equal(a.issued, null);
  assert.equal(a.keys, null);
  assert.equal(a.clients, null);
  assert.deepEqual({ ...a.outcomes }, {});
  await run('api("/admin/backup", { method: "POST", body: {}, admin: true })');
  assert.equal(sent[0].auth, "", "an admin call after the session ends sends no key at all");
});

test("a reload forgets the admin session: a fresh page has no admin key", () => {
  const first = load();
  first.run('startAdminSession("admin-secret")');
  const reloaded = load(Object.fromEntries(first.store));
  assert.equal(reloaded.run("adminKey"), "");
});

test("an admin call that is refused with 401 does not open the ordinary key form", async () => {
  const { ctx, run } = load({ remind_me_api_key: "flat" });
  let asked = 0;
  ctx.renderModal = () => { asked++; };
  ctx.fetch = async () => ({ status: 401, ok: false, json: async () => ({}) });
  run('startAdminSession("wrong")');
  const res = await run('api("/admin/backup", { method: "POST", body: {}, admin: true, raw: true })');
  assert.equal(res.status, 401);
  assert.equal(asked, 0);
});
