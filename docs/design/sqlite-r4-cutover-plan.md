# R4 cutover plan: engine to SQLite on hive (card #1756, D1007)

2026-12-09 · main @ `348c0c58a` · plan only; no live data touched. Refreshes the
phases in [sqlite-r4-migration.md](sqlite-r4-migration.md); where the two differ, this
file governs (the older Q1 text still recommends an in-place stop window, and its OAuth
note says "unknown"; both are stale).

## State today

- Live: remindme, engine store `memory.engine`, 29,763 memories, schema unchanged, 4 GB host.
- Built and merged: `REMIND_ME_STORE=engine|sqlite` and SQLite open that never creates
  (#511); `store_copy` for memories, vectors, entities, links, relations, references
  (cluster a, #512); `Transfer` port with feedback, promotions, associations, history
  (b, #519, #520); deliveries, sessions, saved searches, three import tables, archives
  and spans (c, #521). SQLite adapters exist for every port group.
- Cluster d (wiki, snapshots, outbox, sync state) is built in the transfer port; not built: `store parity`;
  `store preflight`; SQLite backup, restore and `store check`; CLI verbs for copy
  (`store copy` engine-to-SQLite is built, see `docs/backup-restore.md`; `copy-store` is the older SQLite-to-engine path); host runbook.
- Hive: v0.5.0 engine build, empty, rootless Quadlet pod under user `remindme`; no TLS
  front, no connector container.

## Approach: copy, verify, repoint. No dual write, no per-group switch

Per-group is impossible (one `Backend`, one transaction gate; a write touches memories,
FTS, vectors, entities and outbox together). Dual write needs a mirror over ~21 ports
and merge rules, and ADR-0032 removed multi-node sync on purpose. Memories are
rewritten constantly, so a shadow like the dialogs' is not comparable. One place takes
writes at a time. Order of groups is order of verification only.

## Phases and gates

| # | Phase | Work | Gate |
|---|---|---|---|
| A | Build (PRs, no host) | Cluster d; `store parity` and read-only `store preflight`; CLI `store copy/parity/preflight/check`; SQLite backup (`VACUUM INTO`), restore, integrity check, dialog/artifact files included in the package | Nano approved build steps 1 to 4 (D3, 2026-12-08). Each PR: green CI, review by dottiusmaximus |
| B | Restore drill | Backup a scratch SQLite store, restore, parity, per D73/D78 | Drill passes before any real data moves |
| C | Release build | Build the binary or image on hive (24 threads, 60 GiB), not remindme (OOMs at 4 GB). Deploy to hive as a new image tag with `REMIND_ME_STORE=sqlite` | Nano go (host step) |
| D | Dry copy | Fresh engine backup on remindme; copy to hive; `store copy` into `memory.sqlite.partial` from the backup (source never written); `store preflight` (raw row parity, embedding identity vs hive's embedder) then `store parity`; second parity on a disposable copy opened in service mode. Report counts, timings, retrieval parity (same keyword, semantic, hybrid queries, top N, vitality within 1e-9, vectors bit for bit) | Nano go (copies live data, read-only on source). Zero findings |
| E | Parallel | Daily refresh from a new backup, parity each time; remindme keeps all writes. Agents reading hive need a write fence (see Write fencing), or they are not allowed to | Nano's call on how long; reports measured freeze time for F. Entry gate: the fence is built and verified (phase A) |
| F | Switch | remindme write-frozen; fresh backup; final copy; preflight and parity at zero findings; `store check`; repoint `memory.baileyfam.us` to hive; one add, one search of each kind, one dialog search, `dialogs check` | Nano go for the date. **One-way for writes after first hive write** |
| G | Soak | One week: daily `store check`; remindme engine directory and pre-switch backup untouched | Clean week |
| H | Retire | Remove `db/engine/`, `EngineTables`, `rusty_multimodal_db`, vendored patches; keep a feature-gated `engine-import` six months | Separate Nano go |

Rules carried from the design: preflight and parity read the copy, never the live store;
the copy refuses rows that do not fit rather than dropping them, refuses a non-fresh
target, reads every row back, and renames `.partial` only after parity passes. Normal
open runs `reconcile_embedding_meta`, which clears every vector on an identity
mismatch, so it is never the preflight. No Ollama answered on hive yet; the embedder
must be reachable with the same identity before D.

## Backup and rollback

- Before F: engine backup on remindme (newest is manual-20261208T014326Z; take a fresh
  one), kept, plus a verified copy off the host.
## Write fencing (source review of #521, Codex on #522)

Source today: an ordinary search records accesses (`vitality::record_accesses`,
`db/queries.rs`), and daemon start launches the scheduler, watcher and other workers
(`remind_me_cli/src/daemon.rs`). There is no read-only daemon mode. So:

- Until a fence exists, phases D and E use the **backup copy only**, and no agent reads
  hive's or remindme's live store "by choice" in a way that writes. Hive stays a
  verified copy that nobody points at.
- Phase A gains a PR: a node-level read-only mode (client writes refused, access
  recording, scheduler, watcher and background workers off), with a test that a search
  and a daemon start leave every row unchanged. Needed before E reads or an F freeze
  that keeps reads up. If not built, F stops all services on remindme instead.
- F order: stop services (or fence), fresh backup, final copy, preflight, parity,
  repoint. Nothing writes to remindme after the backup is taken.

- Rollback before hive's first write: repoint `memory.baileyfam.us` to remindme; nothing lost.
- Rollback after: `store copy --from sqlite --to engine` into a new directory,
  parity-checked, then repoint; keeps hive's writes **in the main store only**. Dialogs
  and artifacts live in their own SQLite files and blob roots, which `store_copy` does not
  carry: the rollback also transfers the write-frozen current dialog and artifact files
  and blobs (their backup packages restored on remindme), verified by hash. The restore
  drill (B) includes this full rollback, not just the main-store copy. Last resort: restore the pre-switch
  engine backup, losing everything since. The old engine directory is never a target.
- Retirement waits for G precisely so both rollbacks stay available.

## Downtime and client impact

- Write freeze is the final copy plus the repoint; estimated from D's timings (29k
  memories, 1024-dim vectors, WAL), not guessed here. The daemon has no read-only mode today, so the freeze is
  services stopped (agents and hooks get connection errors), not a read-only daemon.
- OAuth: Nano accepted reauthorizing the 32 registered clients (project thread
  2026-12-08, mem_2d7e). `oauth.json` and `connector_token` are not carried over.
  The issuer URL is the final `memory.baileyfam.us`.

## Decisions Nano must make

1. **Build the remaining steps (A) now?** Steps 1 to 4 are approved; cluster d and the
   CLI are within them. Confirm this plan before the host steps. Recommend yes.
2. **Order against kind tables #1753** (Q2). Recommend R4 first: a new table shape on
   the engine is a one-way bincode upgrade; on SQLite a transactional migration.
3. **Stop window** (Q4). Recommend minutes of write freeze, number measured in D before F.
4. **What fronts hive** (Q9). Recommend a Caddy container in the same Quadlet pod
   terminating TLS, port 5199 on loopback or pod network only, connector as a fourth
   container. Alternatives: host Caddy; something already on the LAN.
5. **Does remindme stay the backup target** (Q10). Recommend yes until the soak ends.
6. **Go gates, each separate (D3):** C (deploy to hive), D (first copy of live data), F
   (the switch), H (retire the engine).

Defaults taken, reversible, to be logged by the expert: soak one week (Q5); keep dialog
and artifact files as separate SQLite files (Q6, ADR-0037); feature-gated
`engine-import` for six months (Q3).
