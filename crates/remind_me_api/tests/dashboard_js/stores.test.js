// Unit tests for the dashboard's loaders (src/dashboard/stores.js), which is a
// browser script: it runs here in a context with the globals it needs stubbed.
// Run: node --test crates/remind_me_api/tests/dashboard_js/stores.test.js
"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");

const SOURCE = fs.readFileSync(path.join(__dirname, "../../src/dashboard/stores.js"), "utf8");

function load(api) {
  const context = vm.createContext({
    api, console, setTimeout: () => 0, clearTimeout: () => {}, render: () => {},
    DEFAULT_VIEW: "memories", AUTO_POLL_MS: 1, newPanelState: () => ({}),
    isRunStatus: s => typeof s.running === "boolean",
  });
  vm.runInContext(SOURCE, context);
  return code => vm.runInContext(code, context);
}

test("a poll a start has superseded does not overwrite the compile log", async () => {
  let answer;
  const held = new Promise(resolve => { answer = resolve; });
  const run = load(async p => (p === "/wiki/compile/log" ? held : { running: false }));
  const poll = run("loadCompileRun()");

  run('compileEpoch++; S.wiki.log = ["newer"]');
  answer({ entries: ["older"] });
  await poll;

  assert.equal(run("S.wiki.log.join()"), "newer");
});

test("a poll commits the log it read", async () => {
  const run = load(async p => (p === "/wiki/compile/log" ? { entries: ["a"] } : { running: false }));
  await run("loadCompileRun()");
  assert.equal(run("S.wiki.log.join()"), "a");
});
