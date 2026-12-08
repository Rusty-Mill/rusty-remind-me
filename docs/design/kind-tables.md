# Own tables for decisions, questions, preferences and other kinds (card #1753)

2026-12-08 · main @ `851777e` · design only. No build, migration or row stripping until
Nano approves (D3). Builds on [sqlite-r4-migration.md](sqlite-r4-migration.md) (#1756).

## Problem

Every kind is a row in `memories` with a `memory_type`. What makes a decision or a
question *a decision or a question* lives in `metadata` JSON and tags: `decision_ref`,
`question_ref`, `answers`, `outcome`, `blocking`. So:

- a question's state is derived by loading every live question and decision and
  matching `answers` in Rust (`questions_log::answering`);
- the next number is the highest ref over every row of every type, tombstones
  included, found by a scan (`MemoryStore::ever_holding`, ADR-0041 §1); permanent
  non-reuse is still open (Q49) because a hard delete releases the number;
- the contradiction check reads decisions by type and compares in code
  (`contradictions.rs`);
- preferences, action items, blockers and learnings have no number at all.

## Recommendation

1. **Do this after R4, on SQLite.** On the engine, a new record shape is a one-way
   bincode upgrade (D3, pack traps); on SQLite it is a transactional migration.
2. **Six kind tables, one write-time index `records`**, `memories` keeps the rest
   (facts, references, insights, work logs, dead ends, unclassified).
3. **One sequence per kind**, stored as a counter, not found by scanning.

Alternative X, lighter: keep `memories` as the single row store and add 1:1 extension
tables (`decisions(id → memories.id, …)`) with typed, indexed columns. No second copy,
no drift, ranking untouched, and it fixes the scans. It does not do what the card asks
(move the kinds out of `memories`). Nano asked for own tables; X is the fallback if
the projection below proves heavy. Open question 1.

## Table shapes

Every kind table starts with the same header, so the unified layer reads them alike:

`id` (the memory id, kept), `seq` (integer, the number), `project`, `content`, `tags`,
`status` (`active|superseded|resolved|retracted`), `superseded_by` (same-kind id or
NULL), `created_at`, `updated_at`, `valid_from`, `valid_until`, `confidence`,
`sensitive`, `quarantined`, `written_by`, `client`, `capture_method`, `source`,
`metadata` (JSON, only what has no column). `UNIQUE (seq)`, indexes on
`(project, status)` and `(created_at, id)`.

| Table | Extra columns | Replaces |
|---|---|---|
| `decisions` | `tag` (stated/default/inferred), `rationale`, `rejected`, `outcome`, `review_due`, `legacy_ref` | `decision_ref` in metadata |
| `decision_answers` | `decision_id`, `question_id` (PK both) | `metadata.answers` scan |
| `questions` | `blocking`, `abandoned_at`, `legacy_ref` | `question_ref`; state still derived (below) |
| `preferences` | `scope` (`global|project|client|session`), `scope_value`, `key`, `value` | free-text preference memories, mutes (D124) |
| `action_items` | `owner`, `due`, `outcome` (`open|done|abandoned`), `card` | `memory_type=action_item` |
| `blockers` | `blocks` (ref or text), `resolved_at`, `resolution` | `memory_type=blocker` |
| `learnings` | `lesson`, `from_ref` (dialog or memory id), `applies_to` | `memory_type=learning` |

`records` (the unified layer, below) plus `sequences(kind PK, next)`.

**Questions: stored state or derived?** D208 (4) says derived, never stored. With
`decision_answers` indexed the derivation is one indexed join instead of a scan, so the
rule can stay: answered while a live decision lists it, abandoned when `abandoned_at`
is set, else open. Keep derived (recommended); a stored `state` would need a decision
to supersede D208 (4). Open question 5.

## IDs

Each kind has its own global, server-issued, never-reused sequence.

| Kind | Prefix | Example | Starts at | Why |
|---|---|---|---|---|
| decision | `D` | `D1008` | next after today's | unchanged (ADR-0041) |
| question | `Q` | `Q1004` | unchanged | unchanged |
| action item | `AI-` | `AI-1` | 1 | card's example; no legacy numbers to clear |
| preference | `PF-` | `PF-1` | 1 | `P-` reads as PR or phase |
| blocker | `BL-` | `BL-1` | 1 | |
| learning | `LN-` | `LN-1` | 1 | `L-` clashes with Let Em Loose (LEL) |

- Hyphen on the new prefixes, none on `D`/`Q`, which already appear unhyphenated in
  thousands of rows and packs. Open question 2 if Nano wants one style.
- **Issuing:** `UPDATE sequences SET next = next + 1 WHERE kind = ? RETURNING next - 1`
  inside the add's transaction. A stored high-water mark replaces `ever_holding`
  and makes non-reuse permanent, which closes Q49 as a side effect.
- **Request:** `metadata.<kind>_ref: "next"` as today (D192); the same guard refuses any
  caller-supplied number at or above the start. MCP shapes stay (D17): `remind_me_add`
  still takes `memory_type`, and `decision_ref` still reads back in `metadata`, filled
  from the column.
- **Existing rows:** decisions and questions keep their refs (`legacy_ref` holds the
  hand-written `D44`-style ones). Existing action items, blockers, learnings and
  preferences are numbered once, oldest first by `created_at, id`, in the migration's
  dry run, which lists every id and its new number for Nano before anything is written.
  The counts per kind are not known yet; the dry run reports them.

## The unified layer: `records`

A **real table written in the same transaction as the kind row**, not a view. A view
over six tables cannot own an FTS5 index or vector keys, and ranking needs both.

`records(id PK, kind, ref, project, status, superseded_by, created_at, vitality,
base_weight, decay_rate, access_count, accessed_at, sensitive, quarantined)` plus the
shared `records_fts` and the vectors table keyed by `id`. General `memories` rows get a
`records` row too, so search, ranking, vitality and `remind_me_search` filters read
`records` alone and never branch on kind.

- **Source of truth:** the kind table for content and typed fields; `records` for
  ranking state (vitality, access counts), which is not part of the record's meaning.
- **Freshness:** a store-level write (add, update, resolve, supersede, delete) takes a
  savepoint (`SqliteTables::atomic`), writes the kind row, then upserts `records`, FTS
  and vectors. They cannot drift without a crash inside the savepoint, which SQLite
  rolls back whole. `store check` rebuilds `records` from the kind tables and compares,
  as D133's rebuild check does for dialogs; `store reindex` repairs it.
- **Vitality:** the dormancy exemption for decisions, preferences and questions
  (vitality.rs:384, 4921c3c) becomes a `records.kind` test; add action items and
  blockers while open (open question 4).

## Supersession and contradiction checks

- **Supersession** is per-kind (`superseded_by` points at the same kind) and mirrored
  to `records.status`. `remind_me_resolve … superseded_by` (D186) keeps working. A
  cross-kind supersede (a decision replacing a preference) is refused, not guessed.
- **Contradictions** (`decision_conflicts`) run against `decisions` by
  `(project, status)` and its tag and subject columns instead of a type scan, with the
  same result and the same `SaveCheck` shape. The same check applies to preferences:
  two active `(scope, scope_value, key)` rows with different `value` conflict, and the
  newer supersedes the older automatically on save, reported in the add's reply.
- Ranking, `include_dormant`, `min_vitality` and the sensitive and quarantine gates
  read `records`, so a kind table cannot bypass them.

## Preferences (D1006)

I could not find D1006 in the store or the pack by search, so the card's wording is
the spec here: a **scope field**, **supersession**, and **automatic capture from any
surface**. Please point me at D1006 if it says more.

- `scope` is one of `global`, `project`, `client`, `session`; `scope_value` names the
  project, client or session. Resolution when several match: narrowest scope wins at
  read time (`session` > `client` > `project` > `global`), shown with its scope.
- **Supersession:** same `(scope, scope_value, key)` with a new `value` supersedes the
  old row, which stays readable as history.
- **Automatic capture from any surface:** the extractor that turns a capture into
  derived memories (`auto_capture`, hooks, import) may emit a preference candidate.
  Needs a rule on how sure it must be, since a wrong preference silently steers every
  agent. Recommend: auto-written with `confidence < 1`, `tag: inferred`, shown in the
  dashboard, and promoted to stated only by a person (stated-vs-inferred.md). Open
  question 3.
- Mutes (D124) are preferences with `key = mute:<target>`; they move without a tool
  change.

## Migration (reuses the dialog store's phases)

`REMIND_ME_KIND_TABLES=off|shadow|primary`, default `off`; each phase its own go.

| Mode | Write | Read |
|---|---|---|
| `off` | `memories` only | `memories` |
| `shadow` | `memories` **and** kind table plus `records`, **one SQLite transaction** | `memories` |
| `primary` | kind table plus `records` **and still `memories`** (legacy write kept) | kind tables via `records` |
| after strip | kind table plus `records` only; `memories` gets nothing for the six kinds | kind tables via `records` |

The legacy `memories` write stays on in `primary` until the strip, so a rollback to
`shadow` or `off` never reads stale rows: the old path has every write made in
`primary`. The strip is the one-way step; going back after it needs `kinds restore`
(kind tables to `memories`, verified by parity) first.

Because both land in one SQLite file this is atomic, unlike the dialogs' two files
(no store-only orphans, no reconcile).

- **Backfill:** `kinds backfill` (dry run default): counts per kind, numbers to be
  issued, anything that does not fit (`refused`, never dropped), digest passed to
  `--apply`, as `dialogs strip` does (D225).
- **Parity probe:** `kinds parity`: per kind, row counts; every id's fields equal;
  refs unique and equal to `memories`' (incl. `ever_holding`); answered state from
  `decision_answers` equals the derived scan for every question; search top-N equal on
  both reads (`ranked_apart` as in dialogs); contradiction results equal on the
  decisions' own history.
- **Primary then strip:** rows of the six kinds stay in `memories` and keep getting
  every write during the soak. Removing them is a separate go, like S2, with a
  `kinds restore` rollback built first.
- **Rollback:** before the strip, set the mode back; `memories` was kept whole.
  After it, `kinds restore --apply` first. **Acceptance test:** in `primary`, save a
  question and a decision that answers it, roll back to `off`, and read both on the
  old path: references, the `answers` link and the answered state are all intact.

## Do dialogs join the layer later?

Possibly, as `records.kind = 'dialog'` rows holding id, project, created_at and a
pointer, never the body. That would give one id space and one visibility gate, but
dialogs are append-only (D13), live in their own file and have their own FTS, so a
transaction across them is the problem the dialog store avoided. Recommend: not now.

## Build plan (after Nano's build go, and after R4 is on SQLite)

1. `sequences`, `records`, kind tables and DDL behind the port traits, with
   conformance.
2. `shadow` write path and issuing; refs guard moved onto the counter.
3. `kinds backfill` and `kinds parity`.
4. Read path (`primary`), contradiction check and `questions_log`/`decisions_log`
   exports on the tables.
5. Preference scope and supersession; capture rule.
6. Strip and restore, each its own go.

## Open questions

1. Own tables with a projection (recommended, as asked) or the lighter extension
   tables X?
2. Prefix style: `AI-1`/`PF-1`/`BL-1`/`LN-1` with `D`/`Q` unchanged, or one style?
3. Auto-captured preferences: written as `inferred` for a person to promote
   (recommended), or held as candidates until approved?
4. Do open action items and blockers join the dormancy exemption?
5. Keep a question's state derived (recommended), or store it?
6. Do `dead_end` and `work_log` stay in general `memories` (assumed here)?
7. D1006: where is its text?

## Acceptance map (card #1753)

1. Table shapes, source of truth, freshness, supersession and contradiction: above.
2. Unique prefixed id per kind on its own sequence: IDs.
3. Preferences, per D1006 as far as found: Preferences.
4. Off, shadow, primary with a parity probe: Migration.
5. Open questions listed; no build, migration or deletion without Nano's go: above.
