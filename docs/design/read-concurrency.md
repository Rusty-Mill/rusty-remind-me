# Reads that don't queue behind writes (Mill Board #1732): design note

Status: **proposed, not built.** Expert answer: D1188 (mem_d6af3a2fe11a4a61bb9b0a64eb751e30), tier default.
Date: 2026-12-18. Target (Nano, #1720 tap 2026-12-07, mem_e4d3a6bcbfae42408a5a9448cab2c526):
each screen usable in 1 s idle and 3 s while sessions write.

## Recommendation

**Option C first, then re-measure on SQLite. Build a lock redesign only if the re-measure misses the target.**
If it does, build **B**: drop `locking_mode = EXCLUSIVE`, keep WAL, give reads their own read-only
connection(s), keep one writer. **A (a read/write lock) alone is not enough.** Nano's 2026-12-07 rationale
already put the front-end and add-path fixes (#1727-#1730) ahead of "the riskier lock redesign".

## What the code does today (verified at d8568d0)

Three layers serialise, not one:

1. `Database::store()` (db/mod.rs:488) takes a `parking_lot::Mutex<()>` and the `Store` holds it until dropped.
   Every request takes it, read or write, `/health` included.
2. `BackendLock` (db/backend.rs:219) adds a mutex per backend call plus a per-thread transaction gate.
   `SecondarySource::store()` skips layer 1 only; background threads still lock per call.
3. `remind_me_api`'s in-process fallback (`ApiServer::run`, lib.rs:226) accepts one connection at a time.
   With the daemon on, `serve_api_via_daemon` (remind_me_cli main.rs:1633, daemon.rs:321) spawns a worker
   per connection, so there the socket is not a serialisation point; the process lock (layer 1) still is.
   The host measurements must record which path the host runs, so latency is attributed to the right layer.

The production backend since 2026-12-12 (D1007, card #1756) is SQLite: `SqliteTables` owns **one**
`rusqlite::Connection` opened with `locking_mode = EXCLUSIVE` and WAL (db/sqlite/mod.rs:115). EXCLUSIVE
keeps WAL's shared-memory index private, so a second connection, even read-only, cannot open the file.
That is why a snapshot reader (B) and an RwLock (A) both need a pragma change first.

## Why not A alone

An `RwLock` over the same single `Connection` cannot run two reads at once: `rusqlite::Connection` is not
`Sync`, and every call still goes through the one handle. It would only let a read skip waiting for an
idle writer; the writer's own 2.7 s hold still blocks reads. A needs B's second connection to mean anything.

## Options

| | Change | Gain | Risk |
|---|---|---|---|
| C | Make writes short: duplicate check filters and caps FTS hits before loading rows (#3); list paging without whole-store scan, no dialog bodies (#4); Today/boot call cuts (#1, #2). Mostly done: #1729 merged (#517, #526, #533). | Removes the 2.7 s hold at the source; helps every caller | Low-medium, no lock change |
| B | WAL without EXCLUSIVE; N read-only connections beside the one writer; reads take no process lock | Readers never wait on a writer; WAL gives each read a consistent snapshot | Medium-high: see below |
| A | `RwLock` replacing the process mutex | Little alone (above) | Medium |

## B in outline (only if C misses)

- Open the writer without EXCLUSIVE; keep `synchronous = FULL`. Open a small pool of `SQLITE_OPEN_READ_ONLY` connections
  through a **new live-WAL opener**: no `immutable=1`, no sidecar refusal. The existing
  `SqliteTables::open_existing_read_only` (db/sqlite/mod.rs:213) rejects `-wal`/`-shm` and opens immutable, for
  read-only node mode and cleanly closed copies, so it cannot serve here and stays as it is.
- Route by trait method: read-only `*Store` methods to the pool, writes and `Store::transaction` to the writer.
  The ports (ADR-0035) already separate them; a read inside a write transaction stays on the writer so it sees its own writes.
- Keep the process mutex for writers and for the API's read-modify-write routes; take no lock for pure reads.
- On the in-process fallback path only, hand reads to workers too; the daemon path already has a worker per connection.
- Two GETs write (`/analytics/trend`, `/wiki` reconcile, #1720 cause 7): route them as writers or move the writes off the GET.
- The engine backend stays single-lock; B is SQLite-only behind the port.

## Consistency rules any read path keeps (D1188)

- **Read-your-writes:** a read begun after a write's ack sees that write. WAL commit before the ack gives this.
- **No torn reads:** multi-row writes stay inside `Store::atomically`; a WAL read sees one committed snapshot.
- **Dialogs:** append-only, never mutated by a read-side path (D13, D80, D1049).
- **Sensitive filtering** unchanged (QA.md). **Read-only node mode** (PR #524) honoured on the new path.

## Ask-first flag

Dropping EXCLUSIVE lets a second process open the file, which breaks ADR-0023's single-owner daemon
assumption. It is not a schema or data migration, so D3 doesn't strictly cover it, but D1188 says to
flag it separately. **If B is built, Nano approves the pragma change as its own item.** Rollback is
re-adding the pragma; no data layout changes.

## Measured gain

**Not yet measured, so card acceptance 2 is open.** The #1720 numbers (2.7 s hold, Today 11 s to 47.5 s
under one writer) are engine numbers from before the SQLite cutover. Needed before any build:

1. Host run on hive (SQLite) with #1729 live: `bench.sh` + `conc.sh` idle, then with one `remind_me_add`
   loop, on the real store (project files `remind-me/1720-speed-test/`).
2. Pass: Today and the boot set within 1 s idle, 3 s under the writer. Then C is enough and #1732 closes
   with no build. Fail: the remaining wait, by call, sizes B.
3. If B is built, repeat the run on a branch build and record the before/after in the PR.

Sequencing against R4: the soak ends 2026-12-19; the engine host's retirement is a separate go from Nano.
Nothing here touches the engine path, so it does not block or depend on that go.
