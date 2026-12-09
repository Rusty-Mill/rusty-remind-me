// Dashboard: the memory statistics panels (stats, vitality, trend), read on
// demand. Each panel is in flight, loaded or failed, on its own: a failed read
// keeps what was loaded before, shows as unavailable (not as loading), and is
// retried on the next visit or by Retry; one request per panel at a time.
// Reads S (S.mem), api and render at call time, so the file loads before
// stores.js and tests/dashboard_js/panels.test.js drives it with stubs.
"use strict";

const PANEL_PATHS = { stats: "/stats", vitality: "/vitality", trend: "/analytics/trend" };
const PANEL_KEYS = Object.keys(PANEL_PATHS);

/** The panel state S.mem carries: what has loaded, what last failed, and the
 * request in flight per panel. */
const newPanelState = () => ({ have: new Set(), failed: new Set(), inflight: new Map(), again: new Map() });

/** Read one panel, sharing the request already in flight for it. `fresh`
 * (after a write) never takes an older read's answer: with one in flight it
 * queues a single read for when that ends. A reply that is an error counts as
 * a failure; the previous data stays. */
function readPanel(key, fresh = false) {
  const m = S.mem, running = m.inflight.get(key);
  if (running && !fresh) return running;
  if (running) {
    if (!m.again.has(key)) {
      m.again.set(key, running.then(() => { m.again.delete(key); return readPanel(key, true); }));
    }
    return m.again.get(key);
  }
  const read = (async () => {
    try {
      const data = await api(PANEL_PATHS[key]);
      if (!data || data.error) throw new Error((data && data.error) || "no answer");
      m[key] = data; m.have.add(key); m.failed.delete(key);
    } catch (e) {
      console.error(PANEL_PATHS[key], e);
      m.failed.add(key);
    } finally { m.inflight.delete(key); }
    render();
  })();
  m.inflight.set(key, read);
  return read;
}

/** Re-read the panels named in `keys` (after a write). */
function loadMemoryPanels(keys = PANEL_KEYS) {
  return Promise.all(keys.map(k => readPanel(k, true)));
}

/** Read only the panels in `keys` that are not loaded: a view calls it on
 * every visit, so a failed read is retried and a loaded one is left alone. */
function ensurePanels(keys = PANEL_KEYS) {
  return Promise.all(keys.filter(k => !S.mem.have.has(k)).map(k => readPanel(k)));
}

/** "loaded", "failed" or "loading" for the panel `key`. */
function panelState(key) {
  const m = S.mem;
  return m.have.has(key) ? "loaded" : m.failed.has(key) && !m.inflight.has(key) ? "failed" : "loading";
}

if (typeof module !== "undefined") module.exports = { PANEL_KEYS, newPanelState, readPanel, loadMemoryPanels, ensurePanels, panelState };
