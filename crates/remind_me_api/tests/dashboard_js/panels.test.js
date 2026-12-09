// Unit tests for the statistics panels' loading (src/dashboard/panels.js).
// Run: node --test crates/remind_me_api/tests/dashboard_js/panels.test.js
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");

/** Fresh globals per test: S.mem, a scripted api and a render counter. */
function setup(script) {
  const P = require("../../src/dashboard/panels.js");
  const calls = [];
  globalThis.S = { mem: { stats: { total: 0 }, vitality: {}, trend: { snapshots: [] }, ...P.newPanelState() } };
  globalThis.render = () => {};
  globalThis.api = path => { calls.push(path); return script(path, calls.filter(c => c === path).length); };
  const quiet = console.error; console.error = () => {};
  return { P, calls, done: () => { console.error = quiet; } };
}

test("a first failure shows unavailable, then the next visit retries and loads", async () => {
  const { P, calls, done } = setup(async (path, n) => { if (n === 1) throw new Error("offline"); return { total: 7 }; });
  try {
    assert.equal(P.panelState("stats"), "loading", "before any read");
    await P.ensurePanels(["stats"]);
    assert.equal(P.panelState("stats"), "failed", "a rejected read is unavailable, not loading forever");
    assert.equal(S.mem.stats.total, 0, "nothing loaded");
    await P.ensurePanels(["stats"]); // the second visit
    assert.equal(P.panelState("stats"), "loaded");
    assert.equal(S.mem.stats.total, 7);
    assert.deepEqual(calls, ["/stats", "/stats"], "exactly one retry");
    await P.ensurePanels(["stats"]);
    assert.equal(calls.length, 2, "a loaded panel is not read again");
  } finally { done(); }
});

test("an error body is a failure and keeps what was loaded before", async () => {
  const { P, done } = setup(async (path, n) => (n === 1 ? { total: 5 } : { error: "locked" }));
  try {
    await P.loadMemoryPanels(["stats"]);
    assert.equal(S.mem.stats.total, 5);
    await P.loadMemoryPanels(["stats"]); // a refresh after a write fails
    assert.equal(S.mem.stats.total, 5, "successful data is retained");
    assert.equal(P.panelState("stats"), "loaded", "still shows the loaded data");
    assert.ok(S.mem.failed.has("stats"));
  } finally { done(); }
});

test("one panel's failure leaves the others loaded; requests in flight are shared", async () => {
  let release;
  const gate = new Promise(r => { release = r; });
  const { P, calls, done } = setup(async path => { if (path === "/vitality") throw new Error("x"); await gate; return { ok: path }; });
  try {
    const a = P.ensurePanels(), b = P.ensurePanels();
    release();
    await Promise.all([a, b]);
    assert.deepEqual(calls.slice().sort(), ["/analytics/trend", "/stats", "/vitality"], "one request per panel");
    assert.deepEqual(P.PANEL_KEYS.map(P.panelState), ["loaded", "failed", "loaded"]);
  } finally { done(); }
});

test("a refresh after a write waits for the read in flight, then reads again once", async () => {
  const gates = [];
  const { P, calls, done } = setup(path => new Promise(resolve => gates.push(() => resolve({ total: gates.length }))));
  try {
    const initial = P.ensurePanels(["stats"]);          // starts before the write
    const a = P.loadMemoryPanels(["stats"]), b = P.loadMemoryPanels(["stats"]); // two writes meanwhile
    assert.equal(calls.length, 1, "no second request while the first is in flight");
    gates[0]();                                          // the pre-write answer lands
    await initial;
    await new Promise(r => setImmediate(r));
    assert.equal(calls.length, 2, "one queued refresh starts after it, not two");
    gates[1]();
    await Promise.all([a, b]);
    assert.equal(S.mem.stats.total, 2, "the post-write answer is the one kept");
    assert.equal(P.panelState("stats"), "loaded");
  } finally { done(); }
});
