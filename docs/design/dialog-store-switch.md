# Dialog store switch (card #1655)

2026-12-04 · main @ `7ec26f8` · parent #528 · design only, nothing is built or run until Nano's go.

## Where we are

- The dialog store (`<db>.dialogs/dialogs.sqlite3` plus blobs, D76) holds every dialog: the
  backfill applied 13,011 rows on 2026-11-29 with `not_migrated 0` and a clean check (D167, D168,
  PR #455). The shadow write is on on the remindme host (D149), so new captures land in both places.
- `memories` is still the record (D82). Search, capture bookkeeping, `get_capture`, skeleton and
  decompose read dialog bodies from `memories`. The dated dialog listing already reads the store
  for *which* ids, with `memories` as the visibility authority (D174, D175).
- The store row has id, `capture_id`, session, project, created_at, a 512-byte head and the body
  hash. It has no tags, title, source, `sensitive` or quarantine. Ids in the store equal the
  `memories` ids.

The switch makes the store the single source of dialog text. It splits into two steps, each with
its own go, because only the second one is hard to undo.

| Step | What changes | Undo | Go |
|---|---|---|---|
| S1 read switch | Store is written first and read for every dialog body; `memories` still gets the row | Set the mode back to `shadow` | Build, then a separate go to turn it on |
| S2 strip | `memories` dialog rows lose their bodies (Q61) | `dialogs restore-bodies` from the store | Build, then a separate go to run it |

## S1: the store becomes primary (D211, D212, D213)

**Build go given** (Nano, 2026-12-04, D218): build S1 as the four PRs below. The code default
stays `shadow`; turning `primary` on on the host still needs its own go.

**Setting.** `REMIND_ME_DIALOG_STORE=off|shadow|primary`. The code default becomes `shadow`, which
is today's host behaviour (this is the card's "shadow default on"). `REMIND_ME_DIALOG_SHADOW` is
still read (`0` = off, `1` = shadow); when both are set the new one wins and a warning is logged.

**Capture order in `primary` (fail-closed, D76, D82).**

1. Append the dialog to the store through the daemon's one `DialogLog` (blob durable, then row).
2. If that fails, the capture returns the error. No `memories` row, no summary is written.
3. Write the `memories` dialog row and the summary as today.

A rerun is idempotent: the store skips a row with the same id and hash, and the transcript hooks
recapture on the next Stop. A crash between 1 and 3 leaves a *store-only* row. It stays hidden
(the visibility gate needs a `memories` row; showing it would fail open, the leak D175 fixed)
until the capture reruns. The on-open check and `dialogs check` report `store_only` with ids;
`dialogs check` exits non-zero only for one older than an hour. Nothing repairs or deletes it.

**Reads in `primary`.**

- Dialog bodies (`get_capture`, skeleton, decompose, refine, transcript recapture bookkeeping in
  `transcript.rs` `existing_dialog`/`captured_messages`) come from the store by id or session.
  Every read is gated by the `memories` row's sensitive, quarantine and scope flags (D175, D202).
- Keyword search over dialogs (`include_raw`, `session_id`, the `dialog` category; D81) uses a
  contentless FTS5 index in a separate derived file, `<db>.dialogs/dialogs-fts.sqlite3`, keyed by
  the store's rowid. It is filled after each append, catches up on open, and is rebuilt by
  `rusty-remind-me dialogs reindex [--full]`. The live `dialogs.sqlite3` schema does not change
  (a table there would be a D3 schema migration). Hits pass the D175 visibility filter.
- Semantic search over dialogs stops in `primary` (D81 says keyword), so S1 already exercises the
  final read path. Setting the mode back to `shadow` brings hybrid search back. Non-dialog search
  is unchanged.

**After-switch checks.** D132 (a) store integrity, plus D76's check that every derived memory's
`capture_id` resolves to a store row. D132 (b) "no_memory" becomes `store_only` (above); D132 (c)
ends. D133's rebuild check takes the store as its source, and the D77 migration check runs once
more right after the switch.

**What stays.** No MCP tool name, parameter or output field changes (D3, D17); no dialog fields in
`remind_me_server_status` (Q35). Dialog rows in `memories` keep refusing edits and deletes (D37,
D80, #1616). No `capture_id` is written back to `memories` (D147, D168 (7)).

### S1 cutover on the host (needs Nano's go)

1. Preconditions: the D73/D78 restore drill has passed, and the dialog package backup runs on the
   engine backup schedule (D78). From here the store is where writes go first.
2. Deploy the S1 build with the mode still `shadow`. Run `dialogs reindex --full` and
   `dialogs check`: expect zero findings and the FTS row count equal to the store's.
3. Dry run: `dialogs backfill` (D145) must show `would_append 0` and no findings, and the parity
   probe (below) must pass against the live data, read-only.
4. Take `admin backup` (engine plus dialog package).
5. Set `REMIND_ME_DIALOG_STORE=primary` in `~/.config/remind-me/node.env`, restart, run
   `dialogs check` and one capture plus one `include_raw` search by hand.

**S1 rollback:** set the mode to `shadow`, restart. Nothing is lost because `memories` kept
getting every dialog. A store-only row from a failed `memories` write shows up again on the next
recapture, as today.

## S2: dialogs leave `memories` (Q61 answered: stubs, D219)

**Q61 answered** (Nano, 2026-12-04, D219): body-less stubs, option a. Running the strip on the
host still needs its own go.

Chosen (Q61 a): each `memories` dialog row becomes a body-less stub. It keeps id, metadata,
tags, `sensitive`, `capture_id` and links (`linked_summary`), its content is emptied,
`metadata.dialog_store: true` is set, and its vectors are dropped. Vitality and vault health keep
skipping it. This reads D76's "dialogs are not in memories" as "no dialog text in memories", and
it rewrites rows D13 says are never rewritten automatically (here once, by Nano's run). The
alternatives are physical delete with visibility moved into an append-only side table (a store
schema change and a delete path, against D80), or never stripping at all (text kept twice).

Shape, in D168's pattern:

- `dialogs strip` (dry run, the only default mode): counts stubs-to-be, bytes freed, rows already
  stubbed, and refuses on any dialog row whose body hash differs from its store row, or with no
  store row. Report carries `strip_digest` over the sorted (id, canonical hash) of the rows to strip.
- `dialogs strip --apply --strip-digest <hex>`: recomputes the plan and refuses on any mismatch;
  takes an engine backup itself (`pre-strip-<UTC>`) before the first write; strips in batches,
  each batch re-checking hashes under the store lock; a rerun after a crash skips stubbed rows
  (dry run again, new digest, as D168 (5)). Verify at the end: every planned row is a stub and its
  store row's blob hashes to its `body_hash`.
- `dialogs restore-bodies [--ids FILE]` (built and tested in the same PR): writes each stub's body
  back from the store, checked by canonical hash. This is the rollback; restoring the engine backup
  is the last resort, because it loses every memory written after the strip.

S2 requires S1 in `primary` and a soak (proposed: a week of clean daily `dialogs check`).

## Dry-run counts Nano sees before each go

| Go | Command | Pass rule |
|---|---|---|
| S1 on | `dialogs backfill`, `dialogs check`, `dialogs reindex --full` | `would_append 0`, zero findings, FTS rows = store rows |
| S1 on | parity probe | Same dialog ids for each golden keyword query in `shadow` and `primary` (top 20), on a copy |
| S2 run | `dialogs strip` | Zero refusals; `strip_digest` passed to `--apply` |

## Build plan (Nano's go on S1 given, D218)

1. Mode setting, store-first fail-closed capture, `store_only` in the checks. Tests: a store
   failure fails the capture and writes nothing; a crash between the writes leaves `store_only`
   and a rerun completes it; `shadow` behaviour unchanged.
2. Derived FTS file and `dialogs reindex`. Tests: append fills it, open catches up, `--full`
   rebuilds to the same row count, a missing file is rebuilt, never a silent fallback.
3. Dialog reads from the store behind the visibility gate. Tests: search parity on a fixture vault
   in `shadow` vs `primary` (same ids), sensitive and quarantined dialogs stay hidden, a store-only
   row stays hidden, recapture appends continuations correctly from the store.
4. After-switch checks (D132, D133 source). Cutover idempotence: turning `primary` on twice, or
   back to `shadow` and on again, loses and duplicates nothing.

Built as stacked PRs #478 (1), #479 (2), #480 (search, part of 3), #481 (capture reads and the
after-switch capture check, rest of 3 and 4). Not yet built: the D133 rebuild-check source in
`primary`, a follow-up before cutover.

S2 is one more PR (strip, restore-bodies, round-trip test on a fixture vault) (Q61 answered, D219).

## Decisions this rests on

D3, D13, D37, D73, D76, D77, D78, D80, D81, D82, D132, D133, D145, D147, D149, D168, D175, D202;
new defaults D211 (mode setting, S1), D212 (derived FTS file, semantic ends in primary), D213
(store-only rows hidden and reported). Nano's answers: D218 (S1 build go), D219 (Q61, S2 stubs). Open: Q62 (DOMAIN.md still cites
the old D13 delete carve-out; D80 wins).
