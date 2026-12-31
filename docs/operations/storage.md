# Storage and migration

## Database Location

The default locator `~/.remind-me/memory.db` selects `~/.remind-me/memory.sqlite/remind_me.sqlite3`. Leave `REMIND_ME_STORE` unset to create a new store on first use. If only a legacy file or engine directory exists, startup refuses to create an empty replacement. See [engine migration](../reference/cli.md#13-the-retired-engine-store) and [backup and restore](../backup-restore.md).

A node that sets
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
