# REST API and dashboard

## REST API Endpoints

Start the API with `rusty-remind-me api [port]`. This summary covers common endpoints. Check the [route table and calendar feed](../../crates/remind_me_api/src/routes.rs) and [special handlers](../../crates/remind_me_api/src/lib.rs) for compilation and distillation.

| Method | Endpoint | Description |
| ------ | -------- | ----------- |
| `GET` | `/health` | Server health check — `{"status": "ok", "version": "0.5.0", "commit": "9a3b5c766"}` (`commit` is `unknown` for a build outside a git checkout). The remote connector's `/health` returns `status` and `commit` |
| `GET` | `/api/stats` | Dashboard-level memory statistics |
| `GET` | `/api/candidates` | Held-back decision and question candidates from the daily run, stated before inferred (`?project=` narrows). Needs a credential of scope `read-write` or `admin` (401 with no key configured, 403 for a `read` key). Read-only: keep and drop are the `candidates` CLI |
| `GET` | `/api/memories` | List memories |
| `POST` | `/api/memories` | Store a new memory (`MemoryAddInput` JSON body). Optional `project` (blank is unset) and `memory_type` work as on `remind_me_add`; an invalid kind, or a `decision` without `metadata.rationale`, is a 400 |
| `GET` | `/api/memories/{memory_id}` | Fetch one memory by ID, with its `version` |
| `PUT`, `PATCH` | `/api/memories/{memory_id}` | Update a memory; optional `if_version` (see below) |
| `DELETE` | `/api/memories/{memory_id}` | Delete a memory |
| `GET` | `/api/memories/search?q=...&limit=...` | Search memories — query params, not a POST body. Filters: `category`, `tags`, `project`, `written_by`, `memory_type`, `since`/`until`; a blank `q` with a filter lists newest first |
| `POST` | `/api/memories/bulk/delete`, `/bulk/tag`, `/bulk/reclassify` | Bulk operations over a set of memory IDs |
| `GET` | `/api/vitality` | Vitality report |
| `GET` | `/api/versions` | Version history |
| `GET` | `/api/analytics/trend` | Analytics trend data |
| `POST` | `/api/import` | Import memories |
| `GET` | `/api/export` | Export memories |
| `GET` | `/api/entity`, `/api/entities`, `/api/entity/traverse` | Knowledge-graph entity endpoints |
| `GET` | `/api/topics?parent=...` | One zoom step of the topic tree: the topics under `parent` (top level by default) with member counts |
| `GET` | `/api/topics/members?topic=...&below=...&limit=...&offset=...` | A topic's memories, newest first; `below=true` adds its subtopics. `limit` at most 200. Filters: `project`, `category`, `source`, `since`, `until`. 404 for an unknown topic |
| `GET` | `/api/graph?kind=root\|topic\|entity\|memory&id=...&depth=...&cap=...` | The Explore view's graph around one focus node: `{focus, depth, cap, nodes, edges, truncated}`. `depth` 1-2, `cap` 1-500 nodes (default 100), both clamped; memory nodes take the same filters as members. 404 for an unknown focus |
| `POST` | `/api/admin/{verb}` | Runs an MCP admin tool: `backup`, `reindex`, `archive-prune` (dry run unless `dry_run: false`), `api-key`, `revoke-clients`. Body is the tool's arguments; answers `{verb, ok, result}`. Admin-scoped key only (issued on the host with `rusty-remind-me admin api-key`); 403 for any other key |
| `GET` | `/api/wiki`, `/api/wiki/search`, `/api/wiki/load`, `/api/wiki/status`, `/api/wiki/{slug}` | Markdown wiki endpoints |
| `POST` | `/api/wiki` | Create or replace a page — `{"title": ..., "content": ..., "log_note": ..., "if_version": ...}` (`remind_me_wiki_write`) |
| `DELETE` | `/api/wiki/{slug}` | Delete a page and its index rows (`remind_me_wiki_delete`) |
| `POST` | `/api/wiki/compile` | Compile brief; `{"mark_integrated": true, "through": <brief's through>}` advances the watermark (`remind_me_wiki_compile`) |
| `GET` | `/api/wiki/compile/log` | The latest automatic compile steps, from the wiki's log |
| `POST` | `/api/wiki/compile/since` | Start, drop or count the recent lane — `{"since": "YYYY-MM-DD"\|"none", "dry_run": bool}` |
| `GET` | `/api/wiki/schema` | The maintainer schema the compile brief embeds |
| `GET` | `/api/reminders?when=upcoming\|overdue\|all&limit=...` | Memories with a reminder set, soonest first (`remind_me_list_reminders`) |
| `POST` | `/api/reminders` | Set or clear a reminder — `{"memory_id": ..., "remind_at": ISO-8601 or null}` (`remind_me_set_reminder`) |
| `GET` | `/api/digest?since_days=...` | Recent memories, vitality, reminders and decisions due for review (`remind_me_digest`) |
| `GET` | `/api/brief?project=...&since=...&token_budget=...` | One project's state, open items and recent activity; 404 with `suggestions` for an unknown name (`remind_me_brief`) |
| `GET` | `/api/status` | Build, database, schema currency, backups and subsystem state (`remind_me_server_status`) |
| `GET` | `/api/saved-searches` | List saved searches (`remind_me_list_saved_searches`) |
| `POST` | `/api/saved-searches` | Create or update one by name (`remind_me_save_search`); also keeps `entity`, `project`, `written_by`, `memory_type`, `since`/`until` |
| `GET` | `/api/saved-searches/{name}/run` | Re-run a saved search's stored query and filters (`remind_me_run_saved_search`) |
| `DELETE` | `/api/saved-searches/{name}` | Delete one, with its watch-tracking rows (`remind_me_delete_saved_search`) |
| `GET` | `/metrics`, `/manifest.json`, `/` | Metrics, PWA manifest, and the dashboard itself |

**Version checks (#1487).** A memory, a wiki page (`GET /api/wiki/{slug}`)
and a project (`action=get`) are read with a `version`. Pass it back as
`if_version` on the memory update, the wiki write (where `"absent"` means
"create only") or a project `set`/`revert`: if the target changed since, the
answer is 409 with `{"error": {"code": "version_conflict", ...},
"current_version": ...}` and nothing is written. The MCP tools take the same
field and return the same body. Without `if_version`, the last write wins.

Each of the reminder, digest, status, saved-search and wiki routes calls the
same `remind_me_core` function its MCP tool does, so a reminder set from the
dashboard and one set by Claude are the same row, validated the same way. The
dashboard drives all of them: a clock button on every memory card, a
**Reminders** view with the upcoming/overdue/all windows, a **Searches** view
that runs and deletes saved searches, and a digest/server-status panel at the
bottom of **Stats**.

### Editing the wiki

The wiki is LLM-curated — Claude synthesises pages from your raw memories — but
you own the vault, so the mechanical operations are yours: the **Wiki** view
can write a page by hand, edit or delete an existing one, and drive a compile
pass. `index.md`, `log.md` and `schema.md` are generated and refused as page
titles; every other title is slugified to `[a-z0-9-]+` before it becomes a
filename, so a page can only ever land inside the wiki directory.

Compiling stays two-phase, because the synthesis in the middle is a judgment
call this server cannot make. `POST /api/wiki/compile` returns a **brief** — the
raw memories since the last watermark, the current page index, and the
maintainer schema — and advances nothing, so it is safe to call repeatedly. The
dashboard shows that brief and offers it for copying into a Claude session
(which then writes the pages with `remind_me_wiki_write`); once the pages
exist, `{"mark_integrated": true, "through": "<the brief's through>"}` moves
the watermark past exactly that batch. Without `through` the batch is
recomputed, so an edit made in between can change which sources it covers. Marking
integrated is not reversible from the UI: those memories will not appear in a
future brief whether they were written up or not.
