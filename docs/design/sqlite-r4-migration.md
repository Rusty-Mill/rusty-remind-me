# R4: move all of remind-me to SQLite and retire the engine (card #1756)

2026-12-08 · main @ `851777e` · design only. Nothing here is built or run until Nano's go
(D3). Read with [kind-tables.md](kind-tables.md) (#1753), which builds on this.

## Where we are

- **Decision (D1007, Nano, 2026-12-08):** the whole backend moves to SQLite and the
  multimodal engine is retired. It supersedes D79 (only dialogs and artifacts on SQLite).
  It settles intent only; the live migration needs its own D3 go.
- **R3 (D1007's rationale):** SQLite beat the engine on idle memory (42 MB against
  526 MB), cold open, crash reopen and every search p95; it missed only the G4 peak
  gate, as the engine does.
- **The code is further along than the decision.** `db/sqlite/` already holds a port
  adapter for every table group (built for the R3 run), each behind the
  ADR-0035 trait and its conformance suite. Production still opens only the engine:
  `Database::open` builds `EngineTables` (db/mod.rs:287). So R4 is mostly a
  *copy, verify and switch*, not a rewrite.
- **Live store:** `memory.engine`, 540 MB, 29,610 memories, schema 32, ten backups,
  latest `manual-20261208T014326Z.engine` (server status, 2026-12-08). Dialogs already
  live in `memory.engine.dialogs/dialogs.sqlite3` (primary since 2026-12-06) and
  artifacts in their own SQLite file (ADR-0037, ADR-0039).

## What this plan does not do

- Touch the dialog and artifact files. They stay separate SQLite files (own backup,
  append-only port, D13). Merging them into the main file is a later, separate decision.
- Change any MCP tool, parameter or output field (D17).
- Run anything on the host. Every host step below is its own go.

## Shape of the switch

**Per-group cutover is not possible.** `Backend` is one handle with one transaction
gate (db/backend.rs), and writes such as add touch memories, FTS, vectors, entities and
the outbox together. Half the groups on each store would lose that atomicity. So the
order of groups is the order of *verification*; the switch itself is one step.

**Recommended: copy, verify, stop-window cutover, with a symmetric copy back.**
Not a live dual write. The dialog store could shadow because dialogs are append-only.
Memories are rewritten constantly (access counts, vitality, supersession, vectors), so a
mirror wrapper over 21 ports would be the largest and riskiest code in the plan, to
protect a single-user host that can afford a short stop.

| Phase | Setting `REMIND_ME_STORE` | What happens | Writes go to |
|---|---|---|---|
| 0 today | `engine` | unchanged | engine |
| 1 verify | `engine` | `store copy` builds a SQLite file from a *read-only* engine backup copy; `store parity` compares. Repeatable, touches nothing live | engine |
| 2 cutover | `sqlite` | daemon stopped; fresh backup; final copy; parity passes; setting flipped; daemon started | SQLite |
| 3 soak | `sqlite` | engine directory kept untouched; daily `store check` | SQLite |
| 4 retire | n/a | engine code and dependency removed (separate go) | SQLite |

Alternative B, a true shadow mode like the dialogs' (`engine` → `shadow` → `sqlite`),
is possible but is the build above plus the mirror wrapper. Open question 1.

## Build steps (each a PR, none starts before Nano's build go)

1. **`REMIND_ME_STORE=engine|sqlite` in `Database::open`**, default `engine`. An
   unparseable value is `Unusable`, never a default (pack trap on identity-feeding
   settings). SQLite file `memory.sqlite3` beside `memory.engine`; `PRAGMA user_version`
   carries the schema version the engine's `expected_schema_version` carries today;
   `remind_me_server_status` reports the chosen store's directory as `database_path`
   (no new output field: that would be a D17 ask).
2. **`store copy --from <store> --to <store> [--apply]`**, both directions, through a
   new transfer port. *Finding from the build (2026-12-08):* the existing ports are
   shaped for use cases (search, resolve, remind), not for export and import, and the R3
   loader (`examples/store_bench/d1.rs`) carries only memories, chunk vectors,
   entities, links, relations, references and the embedding identity. History
   revisions, feedback, promotions, associations, reminder deliveries, sessions, imports
   and archives, saved searches, wiki, snapshots, outbox and sync state have no
   enumerate-all or insert-raw method. So step 2 adds one `TransferStore` port,
   `export(group, visitor)` and `import(group, rows)`, implemented by both backends,
   with a conformance test that `export(import(x)) == x` per group. It lands in
   clusters, each its own PR: (a) memories, vectors, entities, references (the R3 loader
   promoted to `store_copy`; the existing ports plus the raw rows both backends already
   expose cover them, so (a) needs no new port); (b) feedback, promotions, associations and history (`db/transfer.rs`: rows are JSON objects of the stored columns, validated the same way by both backends; a revision keeps its id, the engine's project-known state is the `project_known` column, and the next generated id clears every imported one); (c) reminder deliveries, sessions, saved searches and their seen rows, the three import tables, archives and spans (nine groups, the same port: core-table groups commit as one change, the rest are noted for the page's undo log without a change notification, so a rolled-back import leaves nothing on either backend); (d) wiki pages, links and meta, analytics snapshots, the outbox with its send markers, sync log and sync flags (eight groups, same port; snapshot and outbox rows keep their ids and the journal sequences are raised past them, an imported page is indexed for search on both backends, and a flag already held is replaced because opening a store writes its `sync_enabled` default; the wiki's full-text index is derived, never copied). `store
   parity` (step 3) grows with each cluster, and no group is copied until its parity
   check exists. Rules copied from
   `db/engine/copy.rs`: never writes the source, refuses rows that do not fit rather
   than dropping them, reads every row back after writing. Dry run by default. The copy
   writes rows verbatim (no quarantine re-judging, so released captures keep their
   release record) and refuses any target that is not fresh. The CLI builds the target
   as `memory.sqlite.partial` and renames it to `memory.sqlite` only after parity passes,
   as the engine's own copy does with `partial_dir`, so a partial staging database is
   never mistaken for a complete one.
3. **`store parity`**, the dialog probe's idea (`dialog_parity.rs`) widened:
   per group, row counts and a content hash of every row, with vectors compared
   bit for bit; the same keyword, semantic and hybrid queries on both stores (top N,
   `ranked_apart` allowed as the dialog probe allows it, anything else a finding);
   vitality of every memory within 1e-9; entity one-hop sets; decision and question
   refs, `ever_holding` and every `answers` link. Output keeps ids out of the shared
   part, as dialogs do (sensitive rows).
4. **SQLite backup, restore and `store check`.** `backup.rs` and `cloud_backup.rs` are
   engine-shaped. SQLite needs an online backup (`VACUUM INTO` or the backup API),
   `PRAGMA integrity_check`, and a restore drill (D73, D78, `docs/backup-restore.md`)
   that passes on the SQLite file before cutover.
5. **Host runbook and prompt** (`/mnt/project-files/remind-me/` style, paste-ready).
6. **Retirement PR** (phase 4), after the soak.

## Order of groups (verification, and the copy report)

Dependencies first, so a failure names its cause: memories and tags, then vectors, then
entities and memory-entity links, references, related, history (revisions), sessions,
curation, promotions, feedback, reminders, saved searches, archives, imports, wiki,
stats and snapshots, outbox. The `memories` FTS index is derived: rebuilt after the
copy and compared, never copied.

## Hive: the SQLite instance runs beside the original (Nano, 2026-12-08)

Hive is a server on Nano's homelab. The SQLite backend is stood up **on hive, running
alongside the engine instance on remindme**, instead of switching remindme in place.
This replaces the stop-window cutover above as the recommended shape; the copy,
parity and check tooling is the same.

| Phase | remindme (engine) | hive (SQLite) |
|---|---|---|
| 1 verify | live, takes all writes | `store copy` from the newest backup; parity probe read-only against remindme's backup; no client points here |
| 2 parallel | live | refreshed from a fresh backup on a schedule (daily), parity rerun each time; a few agents may read from it by choice, none write |
| 3 switch | write-frozen (stopped or read-only) | final copy and parity at zero findings; clients repointed (connector URL, hooks, `node.env`); hive takes writes |
| 4 soak | untouched, kept as the rollback | live, daily `store check` |
| 5 retire | engine code removed (separate go) | unchanged |

- **No dual write.** Two live writers would diverge and need merge rules (multi-node
  sync was removed on purpose, ADR-0032). Parallel means hive is a verified, refreshed
  copy until the switch; one place takes writes at a time.
- **Rollback is a repoint.** During the soak, remindme's engine is intact, so going back
  is repointing clients, losing only writes made on hive since the switch. To keep
  those, `store copy --from sqlite --to engine` into a fresh directory, as before.
- **Downtime** shrinks to the final copy plus the repoint; measured in phase 1.
- **Memory pressure moves.** The 4 GB remindme host OOMs on builds; hive can build the
  release binary. Hive's RAM, cores, OS, disk and backup target are not known to me.
- **Unchanged:** dialog and artifact files move with the copy (their own files), the
  embedder stays reachable (Ollama on BaileyAi today), D3 gates on every host step.

**Hive, measured (Nano's output, 2026-12-08):** Fedora Linux 45 Server, kernel 7.3.6;
AMD Ryzen AI 9 HX 370, 24 threads; 60 GiB RAM (56 GiB free), 8 GiB swap; NVMe, root
100 GB xfs with 85 GB free, plus a 400 GB volume at `/srv/forgejo-pilot`; `cargo`,
`rustc` and `podman` present; no `sqlite3` CLI, no `caddy`/`nginx`. That is ample:
release builds and the whole store fit in RAM with room to spare, so G3/G4's memory
gates are not a worry here.

**Hive's instance is up and empty (Nano's screenshot of `memory-hive.baileyfam.us`,
2026-12-08):** remind-me v0.5.0, server healthy, 0 memories, no backups yet. It runs as **rootless podman under the separate user `remindme`** (uid 1004): one pod
`remind-me` with three containers, `remind-me-infra`, `systemd-remind-me-daemon`
(`rusty-remind-me daemon`) and `systemd-remind-me-api` (`rusty-remind-me api 5199
0.0.0.0`), the `systemd-` names meaning Quadlet-generated user units. No connector
container showed in that list. It is the **engine build** with an empty store: phase 1 loads it as a
SQLite instance (a new build with `REMIND_ME_STORE=sqlite`), not as an overwrite
risk. Embedder reachability and a matching embedding identity are still checked before
any copy (`reconcile_embedding_meta`); no Ollama answered on hive's `localhost`.

**Addresses (Nano, 2026-12-08):** the original is `memory.baileyfam.us`; hive is
`memory-hive.baileyfam.us`. The switch is repointing `memory.baileyfam.us` at hive
(question 8, answered).

New open questions: **7.** Answered above (specs, rootless Quadlet pod as user `remindme`): keep that
shape, so the SQLite build is a new image plus `REMIND_ME_STORE=sqlite` in the pod's
env, and rollback is the previous image tag.
**8.** Answered (Nano, 2026-12-08): `memory.baileyfam.us` is repointed at hive when
ready, so clients keep their address and the switch is a proxy/DNS change. **9.** What fronts the hive pod (it listens on 5199 on all interfaces) and where does
the claude.ai connector (`remote`) run for it: a fourth container, or not yet? Needs the
proxy/TLS setup and the OAuth issuer URL for `memory-hive.baileyfam.us`. **10.**
Does the remindme host remain as the backup target or retire after the soak?

## Pre-open checks, fresh nodes and rollback variants (review on #510, 2026-12-08)

- **Fresh node and expected store are different acts.** `REMIND_ME_STORE=sqlite` opens
  an existing store and fails on a missing one without creating anything (built in
  #511). An empty node is made only by an explicit create. A missing or wrong migrated
  copy therefore cannot look healthy and empty.
- **The pre-open check is read-only and runs before normal startup.** Normal open runs
  reconciliation, including `reconcile_embedding_meta`, which on a mismatch *clears every
  vector*; it is not a preflight. The preflight is a separate read-only command
  (`store preflight`, part of `store parity`) that opens nothing for write and checks
  raw row parity, and the recorded embedding identity against the target's configured
  one. Only a clean preflight lets the target start. Then a second parity run on a
  **separate disposable copy** opened in service mode shows that startup itself changes
  nothing it should not.
- **Preserve the verified backup** before any step that opens a target; the preflight
  and parity read the copy, never the live store.
- **Older in-place sequence is the fallback, not the plan.** The "Cutover on the host"
  list below (in-place switch on remindme) applies only if the hive route is dropped.
- **OAuth continuity is not given by keeping the client URL.** The issuer and OAuth
  state (`oauth.json`, `connector_token`) live beside the node, not in the memory
  database. Before the switch, either carry that state to the new node and validate a
  refresh with a test client, or plan reauthorization of every client and say so to
  Nano first. Unknown which holds for the 32 registered OAuth clients today.
- **Two rollbacks.** *Before hive's first write:* repoint, nothing is lost. *After:*
  repointing loses hive's writes unless they are first copied back
  (`store copy --from sqlite --to engine` into a fresh directory, parity-checked).

## Cutover on the host (needs Nano's go for each of steps 2 to 5)

1. Preconditions: build merged and deployed with `REMIND_ME_STORE=engine`; restore
   drill passed on a SQLite backup; engine backup within the last day.
2. Dry run: `store copy` into a scratch directory from the newest backup, then
   `store parity`. Read-only against the live store. Report counts to Nano.
3. Stop window: stop the daemon; `admin backup`; `store copy --apply` from the live
   engine; `store parity` must pass with zero findings; `store check` clean.
4. Set `REMIND_ME_STORE=sqlite` in `~/.config/remind-me/node.env`, start, run one add,
   one search of each kind, one `include_raw` dialog search, `dialogs check`.
5. Soak a week: daily `store check`; the engine directory and the pre-cutover backup
   stay on disk, unmodified.

The stop-window length is unmeasured; the dry run reports it before Nano decides.

## Rollback

- **Soak, first choice:** `store copy --from sqlite --to engine` into a *new* engine
  directory (same tool, same checks), then set `engine`. Keeps every write made since
  cutover. The old engine directory is never reused as a target.
- **Last resort:** restore the pre-cutover engine backup. Loses everything written
  after it.
- Neither needs the engine retired, which is why retirement waits.

## Retirement (separate step, a clean week, Nano's go)

Removes `db/engine/`, `EngineTables`, the `rusty_multimodal_db` dependency and its
vendored patches, the engine `legacy_upgrade` and the old-SQLite `copy` path
(`legacy_sqlite.rs`, ADR-0025's "rusqlite only here" rule becomes "rusqlite is the
store"). **Before it:** convert or keep one readable copy of every old `.engine`
backup, because after retirement nothing can open them. Recommended: keep `store copy`
as a one-way `engine-import` for six months in a small feature-gated module, then
delete. Open question 3.

## Risks

- **Vectors.** 29k 1024-dim vectors scored in process from BLOBs. R3 measured p95 on D1
  and D2; re-measure on the real copy in phase 1, with the embedder identity check
  (`reconcile_embedding_meta`) run on the copied file.
- **Single writer.** SQLite WAL permits one writer; the engine's `Database::lock`
  already serialises callers, so behaviour matches (R3 workload 8).
- **Build host.** The 4 GB host OOM'd building before (2026-11-06). Build elsewhere and
  deploy the binary as the earlier deploy prompts do.
- **Silent loss in copy.** Covered by step 2's refuse-not-drop rule and step 3's counts
  against the *source*, not against the copy's own report.

## Open questions

1. **Cutover style.** Recommend A, copy plus stop window with copy-back rollback.
   Alternative B, live shadow like the dialogs, costs a mirror wrapper over every port.
2. **Order against #1753.** Recommend R4 first: on the engine a new table shape is a
   one-way bincode upgrade (D3); on SQLite it is a transactional migration. Doing
   kind tables first would build them twice.
3. **Old backups after retirement.** Keep a feature-gated `engine-import` for six
   months, or convert the retained backups once and drop it at retirement?
4. **Stop window.** Is a stop of minutes acceptable at cutover (agents and hooks get
   errors for that time), or must it be near zero? The dry run gives the number.
5. **Soak length.** Card says a clean week; confirm.
6. **Dialog and artifact files.** Leave as separate files (recommended) or fold into
   `memory.sqlite3` later?

## Acceptance map (card #1756)

1. Order, shadow/parity checks, cutover, rollback: above.
2. Backup and a proven restore before data moves: build step 4, cutover precondition.
3. Open questions listed, no code before approval: above.
4. Engine retirement separate, after a clean week, with his go: phase 4.
5. No migration or deletion without his go (D3): every host step is gated.
