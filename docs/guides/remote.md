# Identity and remote access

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
