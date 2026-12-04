// Dashboard: the data layer -- one `use*Store` hook per API surface.
//
// Each owns its own loading/error state and exposes plain functions over
// `api()`. Components below never call `api()` directly, so which endpoint
// backs a view is answerable by reading one hook rather than grepping JSX.


// Issue #211: the serving build. It comes from /health rather than
// /api/stats deliberately -- /health is unauthenticated, so it still shows
// while the API key is wrong or missing, which is one of the situations where
// you most want to know which build you are talking to. A failure is silent:
// a missing version renders nothing rather than putting an error in the chrome.
function useServerVersion() {
  const [version, setVersion] = useState("");
  useEffect(() => {
    let cancelled = false;
    fetch(window.location.origin + "/health")
      .then(r => r.json())
      .then(d => { if (!cancelled && d && d.version) setVersion(d.version); })
      .catch(() => {});
    return () => { cancelled = true; };
  }, []);
  return { version };
}

function useMemoryStore() {
  const [memories, setMemories] = useState([]);
  const [stats, setStats] = useState({ total: 0, categories: {}, sources: {}, tags: {} });
  const [vitality, setVitality] = useState({ vitality_buckets: {}, active_count: 0, dormant_count: 0, vault_health_score: "0%", average_vitality: 0 });
  const [trend, setTrend] = useState({ snapshots: [] });
  const [loading, setLoading] = useState(true);

  const refresh = useCallback(async (params = {}) => {
    setLoading(true);
    try {
      const qs = new URLSearchParams();
      if (params.category) qs.set("category", params.category);
      if (params.tags && params.tags.length) qs.set("tags", params.tags.join(","));
      if (params.source) qs.set("source", params.source);
      qs.set("limit", "200");
      const data = await api("/memories?" + qs.toString());
      setMemories(data.memories || []);
    } catch (e) { console.error("refresh:", e); }
    try {
      const s = await api("/stats");
      setStats(s);
    } catch (e) { console.error("stats:", e); }
    try {
      const v = await api("/vitality");
      setVitality(v);
    } catch (e) { console.error("vitality:", e); }
    try {
      const t = await api("/analytics/trend");
      setTrend(t);
    } catch (e) { console.error("analytics trend:", e); }
    setLoading(false);
  }, []);

  const search = useCallback(async (query, category, tags) => {
    if (!query.trim()) { refresh({ category, tags }); return; }
    setLoading(true);
    try {
      const qs = new URLSearchParams({ q: query, limit: "200" });
      if (category) qs.set("category", category);
      if (tags && tags.length) qs.set("tags", tags.join(","));
      const data = await api("/memories/search?" + qs.toString());
      setMemories(data.memories || []);
    } catch (e) { console.error("search:", e); }
    setLoading(false);
  }, [refresh]);

  const add = useCallback(async (mem) => {
    await api("/memories", { method: "POST", body: mem });
    refresh();
  }, [refresh]);

  const update = useCallback(async (id, updates) => {
    await api("/memories/" + id, { method: "PUT", body: updates });
    refresh();
  }, [refresh]);

  const remove = useCallback(async (id) => {
    await api("/memories/" + id, { method: "DELETE" });
    refresh();
  }, [refresh]);

  useEffect(() => { refresh(); }, [refresh]);

  return { memories, stats, vitality, trend, loading, refresh, search, add, update, remove };
}

function useWikiStore() {
  const [pages, setPages] = useState([]);
  const [status, setStatus] = useState({ pages: 0, pending_compile: 0 });
  const [current, setCurrent] = useState(null);
  const [loading, setLoading] = useState(true);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      const data = await api("/wiki");
      setPages(data.pages || []);
    } catch (e) { console.error("wiki pages:", e); }
    try {
      const s = await api("/wiki/status");
      setStatus(s);
    } catch (e) { console.error("wiki status:", e); }
    setLoading(false);
  }, []);

  const openPage = useCallback(async (slug) => {
    setLoading(true);
    try {
      const data = await api("/wiki/" + encodeURIComponent(slug));
      setCurrent(data.error ? null : data);
    } catch (e) { console.error("wiki page:", e); setCurrent(null); }
    setLoading(false);
  }, []);

  const search = useCallback(async (query) => {
    try {
      const data = await api("/wiki/search?" + new URLSearchParams({ q: query, limit: "20" }));
      return data.results || [];
    } catch (e) { console.error("wiki search:", e); return []; }
  }, []);

  // Create or replace a page. The slug is derived from the title server-side,
  // so retitling writes a new page rather than renaming one -- core's own
  // behaviour for remind_me_wiki_write, surfaced here rather than papered over.
  const write = useCallback(async (title, content, logNote) => {
    const outcome = await api("/wiki", { method: "POST", body: { title, content, log_note: logNote || undefined } });
    if (!outcome.error) {
      await refresh();
      await openPage(outcome.slug);
    }
    return outcome;
  }, [refresh, openPage]);

  const remove = useCallback(async (slug) => {
    const result = await api("/wiki/" + encodeURIComponent(slug), { method: "DELETE" });
    if (!result.error) { setCurrent(null); await refresh(); }
    return result;
  }, [refresh]);

  // Phase one with no arguments, phase two with mark_integrated -- the same
  // two-call shape remind_me_wiki_compile has, kept rather than smoothed over,
  // because the gap between them is where the pages actually get written.
  // Phase two passes the brief's `through`, so it marks exactly the sources
  // that brief showed, whatever changed in the meantime.
  const compile = useCallback(async (markIntegrated, through) => {
    const outcome = await api("/wiki/compile", { method: "POST", body: markIntegrated ? { mark_integrated: true, through } : {} });
    if (markIntegrated && !outcome.error) await refresh();
    return outcome;
  }, [refresh]);

  const readSchema = useCallback(async () => {
    const data = await api("/wiki/schema");
    return data.error ? "" : (data.schema || "");
  }, []);

  // Pages and the pending count are written from Claude sessions too, so the
  // list re-reads when the tab regains focus rather than only on load.
  useEffect(() => {
    refresh();
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [refresh]);

  return { pages, status, current, setCurrent, loading, refresh, openPage, search, write, remove, compile, readSchema };
}

function useEntityStore() {
  const [entities, setEntities] = useState([]);
  const [total, setTotal] = useState(0);
  const [current, setCurrent] = useState(null); // {entity, facts, memories, total_linked_memories}
  const [related, setRelated] = useState([]); // 1-hop traversal entities, self excluded
  const [loading, setLoading] = useState(true);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      const data = await api("/entities?limit=100");
      setEntities(data.entities || []);
      setTotal(data.total || 0);
    } catch (e) { console.error("entities:", e); }
    setLoading(false);
  }, []);

  const openEntity = useCallback(async (name) => {
    setLoading(true);
    try {
      const profile = await api("/entity?" + new URLSearchParams({ name }));
      if (profile.error) { setCurrent(null); setRelated([]); setLoading(false); return; }
      setCurrent(profile);
      try {
        const trav = await api("/entity/traverse?" + new URLSearchParams({ name, hops: "1" }));
        setRelated(trav.error ? [] : (trav.entities || []).filter(e => e.id !== profile.entity.id));
      } catch (e) { console.error("entity traverse:", e); setRelated([]); }
    } catch (e) { console.error("entity:", e); setCurrent(null); setRelated([]); }
    setLoading(false);
  }, []);

  useEffect(() => { refresh(); }, [refresh]);

  return { entities, total, current, setCurrent, related, loading, refresh, openEntity };
}

// Reminders — the dashboard half of remind_me_set_reminder /
// remind_me_list_reminders. Both go through GET/POST /api/reminders, which
// call the same core functions the MCP tools do, so a reminder set here and
// one set by Claude are the same row validated the same way.
//
// `when` lives in the store rather than in the view because the badge in the
// header needs the overdue count no matter which window is on screen: an
// overdue reminder is one nothing was running to deliver, and it should be
// visible from any view rather than only from the one filtered to it.
function useReminderStore() {
  const [reminders, setReminders] = useState([]);
  const [when, setWhen] = useState("upcoming");
  const [overdueCount, setOverdueCount] = useState(0);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState(null);

  const refresh = useCallback(async (window_) => {
    setLoading(true);
    try {
      const data = await api("/reminders?when=" + encodeURIComponent(window_) + "&limit=100");
      if (data.error) { setError(data.error); } else { setError(null); setReminders(data.memories || []); }
    } catch (e) { setError("Could not load reminders: " + e.message); }
    try {
      const overdue = await api("/reminders?when=overdue&limit=100");
      setOverdueCount((overdue.memories || []).length);
    } catch (e) { /* the badge is not worth an error banner of its own */ }
    setLoading(false);
  }, []);

  useEffect(() => { refresh(when); }, [when, refresh]);

  // Returns the raw SetReminderOutcome so a caller can tell "rejected because
  // the timestamp is in the past" from "no such memory" — the reason is the
  // useful part, and collapsing both to a boolean would throw it away.
  const set = useCallback(async (memoryId, remindAt) => {
    const outcome = await api("/reminders", { method: "POST", body: { memory_id: memoryId, remind_at: remindAt || null } });
    if (outcome.outcome === "set" || outcome.outcome === "cleared") await refresh(when);
    return outcome;
  }, [refresh, when]);

  return { reminders, when, setWhen, overdueCount, loading, error, refresh, set };
}

// Saved searches — remind_me_save_search / list / run / delete over
// GET/POST /api/saved-searches and /api/saved-searches/{name}[/run].
function useSavedSearchStore() {
  const [searches, setSearches] = useState([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState(null);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      const data = await api("/saved-searches");
      if (data.error) { setError(data.error); } else { setError(null); setSearches(data.saved_searches || []); }
    } catch (e) { setError("Could not load saved searches: " + e.message); }
    setLoading(false);
  }, []);

  const save = useCallback(async (input) => {
    const saved = await api("/saved-searches", { method: "POST", body: input });
    if (!saved.error) await refresh();
    return saved;
  }, [refresh]);

  const run = useCallback(async (name) => api("/saved-searches/" + encodeURIComponent(name) + "/run"), []);

  const remove = useCallback(async (name) => {
    const result = await api("/saved-searches/" + encodeURIComponent(name), { method: "DELETE" });
    if (!result.error) await refresh();
    return result;
  }, [refresh]);

  useEffect(() => { refresh(); }, [refresh]);

  return { searches, loading, error, refresh, save, run, remove };
}

// remind_me_digest and remind_me_server_status. Unlike every other store
// here, this one does *not* load on mount: a digest builds a vitality report
// and a sync status on every call, and paying for that on a page load nobody
// asked it of is the wrong default for a panel most visits never open. It
// runs when the Stats view asks it to.
function useOpsStore() {
  const [digest, setDigest] = useState(null);
  const [status, setStatus] = useState(null);
  const [running, setRunning] = useState(false);
  const [error, setError] = useState(null);

  // No window parameter: the digest's own default is the one the MCP tool and
  // the scheduled digest use, and a dashboard that could disagree with them
  // about "recent" would make the same vault report two different answers.
  const run = useCallback(async () => {
    setRunning(true); setError(null);
    try {
      const d = await api("/digest");
      if (d.error) setError(d.error); else setDigest(d);
      const s = await api("/status");
      if (!s.error) setStatus(s);
    } catch (e) { setError("Could not run the digest: " + e.message); }
    setRunning(false);
  }, []);

  return { digest, status, running, error, run };
}

// Projects — the dashboard half of remind_me_project (ADR-0027). Both go
// through /api/projects, which calls the same `project_tool::call` the MCP
// tool does, so what Nano sees here and what Claude is told cannot differ.
//
// Proposals are suggestions computed from captured session context. They are
// kept in the store beside the projects because the Pending lane is the point
// of the view: nothing changes a project's stage until someone answers one.
// Every claim a confirm writes: the proposal's own, then the stage and
// status bundled with it when the project does not exist yet. The pending
// lane shows all of them, so a confirm never declares more than it showed.
function proposalClaims(p) {
  const claims = [[p.predicate, p.value]];
  if (p.with_stage) claims.push(["stage", p.with_stage]);
  if (p.with_status) claims.push(["status", p.with_status]);
  return claims;
}

function useProjectStore() {
  const [byStage, setByStage] = useState({});
  const [count, setCount] = useState(0);
  const [invalid, setInvalid] = useState([]);
  const [proposals, setProposals] = useState([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState(null);

  const refresh = useCallback(async () => {
    setLoading(true); setError(null);
    try {
      const listed = await api("/projects");
      if (listed.error) { setError(listed.error); }
      else {
        setByStage(listed.by_stage || {});
        setCount(listed.count || 0);
        setInvalid(listed.invalid || []);
      }
      const open = await api("/projects?action=proposals");
      setProposals(open.error ? [] : (open.proposals || []));
    } catch (e) { setError("Could not load projects: " + e.message); }
    setLoading(false);
  }, []);

  // One call for both answers: a confirm and a reject differ only by action,
  // and both must be followed by a refresh or the lane would still show a
  // proposal that no longer exists.
  const answer = useCallback(async (action, key) => {
    setError(null);
    try {
      const result = await api("/projects", { method: "POST", body: { action, key } });
      if (result.error) { setError(result.error); return false; }
      await refresh();
      return true;
    } catch (e) { setError("Could not " + action + " the proposal: " + e.message); return false; }
  }, [refresh]);

  useEffect(() => { refresh(); }, [refresh]);

  return { byStage, count, invalid, proposals, loading, error, refresh, answer };
}

// Dialogs (#1651, D214, D215) -- read-only browse over GET /api/dialogs and
// the reader over GET /api/dialogs/{capture_id}. Nothing here writes (D13).
function useDialogStore() {
  const PAGE = 50;
  const [since, setSince] = useState("");
  const [until, setUntil] = useState("");
  const [offset, setOffset] = useState(0);
  const [page, setPage] = useState({ items: [], has_more: false, total: null });
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState(null);
  const [reading, setReading] = useState(null); // {capture_id, title, parts, summary}
  const [readError, setReadError] = useState(null);
  // Only the latest listing request may set state: an older one that lands
  // late would show another range or page under the current controls.
  const latest = useRef(0);

  const refresh = useCallback(async () => {
    const ticket = ++latest.current;
    setLoading(true);
    const qs = new URLSearchParams({ limit: String(PAGE), offset: String(offset) });
    // Days are sent as instants at the browser's local midnight: a bare date
    // would read as a whole-day span, and a From alone would then end with
    // its own day. To includes its day, so it sends the next midnight.
    const midnight = (day, plusDays) => { const d = new Date(day + "T00:00"); d.setDate(d.getDate() + plusDays); return d.toISOString(); };
    if (since) qs.set("since", midnight(since, 0));
    if (until) qs.set("until", midnight(until, 1));
    try {
      const data = await api("/dialogs?" + qs.toString());
      if (ticket !== latest.current) return;
      if (data.error) { setError(data.error); setPage({ items: [], has_more: false, total: null }); }
      else { setError(null); setPage(data); }
    } catch (e) { if (ticket !== latest.current) return; setError("Could not load dialogs: " + e.message); }
    setLoading(false);
  }, [since, until, offset]);

  useEffect(() => { refresh(); }, [refresh]);

  // A new window starts from the first page.
  const setWindow = useCallback((s, u) => { setSince(s); setUntil(u); setOffset(0); }, []);

  // The same for the reader: only the latest open may fill it, and closing
  // it voids any open still in flight.
  const reader = useRef(0);
  const open = useCallback(async (captureId) => {
    const ticket = ++reader.current;
    setReading(null); setReadError(null);
    try {
      const data = await api("/dialogs/" + encodeURIComponent(captureId));
      if (ticket !== reader.current) return;
      if (data.error) setReadError(data.error === "Not found" ? "No visible dialog for capture " + captureId : data.error);
      else setReading(data);
    } catch (e) { if (ticket === reader.current) setReadError("Could not load the dialog: " + e.message); }
  }, []);
  const close = useCallback(() => { reader.current++; setReading(null); setReadError(null); }, []);

  return { since, until, setWindow, offset, setOffset, pageSize: PAGE, page, loading, error, refresh, reading, readError, open, close };
}
