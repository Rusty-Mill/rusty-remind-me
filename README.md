# Rusty Remind Me

Give AI assistants a persistent, searchable memory. Save notes from the CLI, recall them through MCP, connect related entities and compile a Markdown wiki. Full-text search runs locally on SQLite. Embeddings and reranking are optional.

[Documentation](docs/README.md) · [Architecture](ARCHITECTURE.md) · [Contributing](CONTRIBUTING.md) · [Release notes](RELEASE_NOTES.md)

## Installation & Setup

Download a [release](https://github.com/Rusty-Mill/rusty-remind-me/releases) for your platform and put the binary on your PATH, or build from source with Rustup and the repository’s pinned Rust 1.98.1 toolchain.

```bash
git clone https://github.com/Rusty-Mill/rusty-remind-me
cd rusty-remind-me
cargo install --locked --path crates/remind_me_cli
```

## Try it locally

These commands create a store on first use and save a real note.

```bash
rusty-remind-me stats
rusty-remind-me add "The deploy checklist lives in the ops wiki" --category engineering
rusty-remind-me search "deploy checklist"
```

The search should return the note you just added.

## Connect an MCP client

For clients that use an `mcpServers` configuration, merge this entry into the existing configuration. Use the absolute executable path if your client cannot find it.

```json
{
  "mcpServers": {
    "rusty-remind-me": {
      "command": "rusty-remind-me",
      "args": ["server"]
    }
  }
}
```

Restart the client and ask it to search memory for “deploy checklist”. If the result differs, check that both processes use the same node and account.

- [Client setup, Claude Code plugin and tool profiles](docs/guides/clients.md)
- [Remote MCP connector and identity](docs/guides/remote.md)
- [Search tuning and optional backends](docs/guides/search.md)
- [CLI commands and wiki workflows](docs/reference/cli.md)
- [REST API and dashboard](docs/reference/http.md)

## Database Location

The default main database is `~/.remind-me/memory.sqlite/remind_me.sqlite3`. The configuration path `memory.db` locates the store. Dialogs, artifacts and documents can live in sibling directories. Follow the [backup and restore guide](docs/backup-restore.md) to recover the whole node.

See [storage settings and Python migration](docs/operations/storage.md) for path precedence and older installations.

### 13. The retired engine store

Current builds refuse legacy-only stores. Follow the [version-specific migration instructions](docs/reference/cli.md#13-the-retired-engine-store) using a backup.

## Workspace Structure

`rusty_remind_me` is five crates in one Cargo workspace:

```
rusty_remind_me/
├── Cargo.toml                  # Workspace manifest (5 crates)
├── README.md                   # User & Developer guide
├── ARCHITECTURE.md             # Technical design & schema documentation
├── CONTRIBUTING.md             # Development & testing guidelines
├── docs/
│   └── README.md               # Guides, operations and reference
├── scripts/
│   ├── configure_mcp.ps1       # PowerShell auto-configuration script for Windows
│   └── configure_mcp.py        # Cross-platform Python auto-configuration script
└── crates/
    ├── remind_me_core/         # Domain models, the SQLite store, ACT-R decay, RRF ranking
    ├── remind_me_mcp/          # Stdio JSON-RPC MCP protocol engine & tool handlers
    ├── remind_me_api/          # REST API and embedded dashboard
    ├── remind_me_remote/       # Remote MCP connector over Streamable HTTP (claude.ai, OAuth 2.1)
    └── remind_me_cli/          # Unified `rusty-remind-me` binary executable
```

## Releases and versioning

See [versioning and release builds](docs/operations/releases.md).

## License

The Cargo packages declare the MIT license.
