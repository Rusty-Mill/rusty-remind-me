// Dashboard: the fetch layer, the API key and the admin key.
//
// The one place that knows the keys exist, where they are kept and what a
// 401 means. Everything else calls `api(path, opts)` and gets parsed JSON, or
// the response itself with `raw: true` (a download that is not JSON). A 401
// opens the in-page key form (forms.js) and retries once with what is typed.
//
// The admin key (#1696) is apart: `admin: true` sends it instead, a 401 does
// not ask for the ordinary key, and it lives in this tab's memory only for
// one admin session. It is never written to storage, so a reload, a closed
// tab or leaving Admin ends the session.
"use strict";

const API = window.location.origin + "/api";
const API_KEY_STORAGE = "remind_me_api_key";
let apiKey = "";
try { apiKey = localStorage.getItem(API_KEY_STORAGE) || ""; } catch (_) { /* storage unavailable */ }

/** Keep a key for this and later visits. */
function setApiKey(key) {
  apiKey = key;
  try { localStorage.setItem(API_KEY_STORAGE, key); } catch (_) { /* storage unavailable */ }
}

let adminKey = "";
// Which admin session this is. Starting or ending one moves it on, so an
// admin reply that lands later sees it changed and leaves the state alone.
let adminSessionId = 0;

/** Start an admin session with `key`, held in memory only. */
function startAdminSession(key) {
  const k = String(key || "").trim();
  if (!k) return false;
  endAdminSession();
  adminKey = k;
  S.admin.notAdmin = false;
  return true;
}

/** End the admin session: drop the key and everything it showed, the
 * just-issued key first. */
function endAdminSession() {
  adminKey = "";
  adminSessionId++;
  Object.assign(S.admin, { issued: null, keys: null, clients: null, outcomes: {}, running: "" });
}

// One open key form at a time: requests that 401 while it is open wait on
// the same answer rather than stacking forms.
let keyAsked = null;
function askForKey() {
  if (!keyAsked) {
    keyAsked = new Promise(resolve => { S.keyAsk = { resolve }; renderModal(); }).finally(() => { keyAsked = null; });
  }
  return keyAsked;
}

async function api(path, opts = {}) {
  const url = path.startsWith("http") ? path : API + path;
  const { admin, ...init } = opts;
  // Read the key at each send: a retry after the key form uses the new one.
  const send = (key = admin ? adminKey : apiKey) => fetch(url, {
    ...init,
    headers: {
      "Content-Type": "application/json",
      ...(key ? { Authorization: "Bearer " + key } : {}),
      ...(opts.headers || {}),
    },
    body: opts.body ? JSON.stringify(opts.body) : undefined,
  });
  let res = await send();
  if (res.status === 401 && !admin && (await askForKey())) res = await send();
  return opts.raw ? res : res.json();
}
