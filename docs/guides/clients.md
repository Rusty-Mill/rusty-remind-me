# Connect an MCP client

## Choose a setup method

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

## Verify end to end

```bash
rusty-remind-me add "Installed rusty_remind_me" --category general
rusty-remind-me search "installed"
```

Through whichever client you connected above, ask it to recall something
you just added — that exercises the actual MCP tool path, not just the CLI.

## Claude Code Plugin

`rusty_remind_me` also ships as a [Claude Code plugin](https://code.claude.com/docs/en/plugins) — `.claude-plugin/plugin.json` in the repository root, bundling:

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

To use it, `rusty-remind-me` must be on `PATH` (`cargo build --release -p rusty-remind-me` then add `target/release` to `PATH`, or `cargo install --path crates/remind_me_cli`), then add this repository as a plugin marketplace in Claude Code (see [Connect it to a client](#choose-a-setup-method)).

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
