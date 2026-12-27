# Real links between dialogs, questions, decisions and related records (card #1910)

2026-12-26 · main @ `27e89e1` · design only. No code, backfill or deletion until Nano
approves (D3). Read with [kind-tables.md](kind-tables.md) (#1753).

## Problem

Nano (2026-12-21): every record should reference its original dialog; questions and
decisions should link both ways; related records should be linked. Today:

| Link | Stored as | Weakness |
|---|---|---|
| decision answers question | `metadata.answers` (a list of Q numbers) | scan of live rows (`questions_log::answering`); an unknown or ambiguous number answers nothing |
| question's answering decisions | none; derived by that scan | one-way |
| record to source dialog | `source_capture_id` column on distilled rows, `source` text, or nothing | not set by `add`; not checked; absent on most decisions |
| supersession | `superseded_by` column | one kind of "replaced by" only |
| anything else | tags and prose | not queryable |

The trigger: an `add` of a decision about Q1048 was refused because `question_ref` only
issues a new number. There was no field to say "this answers Q1048".

## Recommendation: one `links` edge table

`links(id, from_id, rel, to_id, created_at, written_by, note)` with `UNIQUE (from_id,
rel, to_id)` and indexes on `(from_id, rel)` and `(to_id, rel)`. Ids are memory ids or
dialog ids; the store check on write refuses an id that exists nowhere. It works over
`memories` today and over the kind tables of #1753 later, because it names ids, not
tables. It is a SQLite table in the main store (a schema change: D3, Nano's go).

| `rel` | From to | Meaning | Reverse shown as |
|---|---|---|---|
| `from_dialog` | any record to dialog | where it came from (one or more) | `dialog_of` |
| `answers` | decision to question | the decision answers it | `answered_by` |
| `supersedes` | record to same-kind record | replaces it | `superseded_by` |
| `derived_from` | record to record | distilled from | `source_of` |
| `relates_to` | any to any | loose association | `relates_to` |

Two-way lookup is one indexed query on either end. The reverse name is shown, not
stored, so there is one row per link and nothing to keep in step.

`superseded_by` and `metadata.answers` stay as they are (existing readers, the
generated packs). The write path mirrors them into `links`, and `links` is the one the new
tools read. A later PR can retire the duplicates once nothing reads them.

## Write time

- `remind_me_add` and `remind_me_update` take `links: [{rel, to}]` plus the shorthand
  `answers: ["Q1048"]` and `source_dialog: "<dialog id>"`. Q and D numbers resolve to
  ids at write time. An unknown number, or one that matches two rows, is refused with the
  reason (no silent skip).
- `question_ref` is unchanged: it issues numbers. Answering is `answers`.
- Captures stamp `from_dialog` on every memory they distil, so provenance is automatic
  for new rows.
- **One canonical link transaction.** Add, replace, remove and supersede are one
  function in one store transaction that also updates the mirrors (`superseded_by`,
  `metadata.answers`) and checks both endpoints exist and are visible to the writer. A
  mirror and its `links` row commit together or not at all; a parity check in `store
  check` reports any drift. `remind_me_update` with `links` replaces only the `rel`s it
  names; `supersedes` follows the existing supersession rules.

## Privacy and visibility

A link is shown only when **both** endpoints are visible to the caller, in every path:
`get` (`links` and `linked_from`), search and its `linked_to` / `linked_from` filters,
exports, and counts. Visibility means the same gates as the record itself: sensitive,
quarantine and project grants (D175, D202). A link to a hidden endpoint is omitted, not
masked: no id, number, title, `note`, existence flag or count reveals it, and a filter
on a hidden endpoint returns the same as one on an unknown id. `note` and the one-line
title are built only from endpoints the caller may read. Tests cover each direction,
the filters and counts, each gate and a project grant.

## Startup and old snapshots

`links` is created by the usual `CREATE TABLE IF NOT EXISTS` on any writable open, so an
existing store gains an empty table and keeps every row. A read-only node (an immutable
snapshot, `verify_schema`) refuses a store that lacks the table and cannot create it:
a complete snapshot taken before this change therefore fails to open read-only until it
has been opened writable once. That refusal is the intended fail-closed fence; it is not
weakened. It changes no byte and leaves no `-wal`, `-shm` or `-journal`. A test
(`a_pre_links_snapshot_is_refused_read_only_then_upgraded_by_a_writable_open`) covers
refusal, the writable upgrade keeping rows, and the read-only reopen afterwards.

## Read and export

- `remind_me_get` returns `links` and `linked_from` with each target's kind, number and a
  one-line title. Search can filter `linked_to` / `linked_from`.
- **Public exports (D1201):** generated decision and question files drop source
  pointers. `from_dialog` and `derived_from` links are never rendered there. `answers`
  and `supersedes` render by number only, as they do now (D1202). A test checks a
  `from_dialog` id never reaches a generated file.

## Backfill

Dry run first, read-only, per rel: from `metadata.answers` (resolved by number),
`superseded_by`, `source_capture_id`, and `capture_id` on summaries. Report counts, rows
that would be ambiguous or dangling, and a digest. Apply takes a backup, is one
transaction per batch, idempotent by the unique key, and refuses the lot on a dangling
target. Dialogs are only ever the target of a link, never changed (D13, D80). Each backfill
run keeps an insertion ledger: a `link_backfill_ledger(op, link_id)` row is written in
the same transaction as each batch, and only for edges that batch actually inserted. An
edge that already existed (the unique key makes the insert a no-op) is never in the
ledger, so a partial run or a rerun cannot make undo claim a preexisting link. `links backfill --undo <op>` removes only rows on that receipt that are still
unchanged (same `rel`, ends and `note`, and never edited or re-added by a writer since);
preexisting links and later edits stay, and anything it skips is reported.
Runs on hive only on Nano's typed go.

## Interaction with #1753

If kind tables land, `decision_answers` becomes the `answers` rows of `links` (or a view
over them); nothing else changes. Doing links first does not block #1753 and makes its
migration smaller. Recommended order: this, then #1753.

## Open questions for Nano

1. One generic `links` table (recommended) or typed columns on each kind table later?
2. Is the rel vocabulary above enough, or should `relates_to` be left out until needed?
3. Should `from_dialog` be required on every new decision and question (refuse without
   it), or optional with a warning? Recommended: optional, stamped automatically by
   captures; requiring it would block hand-added rows.
4. Keep mirroring `superseded_by` and `metadata.answers` for now (recommended), or
   retire them in the same migration?
