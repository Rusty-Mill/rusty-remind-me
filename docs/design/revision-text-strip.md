# Strip dialog text from old store revisions (card #1909, Q1048 option b, D1227)

2026-12-26 · main @ `27e89e1` · design only. Nothing is built or run until Nano approves
(D3). The strip is a deletion; it runs on hive only on Nano's typed go naming hive.

## Where we are

The S2 strip (#1655, D219) emptied the 13,431 `memories` dialog rows. It left alone the
`memory_revisions` rows written before #408 by `recapture` (D1046): 3,664 revisions,
about 192 MiB, still holding dialog text. `dialog_strip::plan` already counts them
(`RevisionText`) and `apply` never reads them. So D219's "no dialog text in memories" is
untrue for revision history. Backups also hold text; that is option c, held (D1227).

## What the strip does

For each live store dialog (`is_store_dialog`) and each of its revisions with non-empty
`content`, set `content` to `''` and stamp the revision's `metadata` with
`dialog_store` and `stripped_at`, the way `mark_stub` does for rows. Only revisions that
pass the coverage check are touched; any other aborts the whole run before a write.

**Coverage check (per revision, read-only):**

1. the dialog's store row exists and its blob exists, has the row's size and hashes to
   its `body_hash` (the S2 check, reused: `check_blob`);
2. the revision text is *covered by* that blob. A pre-#408 `recapture` revision can be
   an earlier, shorter state of a transcript that grew, so byte equality alone would
   refuse most of them. Classes the dry run reports, each with a count and bytes:
   `equal`, `prefix` (revision text is a prefix of the blob text), `other`;
3. `other` is a refusal. So is a revision whose dialog has no store row or blob.

`prefix` counts as covered because the blob holds every byte the revision holds. Open
question 2 asks Nano to confirm that reading.

## Is revision text "a dialog" under D13 / D80?

D13 and D80: dialogs are append-only, never rewritten, pruned or deleted, including by
Nano. Revisions are not dialogs: a dialog's record is its store row and blob (D76, port
with append and read only). A `memory_revisions` row is a history copy of the
`memories` projection, and the S2 strip already emptied the current copy with Nano's go
(D219). The strip removes no dialog text that the store does not hold byte for byte.
**Recommended reading: revision text is a projection copy, so stripping it is allowed
once the coverage check passes.** This touches a `[stated]` rule, so it is Nano's call
(open question 1). If he reads it the other way, option b cannot run and the answer
falls back to option a (leave it).

## Build

- **Port:** two narrow operations on `HistoryStore` (D3, public port surface):
  `blank_revision_text(memory_id, revision_id, stamp)` and its inverse
  `restore_revision_text(memory_id, revision_id, text, expected_hash)`, which writes
  text into an existing revision row only if that row is blank and carries this
  operation's stamp, and the text hashes to `expected_hash`. Both have a round-trip
  conformance test (blank, restore, identical row; refuse on foreign stamp or wrong
  hash). The existing `restore` updates the live memory and refuses dialog rows, so it
  cannot do this and is not used.
- **Dry run** (`dialogs strip-revisions`, read-only): counts per class above, bytes
  freed, refusals by revision id, and an **approved inventory**: one line per revision
  to blank with revision id, memory id, sha256 and byte length of its text, the covering
  blob's `body_hash`, and the class (`equal` / `prefix`). `inventory_digest` is the
  sha256 of that inventory, sorted by revision id. Nothing is derived from the rows that
  happen to be non-blank later.
- **Apply** (`--apply --inventory-digest <hex>`): refuses outside primary, on any refusal,
  on a missing free-space or backup preflight, and on an inventory digest other than the
  approved one, before any write.
  - *Preflight:* free space at least the database size plus the backup, checked against
    the volume (hive was 99% full on 2026-12-25), and a backup taken and verified (opens,
    row counts match, hashes of the inventory's revisions match) as `pre-revstrip-<op>`.
    A failed preflight refuses; nothing is written.
  - *Durable state:* the approved inventory is written once, immutable, beside the store
    with an operation id (`revstrip-<op>.inventory`), and a `revstrip-<op>.state` file
    records each committed batch (last revision id and count). Blanking is batches of one
    transaction each; inside it every revision is reread and rechecked against the
    inventory (hash, length, covering blob hash) before it is blanked. Each blanked
    revision is stamped with the operation id, `text_hash` and `text_bytes`. The stamp
    goes in the revision's `metadata`. If that metadata is not a JSON object, or already
    holds any stamp key (`revstrip_op`, `text_hash`, `text_bytes`), the dry run refuses it
    and the strip never modifies it; the original metadata is otherwise preserved
    key for key.
  - *Restart:* a rerun reads the stored inventory, not a fresh dry run, and reconciles it
    with the rows: each is either still original (hash matches the inventory), or
    blanked with a stamp for this operation (stamp matches the inventory), or neither.
    Neither (replaced, edited, or a stamp from another operation) refuses the run and
    reports the ids. A new digest never reauthorises an old run: a changed source needs a
    new dry run, a new report and a new typed go.
  - *Done:* no inventory revision holds text, every stamp matches, every covering blob
    still hashes to its `body_hash`. On an uncertain end (crash, timeout, unreadable
    state) the backup is kept and the run is reported incomplete, never cleaned up.
- **Way back:** `restore-revisions --op <id>` rewrites each blanked revision of that
  operation from its covering blob (for a `prefix` revision, the first `text_bytes`
  bytes), accepted only when the result hashes to the stamped `text_hash`. It uses the
  stored inventory, so it needs no backup. Revisions stamped by another operation are
  not touched.
- **Reclaim space:** SQLite does not shrink on `UPDATE`. `VACUUM` is a separate step and
  a separate owner go. It builds a temporary copy and journals the change, so it can need
  up to twice the original database file size in free space
  ([SQLite: how VACUUM works](https://www.sqlite.org/lang_vacuum.html#how_vacuum_works)).
  It has its own preflight, distinct from the backup and strip preflights: measure the
  free space of the actual volume holding the database and its temp directory, require
  2x the database size plus headroom (default 10%), and refuse otherwise. Hive was 99%
  full on 2026-12-25, so the preflight may refuse until space is freed.

## Tests

Happy path; the restore fixture includes revisions whose metadata already holds a stamp
key or is not an object (refused before any change) and checks the restored row is
identical in content *and* metadata; restart after a committed batch reconciles from the stored inventory and
refuses a replaced or foreign-stamped revision; low free space refuses before any
write; unverifiable backup refuses; revision not covered (`other`) refuses the whole run; missing or corrupt
blob refuses; digest mismatch refuses before backup; rerun after partial failure; restore
returns identical text; the port conformance test on SQLite; a non-dialog revision is
never touched.

## Run plan (hive, Nano's typed go naming hive)

Dry run on a scratch copy first; report to Nano; then apply with a fresh backup; then
`dialogs check --full`, then `VACUUM` as its own go. Host prompt goes to project files.

## Open questions for Nano

1. Is revision text a projection copy rather than "a dialog" under D13 / D80? Recommended: yes.
2. Does a `prefix` revision count as covered? Recommended: yes. If not, only `equal` ones
   are stripped and the rest stay.
3. `VACUUM` straight after the strip, or later when disk allows? Recommended: after, as a
   separate go.
