# Command line

## Command Line Interface (CLI)

The compiled binary `rusty-remind-me` provides subcommands for interactive management, MCP stdio protocol hosting, and REST API daemon mode:

### 1. Stdio MCP Server (Default)
Starts the stdio JSON-RPC MCP server for integration with MCP clients (Claude Desktop, Antigravity, Cursor, etc.):
```bash
rusty-remind-me server
# OR simply run without arguments:
rusty-remind-me
```

### 2. Auto-Configuration
Configures all installed MCP client applications:
```bash
rusty-remind-me configure
```

`configure` also accepts `--node-id ID` (see [Identity & Remote
Connector](../guides/remote.md)), `--db-path PATH`, and
`--default-format json|markdown`.

### 3. REST API Server Daemon
Starts the async HTTP REST server listening on the specified port (default: 8080):
```bash
rusty-remind-me api 8080
```

### 4. Remote MCP Connector
Serves the MCP server over Streamable HTTP for network-reachable clients
(e.g. `claude.ai`'s custom connector), instead of stdio:
```bash
REMIND_ME_REMOTE_MCP=1 rusty-remind-me remote
```
Off by default; binds `127.0.0.1:8768` unless `REMIND_ME_REMOTE_HOST` /
`REMIND_ME_REMOTE_PORT` are set. See [Identity & Remote
Connector](../guides/remote.md) for the full
environment variable reference.

### 5. Adding Memories
Stores a new memory note, fact, or preference, indexed for full-text search as it lands:
```bash
rusty-remind-me add "User prefers dark mode and Rust for low-level server development"
rusty-remind-me add "Deploy runbook lives in the ops wiki" --category engineering --tags ops,runbook
```

`--category` defaults to `general`; `--tags` is comma-separated and drops blanks. Use `--` before content that starts with dashes.

### 6. Searching Memories
Executes a BM25 keyword search with RRF rank fusion and ACT-R vitality scoring:
```bash
rusty-remind-me search "dark mode Rust"
rusty-remind-me search "dark mode Rust" --limit 5 --json
```

Output is Markdown by default — the same rendering `list` uses — with `--json` returning the full results including scores.

### 7. Fetching Memory by ID
Retrieves a specific memory record by its primary key:
```bash
rusty-remind-me get mem_4b307c2bd6ec4deb8c891a4b28cc592a
```

### 8. Project Brief
One call for what is worth knowing about a project: its current state (the newest session summaries), what is open (blockers raised in the window, decisions and action items with no outcome) and recent activity, newest first, each with an id for `get`:
```bash
rusty-remind-me brief rusty_mux --since 2d --budget 1500
```
The name resolves through the entity graph, so an alias works, and a memory is in scope when its project, its git remote's repository, a tag, its subject or object, or an entity link names the project. An unknown name is refused with the closest known names, never guessed. `--since` takes `7d` (the default), `12h`, an RFC 3339 time or a date phrase such as `yesterday` or `last week` (its start); `--budget` is in tokens (200 to 8,000) and bounds the returned text, JSON or Markdown, by the same bytes/4 estimate search uses; items that do not fit are dropped whole and counted, and a budget too small even for the header is refused with the size it needs. `--json` prints the brief's JSON instead of its Markdown. Sensitive, superseded and expired memories never appear, and never make a name known or suggested. The same brief is the MCP tool `remind_me_brief` (in the `core` profile, JSON by default) and `GET /api/brief`. The MCP tool also takes `prompt` in place of `project`: the memories most relevant to that text, as the per-prompt hook injects them (Prompt mode; empty when nothing matches).

#### Mutes
Stop an entity, topic or tag from coming up unasked:
```bash
rusty-remind-me mute entity Gary            # every project
rusty-remind-me mute tag offsite --project alpha
rusty-remind-me unmute entity Gary
rusty-remind-me mutes                       # every mute, on or off
```
A muted memory leaves the session and project briefs, the prompt hook, the digest (which counts what it left out) and dead-end warnings. An explicit search still finds it and marks the hit `"muted": true`. A mute is an ordinary `preference` memory in category `mute` with `metadata.mute = {target, value, on, project?}`, so it shows in history and can be written with `remind_me_add` too; the entity or topic must exist. Unmuting turns the record off rather than deleting it. A brief about a project never mutes that project's own entity.

#### Trust tiers and quarantine
Every memory has a trust tier from the channel that wrote it, never from its content: `human` > `model` > `hook` > `importer` > untrusted (the capture-only token, or a `written_by` nothing recognises). Search multiplies each hit's score by its tier's weight (1.00, 0.95, 0.90, 0.85, 0.85 by default). Tune them in `trust.json` beside the store (or `REMIND_ME_TRUST_FILE`), for example `{"hook": 0.8, "importer": 0.7, "untrusted": 0.5}`; a key left out keeps its default, and each weight must be in (0, 1] with no lower tier above a higher one. A file that does not validate falls back to the defaults, and `remind_me_server_status` reports the state under `trust`.

A memory with `metadata.quarantined: true` is held back: search leaves it out unless `include_quarantined` is set, and listings, briefs, the prompt hook, the digest, dead-end warnings, persona promotion and the decisions log always do. `get` by id still returns it. Any writer may quarantine (with `remind_me_update` or at `remind_me_add`, optionally giving `metadata.quarantine.reason`); the server records `metadata.quarantine = {at, by, reason}`. Memories written with the capture-only token are quarantined when written, except raw dialogs, and so are facts decomposed from a capture-token session; a held fact never supersedes a live one. Only a person can release one:
```bash
rusty-remind-me quarantine release mem_4b307c2bd6ec4deb8c891a4b28cc592a
```
A model or hook that sets `quarantined: false` is refused, and a metadata replacement or a revert that leaves the keys out keeps them. Whatever the capture-only token rewrites, such as a session summary, is held again, and a held fact is never promotion evidence.

#### Decision and question candidates
Candidates are decisions and questions proposed from saved sessions and held back (quarantined, no D or Q number) until a person reviews them (`docs/design/decision-candidates.md`, D1167, D1192). Only a person can decide, from the CLI:
```bash
rusty-remind-me candidates list
rusty-remind-me candidates keep mem_... "Nano, CLI, 2026-12-19"
rusty-remind-me candidates drop mem_... "not a decision"
```
`keep` issues the next global number in the same transaction, lifts the hold, and tags the row `stated` (the server found the words in your own turn) or `agreed` (an inference you approved); the project must be registered. `drop` keeps the row so the same claim is not proposed again. A model or hook is refused.

### 9. Knowledge Graph Entity Management
Upserts an entity with optional category/kind classification:
```bash
rusty-remind-me entity "Bailey Robertson" "person"
```

Lists likely duplicate entities, such as `rusty_mux`, `rusty-mux` and
`Rusty Mux`, for a person to confirm (`--json` for the raw report):
```bash
rusty-remind-me entity-duplicates
```
A pair is reported when the names match once case and the separators `-`,
`_`, `.`, `/` and spaces are ignored, or when the names are one or two edits
apart (never for names under five characters) and at least two live memories
mention both. Nothing is merged. Adding one name as an alias of the other
(`remind_me_entity_upsert` with `aliases`) marks the pair reviewed and hides
it. The same candidates appear as `possible_duplicates` on `remind_me_entity`,
`GET /api/entity` and the `remind_me_entity_upsert` answer.

### 10. Markdown Wiki Synthesis
Creates or updates a structured wiki topic page:
```bash
rusty-remind-me wiki-write architecture "System Architecture" "Rusty Remind Me is a high performance memory engine written in Rust."
```

Reads a wiki page by slug:
```bash
rusty-remind-me wiki-read architecture
```

Imports a whole directory of Markdown files into the wiki (recursively):
```bash
rusty-remind-me wiki-import ./wiki-pages
```

Each file's `slug`, `title` and `topic` are read from its YAML front matter,
which is stripped from the stored `content` since those three become columns.
Any field that is absent falls back independently — `title` from the file's
first `# ` heading then its filename, `slug` derived from the resolved title,
`topic` to `general` — so a hand-written note imports without ceremony. The
import upserts on `slug`, so re-importing an updated directory revises pages
in place rather than duplicating them.

This pairs with [`daily-backup-system`](https://github.com/baileyrd/Daily-Backup-System),
whose `dbs export-wiki --out-dir DIR` writes exactly this layout — one page per
backup source and per tag, cross-linked with `[[wikilinks]]`:
```bash
dbs export-wiki --out-dir ./wiki-pages    # in the dbs repo
rusty-remind-me wiki-import ./wiki-pages
```

Compiles pending memories into wiki pages with a local model (ADR-0033).
Sensitive and quarantined memories are never compile sources, by hand or with
the model; one unflagged after the compile has passed it is not picked up later.
Nor is anything from a capture that has a sensitive or quarantined summary or
fact, even after that memory is deleted, nor the dialog and skeleton of one
written with the capture-only token.
To compile recent memories first, set a start date: on the dashboard Wiki
screen, or `rusty-remind-me wiki-compile --since 2026-11-01` (add `--count` to
only see how many wait, `--since none` to drop it). The older backlog is paused
while the date is set, and memories imported later but dated before what that
lane has compiled are not picked up.

Off until both settings name an OpenAI-compatible server (llama.cpp, vLLM,
Ollama) and a model; the configured embedder, if any, decides which page each
memory belongs to:
```bash
export REMIND_ME_WIKI_LLM_URL=http://127.0.0.1:8080   # http://host:port
export REMIND_ME_WIKI_LLM_MODEL=qwen3-8b
rusty-remind-me wiki-compile --auto                  # up to 5 batches
rusty-remind-me wiki-compile --auto --max-batches 1 --allow-shrink
```

The dashboard's Compile the Wiki dialog starts the same run ("Run with local
model", 1 to 20 batches) through `POST /api/wiki/compile/auto`, and shows it
until it ends; `GET` on that path reports the current or last run.

Clipped pages ingested with `rusty-remind-me artifacts ingest DIR` are
distilled into `research` memories by the same model:
`rusty-remind-me research distill [--limit 1-20] [--dry-run]`, or the
dashboard's Import dialog ("Distil with local model") through
`POST /api/research/distill/auto`. Runs are manual and share the model slot
with the wiki compile.

Each batch is marked integrated only after all its pages are written. A model
error, a rewrite that keeps under 95% of a page or drops one of its `[[links]]`,
headings or `backticked` details (unless `--allow-shrink`; a refused draft is
first sent back to the model once with the reason), a renamed page, or a memory no page cites stops the
run and leaves that batch pending; the command exits 1 and says why.
`REMIND_ME_WIKI_LLM_TIMEOUT_SECS` (default 600) bounds one page,
`REMIND_ME_WIKI_LLM_MAX_TOKENS` (default 4096) its length, and
`REMIND_ME_WIKI_MATCH` (default 0.55) the cosine a memory needs to join an
existing page. The same run is `remind_me_wiki_compile` with `auto=true` over
MCP (one batch by default there). The store stays usable while the model
writes, and a page someone edits meanwhile stops the batch rather than being
overwritten.

### 11. System Statistics
Prints total memory counts and database metrics:
```bash
rusty-remind-me stats
```

---

### 12. Store Daemon
One `rusty-remind-me daemon` process owns the store, and every MCP session,
CLI command, `api` and `remote` becomes its client over loopback. Set
`REMIND_ME_DAEMON=0` to open the store in each process instead. The first client starts it; nothing needs to be run by
hand. The background loops (reminders, folder watcher, promotion nudge, outbox prune)
then run once in the daemon instead of in every long-lived process.
```bash
rusty-remind-me list                  # starts the daemon if it is not running
rusty-remind-me daemon status    # pid, port, start time; exit 1 if not running
rusty-remind-me daemon stop      # the next client starts a fresh one
```

`REMIND_ME_CLIENT`, `REMIND_ME_DEFAULT_RESPONSE_FORMAT` and
`REMIND_ME_TOOL_PROFILE` stay per client. Every other `REMIND_ME_*` setting
belongs to the daemon, which takes them from the client that started it. A
client whose settings differ, or a client from a different build, does not
use that daemon: it prints why on stderr and opens the store in-process, as
it would with the daemon off. After upgrading, run `rusty-remind-me daemon
stop` so the next client starts the new build.

The daemon writes `<db>.daemon.json`, `<db>.daemon.token` (mode 600) and
`<db>.daemon.log` beside the database (`remind_me.db.daemon.json` and so on),
and holds `<db>.daemon.lock` while it runs.

### 13. The retired engine store
The engine store (ADR-0023, ADR-0025) is gone from this build: SQLite is the
only store (card #1756 phase H, D1226, D1228). A node that still holds
`memory.engine` is refused with the remedy. To move one over, build the last revision that still has the engine reader,
`ab1e4569ac23b4c049ec7ecd488376a0702482f7` (`main` just before PR 568), with
`cargo build --release --locked -p rusty-remind-me --features engine`; the
default build of that revision has no engine reader. Run it on a backup of
the engine store, never the live one. At that revision `store_parity_cli_test`
checks that a rehearsal leaves no destination and that `--apply` builds a
parity-checked SQLite store (it does not itself assert the source is
byte-for-byte unchanged, so run on a backup):
```bash
rusty-remind-me store copy --from ENGINE_BACKUP_DIR --to DIR            # rehearsal in a scratch dir, removed afterwards
rusty-remind-me store copy --from ENGINE_BACKUP_DIR --to DIR --apply    # builds DIR.partial, renames to DIR at zero findings
rusty-remind-me store parity --source ENGINE_BACKUP_DIR --target DIR    # exit 1 on any difference
```
`--apply` needs a rename that refuses to replace, so it works only on Linux
x86_64 or aarch64; elsewhere the pinned build can rehearse but refuses to
apply. The copy covers the main store only (memories, vectors, entities,
references). Dialogs, artifacts and docs move as their backup packages
(`store restore`, see `store` usage); keep or restore them beside the new
node, because primary-mode dialog reads refuse a node whose dialog store is
missing. That test receipt covers main-store memories and vectors only, not a
full-node migration. Then run the node on the SQLite store at `DIR` with this
build. The
`store copy|parity|preflight` verbs and `copy-store` now exit with a message
saying they are retired.

### Projects from Mill Board

Mill Board decides which projects exist (ADR-0043). Before turning the list
on, check how the stored project names stand against it; this fetches the
list but writes nothing:
```bash
rusty-remind-me projects reconcile          # markdown report; --json for the data
```
Add an alias on the entity for each spelling the board does not use, then set
`REMIND_ME_MILL_BOARD_URL` and `REMIND_ME_MILL_BOARD_TOKEN_FILE` for the store
daemon. `rusty-remind-me projects refresh` fetches the list at once. Deleting
`board_projects.json` and unsetting the URL turns it off again.
