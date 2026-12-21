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

A crash between 1 and 3 leaves a *store-only* row, and no rerun completes it: a capture mints
new capture and dialog ids (`auto_capture_stamped`), and transcript capture finds its earlier
capture through `memories` (`existing_dialog`), so the next Stop or a retry writes the text again
under new ids. Nothing is lost when that later capture lands. The orphan stays in the store as an
inert row: hidden, because the visibility gate needs a `memories` row and showing it would fail
open (the leak D175 fixed), and never adopted, rewritten or deleted (D13, D80). The on-open check
and `dialogs check` report store-only rows with ids. One older than an hour is
`store_only_covered` (reported, not a finding) when `memories` has a live dialog row of the same
session created at or after it, or one with the same body hash; otherwise it is
`store_only_stale`, and `dialogs check` exits non-zero. The check does not compare text (D224).

**Reads in `primary`.**

- Dialog bodies (`get_capture`, skeleton, decompose, refine, transcript recapture bookkeeping in
  `transcript.rs` `existing_dialog`/`captured_messages`) come from the store by id or session.
  Every read is gated by the `memories` row's sensitive, quarantine and scope flags (D175, D202).
- Keyword search over dialogs (`include_raw`, `session_id`, the `dialog` category; D81) uses a
  contentless FTS5 index in a separate derived file, `<db>.dialogs/dialogs-fts.sqlite3`, keyed by
  the store's rowid. It is filled after each append, catches up on open, and is rebuilt by
  `rusty-remind-me dialogs reindex [--full]`. The live `dialogs.sqlite3` schema does not change
  (a table there would be a D3 schema migration). Hits pass the D175 visibility filter.
- That index holds dialog text only. A dialog's tags and category are indexed in `memories`
  alone, so primary search also keeps the dialogs `memories` matches by those fields (never by
  their text), merged with the index hits and each dialog shown once (D239). Ranked and paged
  search and the parity probe's primary side all read it this way.
- Semantic search over dialogs stops in `primary` (D81 says keyword), so S1 already exercises the
  final read path. Setting the mode back to `shadow` brings hybrid search back. Non-dialog search
  is unchanged.

**After-switch checks.** D132 (a) store integrity, plus D76's check that every derived memory's
`capture_id` resolves to a store row. D132 (b) "no_memory" becomes `store_only` (above); D132 (c)
ends. D133's rebuild check takes the store as its source, and the D77 migration check runs once
more right after the switch. In `primary` the D133 rebuild check replays only store rows that have
a `memories` row (D224).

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
getting every dialog. A store-only row from a failed `memories` write stays hidden; its text comes
back under new ids with the session's next capture (D224).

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

- `dialogs strip` (dry run, the only default mode): counts stubs-to-be, bytes freed and rows
  already stubbed. For every row to strip it reads the store blob and checks that it exists, has
  the row's `body_bytes`, hashes to the row's `body_hash` and equals the `memories` body. It
  refuses on any failure (`blob_missing`, `blob_mismatch`, `body_differs`) and on any dialog row
  with no store row. The report carries `strip_digest` over the sorted (id, canonical hash) of the
  rows to strip (D225). It also counts revisions of store dialogs that still hold text
  (`revision_text`: `revisions`, `bytes`; D1046): the strip leaves them, the count is not a
  refusal, `--apply` never reads them, and `null` means not counted (an older daemon).
- `dialogs strip --apply --strip-digest <hex>`: recomputes the plan and refuses on any mismatch,
  and takes an engine backup itself (`pre-strip-<UTC>`) before the first write. It strips in
  batches. For each batch, under the store lock and before the batch commits, it reads and hashes
  every row's blob again and re-checks it against the store row and the `memories` body; any
  failure refuses the whole batch, writes nothing from it and stops the run, with the ids. A rerun
  after a crash or a refusal skips stubbed rows (dry run again, new digest, as D168 (5)). At the
  end it verifies that every planned row is a stub and its store row's blob hashes to its
  `body_hash` (D225).
- `dialogs restore-bodies [--apply]` (built and tested in the same PR; dry run by default, and it
  restores every stub, so `--ids FILE` is not built): writes each stub's body back from the store,
  checked by canonical hash. This is the rollback; restoring the engine backup is the last resort,
  because it loses every memory written after the strip.

S2 requires S1 in `primary` and a soak: a week of clean daily `dialogs check --full` (every blob
re-hashed; the quick on-open check only looks at existence and size), and one more clean `--full`
run right before the strip dry run. The S2 PR tests that a missing blob and a corrupt blob behind
a correct store row are refused in both the dry run and the apply, and that their `memories` body
is left untouched (D225).

## Dry-run counts Nano sees before each go

| Go | Command | Pass rule |
|---|---|---|
| S1 on | `dialogs backfill`, `dialogs check`, `dialogs reindex --full` | `would_append 0`, zero findings, FTS rows = store rows |
| S1 on | `dialogs parity --queries FILE [--limit N]` (D228, D230, D240) | Same dialog ids for each keyword query in `shadow` and `primary` (top N, default 20), read only. When the tops differ but both sides filled N and each side's top is found in the other side's hits to depth min(10N, 1000), the query is `ranked_apart`: reported, not a finding. Anything else is `differing`. The file holds narrow queries with known hits plus broad ones; the operator checks those hits appear and reads `empty` and `ranked_apart` beside `differing` (all empty is a finding). Per-query output stays with the operator (it names dialog ids, sensitive ones included); only counts are shared |
| S2 run | `dialogs check --full`, then `dialogs strip` | Zero findings; zero refusals; `strip_digest` passed to `--apply` |

## Build plan (Nano's go on S1 given, D218)

1. Mode setting, store-first fail-closed capture, `store_only` in the checks. Tests: a store
   failure fails the capture and writes nothing; a crash between the writes leaves `store_only`,
   a rerun of the session leaves it `store_only_covered` and `dialogs check` clean, and an old
   uncovered one stays a finding (D224); `shadow` behaviour unchanged.
2. Derived FTS file and `dialogs reindex`. Tests: append fills it, open catches up, `--full`
   rebuilds to the same row count, a missing file is rebuilt, never a silent fallback.
3. Dialog reads from the store behind the visibility gate. Tests: search parity on a fixture vault
   in `shadow` vs `primary` (same ids), sensitive and quarantined dialogs stay hidden, a store-only
   row stays hidden, recapture appends continuations correctly from the store.
4. After-switch checks (D132, D133 source). Cutover idempotence: turning `primary` on twice, or
   back to `shadow` and on again, loses and duplicates nothing.

Built as stacked PRs #478 (1), #479 (2), #480 (search, part of 3), #481 (capture reads and the
after-switch capture check, rest of 3 and 4). The D133 rebuild check reads the store in `primary`
in a follow-up before cutover (D227).

S2 is built as S2a (reads through the store, stub-aware checks, #485) and S2b (strip, restore-bodies,
the startup refusal, stub captures) (Q61 answered, D219, D231).

## Decisions this rests on

D3, D13, D37, D73, D76, D77, D78, D80, D81, D82, D132, D133, D145, D147, D149, D168, D175, D202;
new defaults D211 (mode setting, S1), D212 (derived FTS file, semantic ends in primary), D213
(store-only rows hidden and reported), D224 (orphans never completed; covered ones not
findings), D225 (strip hashes every blob before emptying its engine copy). Nano's answers: D218 (S1 build go), D219 (Q61, S2 stubs). Open: Q62 (DOMAIN.md still cites
the old D13 delete carve-out; D80 wins).
