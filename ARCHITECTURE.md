# Architecture

## 1. Deployment model

One server owns a SQLite node. Clients share the MCP contract. Multi-node replication was retired in [ADR 0032](docs/adr/0032-multi-node-sync-removed.md). The workspace consumes Rusty Mill libraries at one Git tag in [Cargo.toml](Cargo.toml).

## 2. Workspace and crate boundaries

```mermaid
graph TD
    CLI[remind_me_cli] --> MCP[remind_me_mcp]
    CLI --> API[remind_me_api]
    CLI --> REMOTE[remind_me_remote]
    CLI --> CORE[remind_me_core]
    REMOTE --> MCP
    REMOTE --> CORE
    MCP --> CORE
    API --> CORE
    CORE --> DB[SQLite]
```

The CLI starts services and runs commands. MCP handles stdio and shared tool dispatch. Remote adapts those handlers to Streamable HTTP. The API serves the dashboard and REST endpoints. Its [route table](crates/remind_me_api/src/routes.rs) has exceptions including the calendar feed and [background compilation and distillation](crates/remind_me_api/src/lib.rs).

Core owns domain rules, retrieval, storage and background work. [ADR 0018](docs/adr/0018-optional-features-stay-in-core-for-now.md) explains why optional adapters remain here.

## 3. Request flow

Adapters parse client input and call core operations. For a write, the memory repository applies domain rules and delegates persistence to the SQLite implementation. For search, [retrieval](crates/remind_me_core/src/retrieval.rs) combines text matches and optional semantic candidates before ranking. The adapter renders the result in the requested format.

## 4. Mathematical Models

### A. ACT-R Vitality Decay Model
The memory retention score follows an exponential decay formula inspired by the ACT-R cognitive architecture:

$$\text{Vitality} = \text{Base Weight} \times \sqrt{\text{Access Count} + 1} \times e^{-\text{Decay Rate} \times \text{Days}}$$

Key Parameters:
- **Base Weight**: Product of category prior ($\text{Decision}=1.3$, $\text{Fact}=1.15$, $\text{Action Item}=1.0$) and source prior ($\text{Manual}=1.0$, $\text{Import}=0.85$).
- **Bridge Protection**: When $\text{Access Count} \ge 10$, the effective decay rate is halved ($\text{Decay Rate} \times 0.5$) to simulate consolidation into long-term memory.
- **Dormancy Floor**: Memories with $\text{Vitality} < 0.05$ are flagged dormant and excluded from standard search results.

### B. Reciprocal Rank Fusion (RRF)
Search candidates are fused across **five** signals — keyword/FTS, semantic,
recency, vitality, and IDF (BM25-based) — not just keyword and vitality:

$$\text{RRF Score}(m) = \sum_{s \in \text{Signals}} \frac{w_s}{K + \text{Rank}_s(m)}$$

Where $K = 60$ (`RRF_K_DEFAULT`) by default, overridable via
`REMIND_ME_RRF_K`; each signal's weight is independently overridable too
(`REMIND_ME_RRF_W_KEYWORD`/`_SEMANTIC`/`_RECENCY`/`_VITALITY`/`_IDF`). `rank_rrf`
(`crates/remind_me_core/src/retrieval.rs`) also supports a `Score` fusion mode
(min-max normalized) alongside the rank-based one shown here, selected via
`REMIND_ME_RRF_FUSION` — that file is the source of truth for the exact
per-signal weighting and mode selection, not reproduced further here for the
same reason §5 stopped reproducing the schema DDL.

---

## 5. Storage

[Database::open](crates/remind_me_core/src/db/mod.rs) resolves the configured locator to the SQLite directory. By default it opens an existing store or creates one only when the SQLite directory, legacy file and engine directory are all absent. Incomplete or legacy-only layouts fail closed. See [path precedence](docs/operations/storage.md) and [recovery](docs/backup-restore.md).

Each table group has a repository and a backend interface ([ADR 0035](docs/adr/0035-storage-port-one-trait-per-table-group.md)). Follow a memory write from [the repository](crates/remind_me_core/src/db/memories.rs) through [the backend](crates/remind_me_core/src/db/backend.rs) to [SQLite](crates/remind_me_core/src/db/sqlite/memories.rs). Dialogs, artifacts and documents have separate SQLite files. [Backup](crates/remind_me_core/src/backup.rs) reports each package independently.

## 6. Concurrency

A handle from `Database::store()` holds the database mutex until dropped. Keep that scope short and pass the handle through nested calls. Reacquiring it on the same thread can block. File-backed background work can use `secondary_source()` to share the backend without taking that outer mutex. Backend access has its own lock. Stop the daemon before checking an active node directly.
