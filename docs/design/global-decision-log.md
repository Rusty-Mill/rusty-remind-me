# One global log for decisions and questions

Status: design, 2026-12-02, card #1673. Option A adopted by Nano and recorded
as D205 (2026-12-02); the approval covers only what D205 lists. D207 answers
Q57; D208 records the build defaults from the EGM review. D209 answers Q58
and D210 answers Q59. Built by card #1674 (ADR-0041); nothing renumbered.
Home decided by Nano on 2026-12-02: remind-me holds the log, and Mill Board
and every repo's DECISIONS.md are generated views of it (keeps D36).

## Why

A D-number means different things in different places. "D44" exists in
Apprentice AI, Let Em Loose, Millwright, mux, rusty_term and this pack. Inside
one project, parallel writers picked numbers by hand and collided: about 20
renumber commits in Let Em Loose since 2026-11-01, and D174 to D179 and D175 to
D180 here. Two per-project fixes exist:

- remind-me D192/D193 (PR #465, merged 2026-12-01; live deploy not confirmed): `decision_ref:
  "next"` takes the project's next D-number in the write's transaction.
- LEL stamp (rusty_mill PR #2011, 2026-11-30): pending `D~key` entries are
  numbered at merge.

Both stop collisions inside a project. Neither makes a number mean one thing
across projects, which was Nano's intent: one sequence, like Mill Board card numbers.

Questions have the same problem. "Q14" is open in Apprentice AI (no question
text was findable in remind-me; Apprentice AI keeps its questions in its own
repo's OPEN_QUESTIONS.md and writes decisions with the number only in the
content, category `general`) and answered in Ai Env Manager (D37). Per-repo Q
lists reach Q113 (rusty_term).

## Proposal

### 1. One decision sequence, assigned by the server only

- A new decision gets the next global number, `D1001`, `D1002`, and so on, from
  `remind_me_add` with `decision_ref: "next"`. The number is the same whichever
  project the decision belongs to.
- The highest legacy number today is D443 (rusty_term). Starting at D1001 puts
  every global number above every legacy one, so a reader can tell them apart
  by size alone.
  Before cutover, one read-only check covers both logs: no legacy `D<n>` or
  `Q<n>` has reached 1001. It reads remind-me (`decision_ref`, `question_ref`,
  the legacy `decision_id` and `decision` keys, and refs defined in content as
  `defined_ref` reads them) and a listed set of pack files (this repo's
  `docs/handoff/`, rusty_mill `docs/projects/*/handoff/`, and any other repo
  the check is given). If either log has reached 1001, cutover stops (see
  Risks).
- Allocation is D193's transaction with the scan widened from one project to
  every project (D208 (1)): `next = max(START - 1, highest n held by any row in
  any project, in any state) + 1`, with `START = 1001` as one named constant per
  log (`D` and `Q`). So a store holding only legacy D443 issues D1001, and an
  empty store issues D1001. The scan counts every row holding a global ref,
  whatever its `memory_type`, so a retype by any path cannot release a number.
  D199 (parsed comparison, overflow refusal) and D196 (a hard-deleted number
  can be reissued) carry over unchanged. Q49 stays open: a high-water mark is
  new stored state, a separate D3 ask. Until then D196 applies across the whole
  global sequence.
- `next` is the only path that issues a number. Any write that would give a
  row a `decision_ref` or `question_ref` ≥ 1001 it did not hold before is
  refused, on any `memory_type`, free or not, compared by parsed number with
  any suffix (`D1001b` too). One store-free guard does this and every write
  path calls it: `PreparedAdd::new` (add, import, distill), `write_update`,
  `reclassify_memories` and each `decisions normalize` step (D208 (2)).
  `decisions normalize` never proposes `add_ref` or `retype` for a ref ≥ 1001,
  and `--rename-duplicates` never mints a suffixed global ref.
- One path may write a number that was already issued: `decisions import`,
  when it re-imports a generated file. Issuance is proven by the store, not the
  file: `plan_import` must match the row, by parsed ref (D199), to exactly one
  stored decision in the same project that already holds that ref. Such a row
  can only be `unchanged`, `fill` or `changed`; apply only fills missing
  metadata keys (D183) and never creates a number. Any other D≥1001 in the file
  goes to `conflicts` as "global number not issued by the server". Who runs the
  import is not restricted further: the store match is the proof (D208 (3);
  D205 (3)'s "Nano's CLI, D21" is logged as Q60).
- After cutover any writer may use `next` and gets a global number, which a
  hand-written pack may cite. A number a writer picks by hand stays below 1001
  and is checked per project as today. The `--check` of a generated pack fails
  on any difference, so it catches a hand-added row.
- Slug refs (Millwright `entry-rule`) and dated refs (mux) stay legacy-style
  and outside the sequence, as D193 (1) already leaves them. New Millwright and
  mux decisions take a global number when their packs switch.

### 2. A question log on the same pattern

- A question is a memory with `memory_type: question`, numbered `Q1001` up by
  `metadata.question_ref: "next"`, with the same allocator (its own `START`) and
  the same guard. `question_ref: "next"` on any other type is refused, as
  `decision_ref: "next"` on a non-decision is.
- It is open until a decision answers it. The decision names it in
  `metadata.answers` (`["Q1004"]`), so the link lives on the decision's side, as
  card links do (D195). An unanswered question can also be resolved
  `abandoned`.
- Required on write: content (the question itself), project, and `blocking`
  (`y` or `n`). That closes the Apprentice AI Q14 gap: a numbered question
  without text can't be stored. Tag and source are not required on a question.
- The highest legacy question number is Q113 (rusty_term).

**Question record** (D208 (4)):

- Metadata: `question_ref` (string), `blocking` (`"y"` or `"n"`; a bool is
  normalised to it), and optional `options`, `interim`, `recommend` and
  `asked_by` (strings), which the questions template renders.
- Outcomes: only `abandoned` (`tracks_outcome` includes `question`). Its state
  is derived, never stored: *answered* while a live decision (§6) lists it in
  `answers`, *abandoned* when resolved so, otherwise *open*. If the answering
  decision stops being live, the question reads as open again; nothing is
  written.
- `answers`: an entry ≥ 1001 must name an existing question row, or the write
  is refused. Any other entry is a legacy question, stored as written: a bare
  `Q49` means Q49 of the decision's own project, and `"<project> Q<n>"` names
  another project's. Legacy questions are closed in their hand-written files,
  as today.
- Of D205 (5)'s checks, a numbered question gets the registry resolution of
  its project; tag and source are decision checks and do not apply (QA.md §
  Surface).
- Questions have no import. A generated OPEN_QUESTIONS.md is one-way.

### 3. Legacy numbers bridge, never renumber

- Every existing decision and question keeps its number as written. A legacy
  number is cited with its project: "rusty_term D44", "Apprentice AI Q14". A
  bare `D<n>` or `Q<n>` with n ≥ 1001 is global.
- No row is rewritten by this change. The legacy number stays in `decision_ref`; the project
  field already qualifies it.
- A later, optional backfill could give live legacy decisions a global number
  and keep the old one in `metadata.legacy_ref`. That is a data migration (D3,
  D30): dry-run first, Nano runs it. It is not needed for the log to work.
- Cross-references inside legacy text ("per D44") stay as they are. New text
  cites global numbers, or the qualified form for legacy ones.

### 4. Generated views

- A repo's DECISIONS.md stays a `--project` export (D36, D182). Its D column
  shows the number as stored, so global and legacy rows sit in one table,
  ordered by number. The header adds one line: "D1001 and up are global; lower
  numbers are this project's legacy numbers."
- OPEN_QUESTIONS.md becomes a second template, `--template questions`, on the
  same export. Hand-written question files keep working until each pack
  switches, one pack at a time, as D179 does for decisions. It lists open
  questions as `- [ ] Q1004 (2026-12-03, y): <content> — options: … interim: …
  recommend: …` (empty parts left out), then answered ones as
  `- [x] Q1004 → D1010` and abandoned ones as `- [x] Q1004 → abandoned`.
- The JSONL form of `decisions` is a third template value, `decisions_jsonl`,
  so `format` keeps its meaning (D208 (5)). Like every template it takes one
  `--project`; jev loops over registry projects. One object per non-sensitive,
  non-quarantined decision row, non-live rows included with `live: false`:
  number, project, date (the `event_day` rule the markdown view uses), title
  (`metadata.title` or null), content, rationale, tag, live, outcome,
  superseded_by, answers.
- Which rows a `--project` export selects is unchanged: the stored project,
  ASCII case ignored. Numbered rows carry the canonical name, so a pack whose
  legacy rows sit under another spelling would show only one set. So such a
  pack takes global numbers only after its spelling is folded with the
  dry-run-first D83 `--fold`, which Nano runs (D30); the export does not
  resolve aliases (D210, Nano answering Q59).
- Mill Board shows a card's governing decisions by D195's `card-<n>` tag
  search. That view is rusty_mill work.
- The order in which other packs switch is a Millwright sequencing question,
  not part of this note.

### 5. What happens to D192/D193 and the LEL stamp

- **D192/D193:** kept, with one change: `next` allocates globally instead of
  per project. Any number `next` issues per project before cutover is below
  D1001 and is a legacy number like any other, so nothing issued needs to move
  whether or not #465 is deployed first. This supersedes
  D192's "the project's next D-number" and D193 (3)/(4)'s per-project scan; the
  taken-number refusal, normalisation and transaction stand.
- **LEL stamp** (proposed to the Let Em Loose expert; the decision is
  theirs): stays until the Let Em Loose pack moves to a generated
  DECISIONS.md (the D179 sequence). Then a decision is written to remind-me with
  `next` when it is made, and the `D~key` placeholder and the merge-time stamp
  retire. Until then LEL numbers are legacy numbers like any other.

### 6. Write checks

On a numbered write (`next`, or the import of an already-issued number), in
this order (D205 (5), D208 (6)):

1. Normalise `tag` and `source` as D193 does, so `[Stated]` passes as
   `stated`.
2. Resolve `project` through the registry (ADR-0027, name or alias) to its
   canonical name; an unregistered project is refused with "register <p>
   first: `remind_me_project` needs a claim with cited evidence, confirmed by
   a person". This supersedes D193 (5)'s "project is not respelled", for
   numbered writes only. Questions get this check too.
3. Decisions only: `rationale` is required (already), `tag` must be stated,
   default or agreed, and `source` must be a non-empty string. This supersedes
   D193 (5)'s "any value is kept, none refused" for numbered writes. A decision
   with a legacy ref, or no ref, is not validated.

**Live** predicate: a decision is live when it is not deleted, has no
`superseded_by`, and its outcome is not `superseded`, `reverted` or
`abandoned`. `done` and `carded` mean it was carried out and stay live. An
unlinked `superseded` row is therefore not live, so jev drops it even before it
is linked; a dry-run pass lists those rows for Nano to link or leave (Q56).
Linking across a project spelling needs the D83 fold first, and cross-project
supersession stays refused (D187 (2), Q54). In the import, a link to a D≥1001
target resolves globally; a target in another project is reported as
`ambiguous`, not applied.

These checks run again when a row holding a global ref is updated, on the
resulting row and in the same order (questions get the registry check only).
The reclassify tools (`remind_me_reclassify`, `remind_me_reclassify_batch`,
REST `/api/memories/bulk/reclassify`) refuse to retype a row holding a global
ref, as update does (D207). Legacy-ref and ref-less rows keep today's
behaviour. Both are new refusals on public tools, approved under D3 and D17 by
D209 (Nano, answering Q58). The scan in §1 keeps the number reserved
regardless.

## What rusty_jev gets

jev should read the log directly, with no hand-built extract.

| jev gap | How the log closes it |
|---|---|
| Supersession not marked: 1 of 1,789 builder records flagged; resolve set only an outcome | `remind_me_resolve` now takes `superseded_by` (D186–D189, PR #462 on main). The log adds one **live** predicate: a decision is live when it is not deleted, has no `superseded_by`, and its outcome is not `superseded`, `reverted` or `abandoned`. `done` and `carded` mean it was carried out and stay live. An unlinked `superseded` row is therefore not live, so jev drops it even before it is linked; a dry-run pass lists those rows for Nano to link or leave. Linking across a project spelling needs the D83 fold first, and cross-project supersession stays refused (D187 (2)); widening that is a separate open question. |
| Project spelling varies (`rusty-remind-me`, `rusty_remind_me`) | Numbered writes store the canonical project (§6). Existing rows become canonical only after Nano runs D83 `--fold` (D30); until then jev resolves project names through the registry when reading. |
| No machine-readable view | The `decisions_jsonl` template (§4). jev reads it per project. |
| Recalls, status updates and button labels saved as decisions | A number does not fix this. The log validates shape on write, not meaning (§6). Content that is only a tap label or a status line still passes, so the existing retype pass (D32) stays the cleanup, and the expert stays the one writer of pack decisions. |

## Alternatives

| Option | Verdict |
|---|---|
| **A. Global sequence from D1001, legacy kept and qualified** | **Adopted (D205, D207, D209, D210; build defaults D208).** A number issued from now on is never issued twice while its row exists: update keeps an issued ref and kind (D207), the scan counts every row holding one, and only a hard delete releases one (Q49); no row rewritten; small change to code already merged. |
| B. Keep per-project numbers and require the project prefix everywhere ("LEL-D44") | Unique, and no code change, but it is not one sequence, and every writer has to remember the prefix. It leaves the problem Nano asked to end. |
| C. One global sequence from D1, renumbering every legacy decision | Clean numbers, but rewrites thousands of rows and breaks every existing citation in PRs, cards, commits and prompts. A large data migration. |
| D. Mill Board as the log | Rejected: reverses D36 and Nano's 2026-12-02 call. |

## Risks and rollback

- **A legacy project reaches D1001 or Q1001 before cutover.** The
  pre-cutover check refuses to switch; raise that log's `START` (10001)
  instead. The import and normalise grammar (`is_d_ref`) is widened to any
  digit run first, so D10000 and up round-trip (D208 (7)).
- **Old and new numbers look alike.** "D44" with no project is ambiguous for
  legacy rows. Mitigation: the generated header line, and the expert cites
  legacy numbers qualified.
- **Hard delete reissues a number** (D196, Q49). Same risk as today. So the
  guarantee is narrower than "one number, one meaning forever": a number is
  never issued twice while its row exists. Permanent
  non-reuse after a hard delete is a separate decision (Q49), not part of this
  one.
- **Ordinary edits could release a number** (closed by D207 and D208). The
  allocator as merged counts only rows of type `decision` (or `question`) that hold a global ref,
  so an update that dropped the ref or retyped the row would take the number
  out of the scan and let `next` issue it again. The scan now counts every
  row holding a global ref, whatever its type (§1), and D207 (Nano, answering Q57)
  keeps an issued global ref and its row's kind through every
  `remind_me_update`, for both logs: an update that replaces `metadata`
  without the ref keeps the stored ref, and an update that clears it or
  retypes a numbered row is refused. Legacy refs (below 1001) and ref-less
  rows keep today's update behaviour. This is an update behaviour change,
  approved under D3 by D207.
- **Refusing an unregistered project** blocks a first decision in a new
  project. The refusal names the fix: a `remind_me_project` claim with cited
  evidence, which a person confirms (ADR-0027).
- **Two stores issuing numbers.** Allocation is per store. Today no sync
  transport exists (ADR-0032 phase 1), so only the host store issues numbers.
  Sync phase 2 needs a node-safe allocator before two stores both take `next`.
- **New `question` memory type and `answers` key** are additive API changes
  under D3 and D17.
- **Rollback is a pause, not a revert.** A plain revert would bring back the
  per-project allocator, which would issue D1001 and up in every project and
  break the ceiling. The supported path is a forward change that pauses global
  allocation: with `REMIND_ME_GLOBAL_REFS=paused`, read where `next` is
  settled, `next` is refused with "global numbering is paused; save without
  a ref", while the refusal of explicit D≥1001 and Q≥1001 on ordinary writes
  stays in force. Decisions and questions can still be saved without a number;
  numbering them after allocation resumes needs `next` on update, which is
  open as Q48. The per-project
  allocator is not restored. Rows already written, question rows included, stay
  readable (`memory_type` is a string), so no data needs undoing.

## Build notes for #1674

Three PRs, each with its tests; the first writes the ADR D205 asks for.

1. Allocator, floor and guard (§1, §6).
2. Question kind and `answers` (§2).
3. Templates (§4).

| File | Change |
|---|---|
| `remind_me_core/src/decision_ref.rs` | global scan over every type, `START` floor per log, `Q` refs, the guard, pause switch |
| `remind_me_core/src/decisions_log.rs` | `ref_number` takes a prefix; header line; `questions` and `decisions_jsonl` renderers |
| `remind_me_core/src/kinds.rs`, `vitality.rs` | `Question` kind in `ALL`, `validate_metadata`, `tracks_outcome`, decay and weight |
| `remind_me_core/src/db/queries.rs` | guard in `PreparedAdd::new`, `write_update`, `reclassify_memories`; registry resolve in the add transaction; `write_update` keeps an issued ref and kind (D207) and re-runs the §6 checks on a row holding a global ref; `reclassify_memories` refuses to retype such a row (D209) |
| `remind_me_core/src/decisions_backfill.rs` | `is_d_ref` any width; D≥1001 to `conflicts`; parsed ref match; normalise skips global refs; global link targets |
| `remind_me_core/src/export.rs`, MCP export schema, CLI export usage | `questions` and `decisions_jsonl` template values |
| `remind_me_mcp/src/lib.rs` | `question` in the add and search `memory_type` enums |
| tests | legacy D443 only gives D1001; legacy D999 plus D1001 gives D1002; empty store gives D1001; overflow refusal; each write path refused (add, import, update, reclassify, normalise, `--rename-duplicates`); a retyped global row still blocks reuse; reclassify (MCP single, batch and REST bulk) refuses to retype a global-ref row and leaves legacy rows alone; an update of a global-ref row to an unregistered project, a tag outside stated/default/agreed or an empty source is refused; D10001 round trip; pause message |
| `docs/adr/` | the ADR |

Replaces the test `next_in_an_empty_project_is_d1`.

## Decision (D205)

Recorded as D205, 2026-12-02. The text below is what Nano was asked and
approved; it is not widened by anything added to this note afterwards.

Adopt option A: one global sequence for decisions and questions, starting at
D1001 and Q1001, assigned only by `remind_me_add` with `next`, with legacy
numbers kept and cited with their project.

Approving it confirms the 2026-12-02 call that remind-me holds the global
decision and question log, and covers these changes under D3 and D17:
`memory_type` gains `question`; the export `template` gains `questions` and a
JSONL form of `decisions`; `next` allocates globally (supersedes D192's
"project's next" and D193 (3)/(4)'s per-project scan); `next` resolves the
project to its canonical name and refuses an unregistered project, a tag
outside stated/default/agreed, and an empty source (supersedes D193 (5) for
numbered writes); explicit D≥1001 and Q≥1001 are refused on ordinary writes
and accepted only by `decisions import` for a row already holding them;
rollback is a pause of `next`, not a revert. The optional legacy backfill, any `--fold` run, Q49's
high-water mark, cross-project supersession, the LEL stamp and the order in
which packs switch stay separate.
