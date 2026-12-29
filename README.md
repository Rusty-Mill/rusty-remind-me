# `rusty_remind_me`

> High-performance, persistent long-term memory engine and Model Context Protocol (MCP) server written in Rust, built on the **Rusty Mill** ecosystem.

> **Its own repository again.** From v0.2.1 to 0.4.x this product was developed
> in the [`Rusty-Mill/rusty_mill`](https://github.com/Rusty-Mill/rusty_mill) monorepo
> (`crates/apps/rusty_remind_me`); it moved back here with its full history.
> The monorepo crates it uses are git dependencies pinned to one `libs-*` tag
> (root `Cargo.toml`).

`rusty_remind_me` is a native Rust port of `remind-me`. It equips AI assistants (such as Claude Desktop, Antigravity, Cursor, OpenAI Codex, and custom LLM agents) with persistent, searchable memory using full-text search on the embedded SQLite store, ACT-R inspired memory vitality decay, Reciprocal Rank Fusion (RRF) search ranking, a structured Knowledge Graph entity system, and automated markdown wiki compilation.

---

## Capabilities

- `long-term-memory`: Persistent memory engine for AI assistants
- `memory-mcp`: Local stdio and remote HTTP MCP server for memory
- `hybrid-search`: Keyword search with optional vector search and reranking
- `knowledge-graph`: Entity graph with alias resolution and relation traversal
- `memory-wiki`: Compiles memories into Markdown wiki pages

## Key Features

- **Hybrid Search Engine**: BM25 keyword matching (the engine's own full-text index, FTS5-compatible ranking) combined with Reciprocal Rank Fusion (RRF) rank scoring.
- **Semantic Search, Reranking & Query Expansion**: Optional vector search (Ollama, an OpenAI-compatible `/v1/embeddings` server, or an in-process ONNX bi-encoder), cross-encoder reranking, and HyDE query expansion — each off by default, each degrading to keyword-only on any failure.
- **ACT-R Memory Vitality Model**: Time-based exponential decay, write-time priors by category/source, and bridge protection (decay rate halved for frequently accessed memories).
- **Forward-Compatible Model Context Protocol (MCP) Server**: Stdio JSON-RPC MCP server with dynamic protocol version negotiation (supporting `2024-11-05` through upcoming 2026 releases), resources, prompts, dynamic tool change notifications (`listChanged`), and tool execution.
- **Automated Client Setup**: Built-in `configure` command & scripts for 1-click MCP setup across **Claude Desktop**, **Antigravity**, **Cursor**, and **Codex**.
- **REST API Server**: Synchronous HTTP daemon hand-rolled on `std::net::TcpListener` (no framework, not even `tokio`) exposing endpoints for health checks, memory storage, FTS5 retrieval, and stats.
- **Remote Connector**: A Streamable HTTP remote MCP connector (secret-path/bearer or OAuth 2.1) for network-reachable clients like claude.ai. One server holds the store; there is no multi-node sync.
- **Knowledge Graph Entities**: Canonical entity deduplication, alias resolution, and relation traversal up to 3 hops.
- **Markdown Wiki Synthesis**: Topic-based wiki page compilation, queryable topic search, and
  bulk import of Markdown directories (`wiki-import`) — the ingestion path for
  [`dbs export-wiki`](https://github.com/baileyrd/Daily-Backup-System).
- **Rusty Mill Ecosystem**: Part of the `Rusty Mill` project family. Monorepo crates (`rusty_tokio`, `rusty_axum`, `rusty_mcp_server` and others) are git dependencies pinned to one `libs-*` tag; see the root `Cargo.toml` and ARCHITECTURE.md § 2.

---

## Installation & Setup

A full walkthrough from a clean clone to a working setup — build, connect a
client (Claude Code plugin or any other MCP client), verify it, then
optionally add the off-by-default features.

### Prerequisites

- **Rust 1.94+** with Cargo.
- Nothing else is required for the base install. Semantic search's `ollama`
  backend and HyDE query expansion need a running
  [Ollama](https://ollama.com) daemon — optional, see [Search
  Quality](#search-quality-embeddings-reranking--query-expansion) below.

### 1. Clone & build

```bash
git clone https://github.com/Rusty-Mill/rusty-remind-me
cd rusty-remind-me
cargo build --release -p rusty-remind-me
```

This produces `target/release/rusty-remind-me`. Put it on `PATH` either by adding `target/release` to it, or
by installing it directly:

```bash
cargo install --locked --path crates/remind_me_cli
```

Verify it's reachable:

```bash
rusty-remind-me stats
```

A fresh install prints an empty store's stats rather than erroring — that's
expected; the database (`~/.remind-me/memory.db` by default) is created on
first use.

Prebuilt binaries for Linux, macOS (Intel/Apple Silicon), and Windows are
also published on the [Releases
page](https://github.com/Rusty-Mill/rusty-remind-me/releases) for every
tagged version (tags `vX.Y.Z`; the monorepo-era releases are tagged
`rusty-remind-me-vX.Y.Z` on [its Releases
page](https://github.com/Rusty-Mill/rusty_mill/releases)) — if you'd rather skip the build step. See [Releases
and versioning](#releases-and-versioning) below for how those get produced.

### 2. Connect it to a client

**Claude Code plugin** (recommended if you're using Claude Code): this
repository ships a marketplace at its root (`.claude-plugin/marketplace.json`,
pointing at the plugin manifest beside it, described in [Claude Code
Plugin](#claude-code-plugin) below), so no separate marketplace repo is
needed —

```bash
claude plugin marketplace add Rusty-Mill/rusty-remind-me
claude plugin install rusty-remind-me@rusty-remind-me
```

An existing `rusty-remind-me@rusty-remind-me` install (from
`baileyrd/rusty_remind_me`, which now redirects here) keeps updating from this
repository. So does a `rusty-remind-me@rusty-mill` install: the monorepo's
marketplace entry points here.

`rusty-remind-me` must already be on `PATH` (step 1) — the plugin's
`.mcp.json` runs it as a subprocess, it isn't bundled. Verify with
`claude plugin list` (shows `enabled`) and `claude mcp list` (shows the
`rusty-remind-me` server `Connected`); a fresh Claude Code session should
then show recent memories injected by the `SessionStart` hook, and
`/rusty-remind-me:remember`/`/rusty-remind-me:recall` should work as slash
commands.

**Any other MCP client** (Claude Desktop, Antigravity, Cursor, Codex, or a
generic MCP-config-reading client): run the auto-configurator, which merges
the `rusty-remind-me` MCP server entry into every client config it finds —

```bash
rusty-remind-me configure
```

See [Automated Client
Setup](#automated-client-setup-claude-desktop-antigravity-cursor-codex)
below for the PowerShell/Python equivalents and exactly which config files
this touches. Restart the client afterward — a running MCP client does not
pick up a new stdio server until it restarts.

**Choosing which tools a client sees.** Tools come in six groups, and
`REMIND_ME_TOOL_PROFILE` picks them per client (ADR-0030):

| Group | Tools |
| --- | --- |
| `core` (always on) | search, brief, get, add, update, delete, auto_capture, resolve, entity, digest, server_status |
| `pipeline` | queue and the refinement steps it feeds: candidates, decompose, annotate, normalize_apply, reclassify, promote, consolidate, feedback, entity_upsert, entity_traverse, persona, provenance, skeleton_read, skeleton_write, revert, project |
| `wiki` | wiki_read, wiki_write, wiki_delete, wiki_compile |
| `import` | import, undo_import, capture_transcript |
| `admin` | backup, reindex, archive_prune, export_memories, revoke_clients, api_key (also `rusty-remind-me admin <verb>`; `self-update` is CLI-only) |
| `extras` | reminders, saved_searches, session_timeline |

The default is `core`. Set a comma list such as
`REMIND_ME_TOOL_PROFILE=core,wiki`; `full` is every group and `standard` is
`core,pipeline,wiki`. To get the old surface back, set
`REMIND_ME_TOOL_PROFILE=full`. Small local models get `minimal`: only
search, get, add, auto_capture and brief (`minimal,wiki` adds a group;
`minimal,core` is `core`). Tool names merged away in 0.5 still work
until 0.6.0 but are no longer listed.

A client registered in `clients.json` (`REMIND_ME_CLIENTS_FILE`) can carry its
own `profile`, `format` (the default `response_format` on every tool that takes
one) and `brief_budget` (`remind_me_brief`'s default `token_budget`). Those beat
`REMIND_ME_TOOL_PROFILE` and `REMIND_ME_DEFAULT_RESPONSE_FORMAT`, per caller,
including over the remote connector:

```json
{ "hermes-jarvis": { "profile": "minimal", "format": "json", "brief_budget": 600 } }
```

### 3. Verify end to end

```bash
rusty-remind-me add "Installed rusty_remind_me" --category general
rusty-remind-me search "installed"
```

Through whichever client you connected in step 2, ask it to recall something
you just added — that exercises the actual MCP tool path, not just the CLI.

### 4. Optional: everything else

Each of these is independently off by default and documented in its own
section — enable only what you need:

| Want | See |
| --- | --- |
| Semantic/vector search, cross-encoder reranking, HyDE query expansion | [Search Quality](#search-quality-embeddings-reranking--query-expansion) |
| A network-reachable MCP endpoint (e.g. for `claude.ai`'s custom connector) | [Remote MCP connector](#remote-mcp-connector-remind_me_remote-rusty-remind-me-remote) |
| The REST API / dashboard | [REST API Endpoints](#rest-api-endpoints) — `rusty-remind-me api [port]` |
| Moving over from the Python `remind_me` (retired) | [Coming from the Python `remind_me`](#coming-from-the-python-remind_me) |

---

## Workspace Structure

`rusty_remind_me` is six modular crates in one Cargo workspace:

```
rusty_remind_me/
├── Cargo.toml                  # Workspace manifest (6 crates)
├── README.md                   # User & Developer guide
├── ARCHITECTURE.md             # Technical design & schema documentation
├── CONTRIBUTING.md             # Development & testing guidelines
├── docs/
│   └── CUTOVER.md              # Historical: the 2026-08 cutover of clients from the Python reference
├── scripts/
│   ├── configure_mcp.ps1       # PowerShell auto-configuration script for Windows
│   └── configure_mcp.py        # Cross-platform Python auto-configuration script
└── crates/
    ├── remind_me_core/         # Domain models, the SQLite store, ACT-R decay, RRF ranking
    ├── remind_me_mcp/          # Stdio JSON-RPC MCP protocol engine & tool handlers
    ├── remind_me_api/          # Async REST HTTP server daemon (`rusty_http` + `tokio`)
    ├── remind_me_remote/       # Remote MCP connector over Streamable HTTP (claude.ai, OAuth 2.1)
    └── remind_me_cli/          # Unified `rusty-remind-me` binary executable
```

---

## Releases and versioning

`.github/workflows/release.yml` watches
every push to `main` that touches one of this product's crate manifests.
When their `version` has moved past the last published version
(checked against existing `vX.Y.Z` tags — nothing
hand-maintains a changelog of already-shipped versions), it:

1. Builds `rusty-remind-me` in release mode,
   natively, for `x86_64-unknown-linux-gnu`, `x86_64-apple-darwin`,
   `aarch64-apple-darwin`, and `x86_64-pc-windows-msvc` — one job per
   platform, no cross-compilation, matching the "no system binary at build
   time" convention the optional feature flags already follow (see
   `crates/remind_me_core/Cargo.toml`).
2. Packages the Claude Code plugin surface (`.claude-plugin/`, `commands/`,
   `hooks/`, `.mcp.json`) into its own archive.
3. Publishes a GitHub Release tagged `vX.Y.Z` with all of the
   above attached as downloadable assets.

Bumping the version is therefore the entire release process — there is no
separate "cut a release" step, and nothing here pushes a tag by hand; the
release action creates it from the version it read.

The five crates each carry their own literal `version`, and must be bumped together
with `.claude-plugin/plugin.json`'s `"version"`.
`scripts/get_workspace_version.sh` fails if the five disagree, and
`scripts/check_plugin_version.sh` fails if the plugin manifest differs from
them; both run on every PR touching this directory (the
`plugin-version` job in `.github/workflows/ci.yml`, covered by its
`required-gate`), so a bump that
misses one never merges — the release's plugin archive is never a version
behind the binaries it ships alongside.

---

## What a memory records

Besides its text, category and tags, each memory carries the context it was written in, so it can be found by where it came from and trusted accordingly.

| Group | Fields |
| --- | --- |
| Where | `project`, `git_remote`, `git_branch`, `git_sha`, `cwd`, `session_id`, taken from the working directory (`REMIND_ME_CWD`, else the process's own) and `REMIND_ME_SESSION_ID` |
| Who | `written_by` (`human`, `model`, `model:<id>`, `hook`, `importer:<name>`) and `capture_method` (`manual`, `auto`) |
| How far to trust it | `confidence` (0 to 1, scales ranking), `valid_from`, `valid_until` (an expired memory ranks last and is marked), `verified_at` |
| What it is | `memory_type`: `decision` (needs `metadata.rationale`), `action_item` (`due`, `owner`, `status`), `preference`, `fact`, `reference`, `insight`, `learning`, `blocker`, `work_log`, `dead_end` (`tried`, `why_failed`, optional `cost` and `from`: warned about when a search, brief or prompt repeats it); and `outcome` (`done`, `abandoned`, `reverted`, `superseded`) for decisions and action items; `remind_me_resolve` with `superseded` may name the replacing memory in `superseded_by` (live, unsuperseded, same project), which links it and hides it like any superseded memory |
| Did it hold up | a decision gets `metadata.review.due` 21 days after it is written (`REMIND_ME_DECISION_REVIEW_DAYS`, `0` turns it off; `metadata.stakes: "low"` skips it). Due reviews appear in the digest and the session brief; `remind_me_resolve` with `review` (`held`, `revised`, `reverted`) or CLI `resolve <id> --review <outcome>` records the finding, and `remind_me_stats` reports decisions by review state. Design: ADR-0031 |
| What it points at | `memory_references`: issues, pull requests, commits, URLs, file paths, @handles, rusty_tick tasks (`tick:<uuid>`) and attachments, extracted at write time by rules (`REMIND_ME_EXTRACT=0` turns that off). An attachment keeps a SHA-256 and a label, never the bytes |

Two things happen to content before it is stored. Secrets (cloud, GitHub, GitLab, Slack, OpenAI/Anthropic, Stripe, npm, PyPI and Google API tokens, payment card numbers, private keys, JWTs, passwords in URLs and connection strings, `key=value` credentials) are replaced with `[REDACTED:<kind>]` and the memory is tagged `redacted` (`REMIND_ME_REDACT=0` turns that off). And a `sessions` table records each session's project, branch, start and end commit.

New surfaces: MCP tools `remind_me_resolve`, `remind_me_references` and `remind_me_session_timeline` (`references` has since merged into `remind_me_search`, ADR-0030); CLI `resolve`, `session start|end|timeline`, `capture-transcript` and `context`; `--project`, `--branch`, `--session` and `--written-by` filters on `search` and `list`. With `REMIND_ME_WATCH_CLAUDE_PROJECTS=1` and `REMIND_ME_WATCH_DIRS` unset, the folder watcher ingests `~/.claude/projects/` transcripts. Design: ADR-0026.

## Claude Code Plugin

`rusty_remind_me` also ships as a [Claude Code plugin](https://code.claude.com/docs/en/plugins) — `.claude-plugin/plugin.json` in this directory (the plugin root), bundling:

- **`.mcp.json`** — the same stdio MCP server (`rusty-remind-me server`) described above, registered automatically instead of via the `configure` command or a manual client config edit.
- **`hooks/hooks.json`** — five hooks that run the CLI directly (no MCP round-trip, no model decision required):
  - `SessionStart` (`session-start.sh`) opens the session and injects a brief scoped to the current project and branch, under a 2,000-token budget: persona, reminders due within 7 days, then the project brief (see `rusty-remind-me brief` below).
  - `UserPromptSubmit` (`prompt-submit.sh`) injects only the few memories that match the prompt, under a 750-token budget. Prompts under 12 characters and slash commands are skipped.
  - `Stop`, `PreCompact` and `SessionEnd` (`capture.sh`) save the conversation, so a session no one remembered to save still leaves a record. There is one capture per session and each run replaces its dialog. `Stop` fires every turn, so it is throttled to once a minute; `PreCompact` and `SessionEnd` always run. `SessionEnd` also closes the session and records a work log from `git diff` since the session began.
- **`commands/remember.md`, `commands/recall.md`** — `/rusty-remind-me:remember <text> [--category NAME] [--tags a,b]` and `/rusty-remind-me:recall <query> [--limit N]`, each running `rusty-remind-me add`/`search` directly (via the command body's `` !`...` `` bash-execution syntax) before the model ever sees the prompt. `allowed-tools` scopes each command to exactly one CLI invocation shape (`Bash(rusty-remind-me add *)` / `Bash(rusty-remind-me search *)`). Plugin-provided commands are namespaced as `/plugin-name:command-name` — the bare `/remember` is not registered, only `/rusty-remind-me:remember`.

Three different connections, each with a different trigger:

| Surface | Fires when | Model's role |
| --- | --- | --- |
| MCP tools | Model issues a `tools/call` | Decides whether and when to call |
| `SessionStart`, `UserPromptSubmit` hooks | Every session start and every prompt, unconditionally | None — output is injected before the model sees the prompt |
| `Stop`, `PreCompact`, `SessionEnd` hooks | Every turn end, before compaction, at session end | None — the transcript is saved without the model |
| `/rusty-remind-me:remember`, `/rusty-remind-me:recall` | User types the command | None for the CLI call itself; model only sees/summarizes the result |

The hooks and the slash commands both bypass MCP entirely — they invoke the plain CLI binary as a subprocess and never speak the MCP JSON-RPC protocol. The hooks degrade safely: if `rusty-remind-me` isn't on `PATH` yet, or the store is empty, they emit `{"continue": true}` (optionally with a one-line `systemMessage` nudge to build the binary) and always exit 0, so they cannot fail a session. They write with `written_by = hook`. `REMIND_ME_HOOKS=0` turns every hook off and `REMIND_ME_PROMPT_CONTEXT=0` turns off only the per-prompt injection. `scripts/test_hooks.sh` drives each hook end to end against a built binary. The slash commands surface the same "not on PATH" condition as plain shell output for the model to relay, rather than silently retrying some other way.

A captured dialog keeps each tool call as one line with a 200-character preview of its main argument, except for tools that post a message the user reads: their message is kept in full, and the last one posted is the summary's "Last reply" when it comes after the session's last plain text. `REMIND_ME_MESSAGE_TOOLS` names them as comma-separated `tool=argument` pairs; unset, it is `mcp__hearthbot__post_message=text` (the claude.ai project thread reply), and set but blank, it is none. A malformed value is reported on stderr and the default used.

To use it, `rusty-remind-me` must be on `PATH` (`cargo build --release -p rusty-remind-me` then add `target/release` to `PATH`, or `cargo install --path crates/remind_me_cli`), then add this repository as a plugin marketplace in Claude Code (see [Connect it to a client](#2-connect-it-to-a-client)).

### Cloud sessions (claude.ai Projects)

A cloud session runs in a fresh container that has no plugin, no binary, and a transcript that is deleted along with the container. The rusty_mill monorepo's own `.claude/settings.json` registers `.claude/hooks/remind-me-capture.py` on `Stop` and `PreCompact`. The hook sends the transcript to the remote connector's `remind_me_capture_transcript` tool, which keeps one capture per session, as the plugin does (ADR-0029). It runs only when `CLAUDE_CODE_REMOTE=true`, the explicit opt-in `REMIND_ME_CLOUD_CAPTURE=1`, `REMIND_ME_URL` (the connector's `https://…/mcp` endpoint) and `REMIND_ME_TOKEN` are all set, so a local session is left to the plugin and holding the credentials alone captures nothing. Before anything leaves the container, thinking blocks are dropped, the values of fields named like secrets (`password`, `token`, `api_key`, …) are withheld, JSON inside strings is scrubbed field by field, and every string is scrubbed for the secret shapes the server redacts, quoted `key: "value"` pairs, bearer values and the token itself; tool calls and results are otherwise sent as they are, so turn the opt-in on only for environments whose sessions you want stored. The endpoint must be https, redirects are not followed, and the git remote is sent without credentials, query or fragment. To turn it on, set the opt-in and both variables in the cloud environment, keep the token as a secret, add the connector's host to the environment's network allowlist, and run the connector with the `full` tool profile. The hook always exits 0 and reports a failure on stderr as a fixed category, never server text. A session that checks out several repositories starts above them in `/home/user` and loads none of their `.claude/settings.json`, so the repository hook alone misses it. To capture every session of a cloud environment, add this to the environment's setup script, with `MILL_REF` a rusty_mill commit (the hook stays there) and `REF` a release tag of this repository (pinning both fixes what runs); `scripts/install_cloud_capture.py` takes the hook's path with `--source`, copies it into `~/.claude/hooks/` and registers it in `~/.claude/settings.json` without touching other settings, and `--check` reports a stale copy:

```bash
# remind-me cloud session capture (ADR-0029)
MILL_REF=<rusty_mill commit sha>
REF=<rusty-remind-me release tag>
raw="https://raw.githubusercontent.com/Rusty-Mill"
tmp="$(mktemp -d)"
curl -fsSL --max-time 30 "$raw/rusty_mill/$MILL_REF/.claude/hooks/remind-me-capture.py" -o "$tmp/hook.py" \
  && curl -fsSL --max-time 30 "$raw/rusty-remind-me/$REF/scripts/install_cloud_capture.py" -o "$tmp/install.py" \
  && python3 -I "$tmp/install.py" --source "$tmp/hook.py" \
  || echo "remind-me capture hook not installed" >&2
rm -rf "$tmp"
```

In a single-repository rusty_mill session both registrations run; the server keeps one capture per session, so the second send only replaces it.

---

## Automated Client Setup (Claude Desktop, Antigravity, Cursor, Codex)

You can automatically configure all installed AI client applications (Claude Desktop, Antigravity, Cursor, Codex / Generic MCP) to use `rusty_remind_me` as their memory backend:

### Option A: Via Built-in CLI Command
```bash
cargo run --bin rusty-remind-me -- configure
```

### Option B: Via PowerShell Script (Windows)
```powershell
.\scripts\configure_mcp.ps1
```

### Option C: Via Python Script (Cross-Platform)
```bash
python scripts/configure_mcp.py
```

Each setup option safely merges the `"rusty-remind-me"` MCP server configuration into:
- **Claude Desktop**: `%APPDATA%\Claude\claude_desktop_config.json`
- **Antigravity**: `%USERPROFILE%\.gemini\antigravity\mcp_config.json`
- **Cursor**: `%USERPROFILE%\.cursor\mcp.json`
- **Codex / Generic**: `%USERPROFILE%\.mcp\config.json`

---

## Database Location

By default the store is `~/.remind-me/memory.sqlite/`, one SQLite file
(`REMIND_ME_STORE=sqlite`, the default since the engine's retirement began,
card #1756 phase H). It is located by the path `~/.remind-me/memory.db`: the
store stands beside that path. A new node creates its SQLite store on first
start. A node that still has only an engine store (`memory.engine`) or an old
`memory.db` is refused: the engine store is retired and this build no longer
opens or copies it (card #1756 phase H, D1226). Move it first with a release
that still has `store copy` (see §13), then run the node on SQLite. A node that sets
`REMIND_ME_STORE=sqlite` opens an existing store and never creates one;
`REMIND_ME_STORE=engine` is refused.

Two environment variables override the path, most specific first:

| Variable | Names a | Notes |
| --- | --- | --- |
| `REMIND_ME_DB_PATH` | the database **file** path (`.../memory.db`); the store is `.../memory.sqlite/` beside it  | Wins if both are set. |
| `REMIND_ME_MCP_DIR` | **directory** holding `memory.sqlite/`  | Also where the wiki, API keys and connector token live. |

A leading `~` is expanded in either. A variable set to the empty string counts as unset.

## Coming from the Python `remind_me`

The Python [`remind_me`](https://github.com/baileyrd/remind_me) this project was ported from is **retired** (ADR-0023). A `memory.db` the Python server wrote at its last schema (v29) has to be opened once with rusty-remind-me 0.2.x, which brings it to v32; a release before engine retirement then copied it onto the engine (ADR-0025), and `store copy` moved it to SQLite. After that, moving over is a matter of pointing your MCP clients at `rusty-remind-me` instead:

```bash
rusty-remind-me configure                             # JSON output (the default)
rusty-remind-me configure --default-format markdown   # the Python server's output format
```

Do not run the Python server against the same `memory.db` afterwards. The node's store is the SQLite directory beside it; the file is never read again after the copy, so anything Python writes there is not seen.

`REMIND_ME_DEFAULT_RESPONSE_FORMAT` accepts `json` (the default) or `markdown`, and affects **only** the tools where the Python server had no `response_format` parameter at all — it returned Markdown from those and offered no JSON, whereas this port offers both and defaults to JSON so existing callers keep working. Tools that mirror a Python input model already use that model's own default and are untouched by this setting: Markdown for `search`, `list`, `wiki_list`, `stats`, `history`, `digest` and `list_reminders`, JSON for `vitality_report`. A per-call `"response_format"` argument always wins over the setting, in both directions.

A stdio client will not pick up a config change until it restarts. `docs/CUTOVER.md` records the 2026-08 cutover of every consumer on a real machine; it is kept as history.

## Identity & Remote Connector

remind-me runs as one server holding one store; multi-node sync and its hub
were removed (card #746, ADR-0032). Every memory is still stamped with who
wrote it:

| Variable | Purpose | Default |
| --- | --- | --- |
| `REMIND_ME_NODE_ID` | This install's identity, stamped on every row it writes | unset |
| `REMIND_ME_CLIENT` | Human-readable label for the writer, alongside `node_id` | `unknown` |
| `REMIND_ME_CLIENTS_FILE` | The client registry (ADR-0028 §1): registered client ids with their handshake `aliases`, `oauth_clients` and REST `api_keys` names. With it, `client` resolves credential > `REMIND_ME_CLIENT` > registered alias > `unknown` and the raw handshake goes to `metadata.client_app`; without it the old handshake-first rule stays. `remind_me_server_status` reports it under `clients` | `clients.json` beside the store |
| `REMIND_ME_MILL_BOARD_URL` | Mill Board's base URL on this machine (`http://localhost` or `http://127.x.x.x`, e.g. `http://127.0.0.1:8787`); any other host is refused, because the token travels unencrypted. A board on another host needs a separately reviewed secure transport. The store daemon fetches the board's project list from it at start and every 10 minutes into `board_projects.json` beside the store; while that file exists, Mill Board decides which projects take global decision and question numbers (ADR-0043). `remind_me_server_status` reports it under `board_projects` | unset (ADR-0027 registry decides) |
| `REMIND_ME_MILL_BOARD_TOKEN_FILE` | A file holding the bearer token for `REMIND_ME_MILL_BOARD_URL` | unset |
| `REMIND_ME_SYNC_DISABLE` | `1`/`true`/`yes`/`on`: stop a store that synced before the removal from keeping sync bookkeeping (outbox rows and delete tombstones) and empty its outbox | unset |
| `REMIND_ME_COMPACT_INTERVAL_SECS` | Seconds between the store daemon's compactions of the store tables it has written to since the last one; `0` turns them off. Read by the daemon only | `3600` |

`rusty-remind-me configure --node-id ID` writes the MCP entry with that
identity for every configured client in one command.

### Remote MCP connector (`remind_me_remote`, `rusty-remind-me remote`)

Serves the MCP server over Streamable HTTP instead of stdio, for connectors
that need a network endpoint — e.g. `claude.ai`'s custom connector. Supports
a legacy secret-path/bearer token and, when an issuer is configured, OAuth
2.1.

Speaks both Streamable HTTP lifecycles `rmcp` implements: the
session-managed one every client through protocol version `2025-11-25`
uses (`Mcp-Session-Id`, including `mcp-remote`-fronted clients like Claude
Desktop) keeps working unchanged, and SEP-2567's newer per-request
"discover" lifecycle for `2026-07-28`+ clients, which can call a tool in a
single POST with no `initialize`/session at all. Which one a given request
gets is decided per request from its negotiated protocol version, not by
configuration.

| Variable | Purpose | Default |
| --- | --- | --- |
| `REMIND_ME_REMOTE_MCP` | Enables the connector (`1`/`true`/`yes`) | disabled |
| `REMIND_ME_REMOTE_HOST` | Bind address | `127.0.0.1` |
| `REMIND_ME_REMOTE_PORT` | Bind port | `8768` |
| `REMIND_ME_REMOTE_TOKEN` | Connector bearer token; always wins when set | auto-generated on first use and persisted to disk |
| `REMIND_ME_REMOTE_ISSUER` | Public HTTPS origin for OAuth 2.1 discovery | unset (OAuth off; secret-path/bearer only) |

Loopback by default — expose it through an HTTPS tunnel (e.g. Tailscale
Funnel) rather than widening the bind address directly.

## Search Quality: Embeddings, Reranking & Query Expansion

Three independent, optional layers on top of BM25 keyword search. Each is
**off by default** and degrades to keyword-only (or its next-cheapest
fallback) on any failure — a missing daemon, an unconfigured model, or a
disabled build feature is never a reason a search should fail.

### Semantic search (`remind_me_core::embedder`)

`REMIND_ME_EMBEDDING_BACKEND` selects the backend; unset, semantic search is
off entirely.

| Backend | `REMIND_ME_EMBEDDING_BACKEND` | Needs |
| --- | --- | --- |
| Ollama | `ollama` | A running Ollama daemon (`REMIND_ME_OLLAMA_URL`, default `http://localhost:11434`; `REMIND_ME_OLLAMA_EMBED_MODEL`, default `nomic-embed-text`) |
| OpenAI-compatible | `openai` | A server speaking `POST /v1/embeddings`, such as llama.cpp's `llama-server --embeddings` or llama-swap (`REMIND_ME_OPENAI_EMBED_URL`, default `http://localhost:8080`, a trailing `/v1` is fine; `REMIND_ME_OPENAI_EMBED_MODEL`, required, the model name the server routes on). Plain `http://`, no API key |
| In-process ONNX | `onnx` | Build with `--features remind_me_core/local-embed`; `REMIND_ME_ONNX_MODEL_PATH`/`REMIND_ME_ONNX_TOKENIZER_PATH` pointing at a `.rten` bi-encoder + its `tokenizer.json` — no implicit download, same convention as reranking below |

`REMIND_ME_EMBEDDING_DIM` (default `384`, sized for
`sentence-transformers/all-MiniLM-L6-v2`) must match the configured model's
actual output dimension. Set, it must be a positive integer with no surrounding
spaces; set but empty is refused too, so unset it to get the default.

A backend chosen without a setting it needs (`openai` with no model, `onnx`
with either path unset or blank, `ollama` with its model set but blank), or
with a malformed `REMIND_ME_EMBEDDING_DIM`, leaves semantic search off and keeps the stored
vectors; `remind_me_server_status` names the missing setting. Changing the
backend, a non-blank model or the dimension clears the stored vectors on the next open,
ready for `remind_me_reindex`.

### Cross-encoder reranking (`remind_me_core::reranker`)

Rescores the head of the RRF-ranked list with a cross-encoder for more
precise ordering than keyword/semantic fusion alone. Build with
`--features remind_me_core/rerank`; `REMIND_ME_RERANK` defaults to on but
does nothing until `REMIND_ME_RERANK_MODEL_PATH`/
`REMIND_ME_RERANK_TOKENIZER_PATH` name a `.rten` cross-encoder and its
`tokenizer.json` — same no-implicit-download rule.

### Date phrases (`remind_me_core::date_phrase`)

Search's `since`/`until` and the brief's `since` take plain-English dates as
well as RFC 3339 and ages: `today`, `yesterday`, `this|last week|month|quarter|year`,
`past|last N hours|days|weeks|months|years`, `past week`, `since monday`,
`since june`, `[in] march [2026]`, `Q3 [2026]`, `2026-10-26`, `2026-10`, and
ranges such as `2026-01 to 2026-03` or `between Q1 and Q2`. Weeks start on
Monday; a month or quarter with no year is the latest one that has started.
A `since` phrase naming a whole period (`last week`) also ends the window at
that period's end unless `until` is given; `until` takes a period's end and
refuses a rolling phrase (`past 3 days`). The brief takes a phrase's start.
Rolling days, weeks, months and years keep the wall-clock time (`past 1 day`
at 02:30 starts at 02:30 yesterday); across a daylight-saving change, a time
that happens twice takes the earlier and one that never happens takes the
first time after the jump. Hours are plain elapsed time.

With `REMIND_ME_DATE_PHRASES=on`, `remind_me_search` also reads a relative
phrase in the query itself (`today`, `yesterday`, `this|last week|month|quarter|year`,
the rolling forms and `since <weekday|month>`; never month names, quarters or
ISO dates, which in a query are usually the subject, nor a phrase followed by
`of` or a year, as in "since March 2025") when no `since`/`until`
is given: "deploy decisions last week" searches last week for "deploy
decisions". The phrase, and filler words leading into it, leave the query; a
query left with only fillers ("what happened yesterday") lists the window
newest first. The response carries `inferred_window` (phrase, bounds, zone),
and Markdown opens with a line naming it. Only the search tool infers: saved
searches, the brief, export and the CLI search their text as written. It is
off by default until the retrieval eval's `+dates` modes show it helps.

With `REMIND_ME_TIME_BUCKETS=recency`, a `remind_me_search` call with no
window lifts the best hit of a bucket missing from the top `limit` (the
last 2 days, the 5 days before, older; newest first) into the place of the
lowest-ranked hit from a bucket that holds more than one slot there, so
heavily read old rows cannot crowd the newest week out of "latest on X".
No bucket gives up its last slot, so a bucket gets in only while `limit`
has room: at `limit=1` the first hit stays. It reorders after rerank and
before the cut, and otherwise keeps rank order. It is off by default (card
#568, D137).

### Event time (`metadata.occurred_at`)

A memory can say when its event happened, apart from when it was recorded:
`metadata.occurred_at` is an RFC 3339 timestamp or `{"from": ..., "to": ...}`
(both RFC 3339, `from` before `to`, no other key). Add, update, decompose and auto_capture
refuse a malformed value, naming the key; update sets or clears it with the
metadata it writes. Search's `time_field: occurred` reads it, else
`created_at`, and admits a span that overlaps the window. The recency signal
reads it too (a span's `to`); vitality decay stays on `created_at`. An
inferred date-phrase window reads `occurred` unless the caller passed a
`time_field`, which is kept. The default `time_field` stays `created`, so existing windows,
digest, export and brief are unchanged. Stored rows are never revalidated: a
malformed stored value reads as absent.

| Variable | Purpose | Default |
| --- | --- | --- |
| `REMIND_ME_TZ` | IANA zone whose calendar phrases mean (`Australia/Sydney`); an unknown name fails phrases, never RFC 3339 or ages | UTC |
| `REMIND_ME_DATE_PHRASES` | `on` to infer a search window from a date phrase in the query | unset (off) |
| `REMIND_ME_TIME_BUCKETS` | `recency` to reserve top slots for the newest buckets on an unwindowed search | unset (off) |

### Query expansion (`remind_me_core::query_expansion`)

`REMIND_ME_QUERY_EXPANSION=hyde` enables HyDE (Hypothetical Document
Embeddings): a local LLM writes a short passage that would plausibly answer
the query, and that passage's embedding is fused with the query's own
before the semantic search runs — helps most on questions phrased nothing
like the memory that answers them. Generation uses the same Ollama daemon
the `ollama` embedding backend talks to.

| Variable | Purpose | Default |
| --- | --- | --- |
| `REMIND_ME_QUERY_EXPANSION` | `hyde` to enable | unset (off) |
| `REMIND_ME_HYDE_MODEL` | Ollama model that writes the passage | `llama3.2` |
| `REMIND_ME_HYDE_TIMEOUT` | Seconds before falling back to the plain query | `15` |

### Converting a HuggingFace ONNX export to `.rten`

Both `onnx` embeddings and reranking take `rten`-format models, not raw
ONNX. If a model's HuggingFace repo already ships an `onnx/model.onnx`
export (most `sentence-transformers`/cross-encoder repos do), convert it
directly — no PyTorch, no re-download:

```bash
pip install rten-convert
python -m rten_convert path/to/model.onnx path/to/model.rten
```

On Windows, `rten-convert` 0.22.0's default shape-inference step raises a
`PermissionError` (`tempfile.NamedTemporaryFile` stays open while its own C
extension tries to reopen the same path) — add `--no-infer-shapes` to skip
it; that costs a runtime graph optimization, not correctness.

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
Connector](#identity--remote-connector) below), `--db-path PATH`, and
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
Connector](#identity--remote-connector) above for the full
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

## REST API Endpoints

When running `rusty-remind-me api [port]`, the HTTP server exposes the routes
below (`crates/remind_me_api/src/routes.rs`'s `ROUTES` table is the
authoritative list — this table summarizes it, so check that file directly
for anything not covered here, e.g. the dashboard/knowledge-graph/wiki
surfaces):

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

---

## License

MIT License. See [LICENSE](LICENSE) for details.

`rusty-remind-me export --template decisions --project <p> [--out <path>]`
renders a project's decision memories as a markdown decisions log, deterministic
so a regenerated file diffs cleanly. Add `--include-superseded` to keep replaced
decisions, with a Status column that names the replacement by number. The
file is committed to public repos, so its columns are only D, Date, Decision
and Why (D1201): tag, rejected options, source pointers and memory ids stay in
remind-me. Pointer ids quoted inside the decision, why or question text
(`cmsg_`, `mem_`, `cap_`, `user_`, `session_`, `chan_`, `file_` followed by
an id of 16 or more letters and digits) render as `[message id]`,
`[memory id]` and so on, and a backup label written as
`<label>-<YYYYMMDDTHHMMSS[digits]Z>[.ext]` (`admin backup` and dialog-pass
names, or a file kept under such a suffix, `node.env.pre-x-<stamp>`) renders as `[backup]`; the stored text keeps them (D1203). Only those
patterns are masked: other pointers written in prose still show, so check a
regenerated file for known labels before publishing it. The questions list
likewise shows `—`, not a memory id, for a question or answering decision with
no number. Rows with a
`D<n>` ref come first, by number, then the rest by date. Each row is dated by
its event time (`metadata.occurred_at`) when it has one; an imported row with
no logged day shows `—`. The Decision cell holds the whole decision on one
line, so a generated file reads back through `decisions import` unchanged. With `--out <path> --check` it
writes nothing and exits 1, printing `stale: <path>`, when the file differs
from what it would render. `--check` needs the daemon already running and
fails closed without one, so it never opens the store itself.

`rusty-remind-me decisions normalize [--project <p>]` and
`rusty-remind-me decisions import <DECISIONS.md> --project <p>` print dry-run
plans for bringing decisions onto one `memory_type` and importing repo
decision logs. They write nothing to the store: they run only in a store
daemon that is already running, and never start one or open the store
themselves, since opening it runs housekeeping that writes. With no daemon
they fail without reading or writing anything. The import reads a log's
Rejected, Tag and Source columns too. A stored decision whose text and
rationale match but which lacks one of those keys is planned as `fill`:
`--apply` adds only the missing keys, with a revision, and never replaces a
value already stored (one stored differently is `changed`, for a person).

`rusty-remind-me decisions normalize --apply [--project <p>] [--fold FROM=TO]...`
carries out the plan, re-planned at that moment rather than trusting an earlier
report, in three steps:

1. **Respell** (only with `--fold`): every memory, of any type, whose project is
   exactly `FROM` gets project `TO`. `FROM` and `TO` must be two spellings of
   one name (`--fold let_em_loose=let-em-loose`); the flag repeats.
2. **Retype**: memories with `category: decision`, or whose content opens by
   defining a ref, and that carry a `metadata.rationale`, become
   `memory_type: decision` (plus `metadata.decision_ref` when the ref is known).
   No project is assigned and no review is scheduled.
3. **Add ref**: each decision's ref is copied into `metadata.decision_ref`,
   merged into its existing metadata.

A second run finds nothing left to do. Each row is its own transaction: the
memory is re-read and re-checked, a row that changed so it no longer qualifies
is skipped and listed, and the change is merged into the row as it stands.
Each write leaves a revision holding what it replaced; the revision is written
last in the row's transaction, so a failure leaves neither. Project and topic
claim rows are skipped. Needs-rationale and conflict rows are never written.
Running it against the live store is a data migration: dry-run first.

For Orch proposed-change reports, `rusty-remind-me impact-export [QUERY]` exports
a complete engine-backed inventory through the existing daemon/store path, with
optional supplemental retrieval. This explicit export includes sensitive and
inactive records; keep it private like a backup. See the
[impact snapshot contract](../rusty_orch/docs/change-impact.md).
