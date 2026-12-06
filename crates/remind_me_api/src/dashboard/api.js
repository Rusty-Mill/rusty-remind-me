// Dashboard: the fetch layer and the API key.
//
// The one place that knows the key exists, where it is kept and what a 401
// means. Everything else calls `api(path, opts)` and gets parsed JSON, or the
// response itself with `raw: true` (a download that is not JSON). A 401
// opens the in-page key form (forms.js) and retries once with what is typed.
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
  const send = () => fetch(url, {
    ...opts,
    headers: {
      "Content-Type": "application/json",
      ...(apiKey ? { Authorization: "Bearer " + apiKey } : {}),
      ...(opts.headers || {}),
    },
    body: opts.body ? JSON.stringify(opts.body) : undefined,
  });
  let res = await send();
  if (res.status === 401 && (await askForKey())) res = await send();
  return opts.raw ? res : res.json();
}
