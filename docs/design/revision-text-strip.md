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

- **Port:** `HistoryStore::blank_revision_text(memory_id, revision_id, stamp)` with a
  conformance test (D3, public port surface). The port has no other way to change a
  revision; `restore` writes the tracked columns of a live row, not history.
- **Dry run** (`dialogs strip-revisions`, read-only): counts per class above, bytes
  freed, refusals by revision id, and a `revision_digest` over the sorted
  (revision id, sha256 of its text) of the revisions to blank, like S2's `strip_digest`.
- **Apply** (`--apply --digest <hex>`): refuses outside primary, on any refusal, and on a
  digest other than the approved one, before any write. Takes an engine backup
  (`pre-revstrip-<time>`), blanks in batches of one transaction each, rereading and
  rechecking each revision inside its transaction. A failure rolls its batch back and
  stops; a rerun skips blanked ones. Afterwards no planned revision holds text and every
  blob still hashes to its `body_hash`.
- **Way back:** `restore-revisions` rewrites each blanked revision from its blob (for a
  `prefix` revision, the first N bytes, N recorded in the stamp), checked against the
  recorded text hash. Needs the stamp to carry `text_hash` and `text_bytes`.
- **Reclaim space:** SQLite does not shrink on `UPDATE`. A `VACUUM` is a separate step in
  the runbook (needs free disk of about the database size; hive disk was 99% on
  2026-12-25).

## Tests

Happy path; revision not covered (`other`) refuses the whole run; missing or corrupt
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
