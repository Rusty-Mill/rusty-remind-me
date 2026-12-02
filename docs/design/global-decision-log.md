# One global log for decisions and questions

Status: design, 2026-12-02, card #1673. Option A adopted by Nano and recorded
as D205 (2026-12-02); the approval covers only what D205 lists. Nothing built,
nothing renumbered.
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
  by size alone. The highest legacy question number is Q113 (rusty_term).
  Before cutover, one check covers both logs: no legacy `D<n>` or `Q<n>`, in
  remind-me or in any repo's decisions or questions file, has reached 1001. If
  either has, cutover stops (see Risks).
- Allocation is D193's transaction with the scan widened from one project to
  every decision: highest global `D<n>` held by any decision row, in any state,
  plus 1. D199 (parsed comparison, overflow refusal) and D196 (a hard-deleted
  number can be reissued) carry over unchanged. Q49 stays open: a high-water
  mark is new stored state, a separate D3 ask. Until then D196 applies across
  the whole global sequence.
- `next` is the only path that issues a number. On an ordinary write (MCP or
  REST `remind_me_add`, `remind_me_update`), an explicit `D<n>` or `Q<n>` with
  n ≥ 1001 is always refused, free or not.
- One trusted path may write a number that was already issued: `decisions
  import`, run by Nano's own CLI process (D21), when it re-imports a generated
  file. Issuance is proven by the store, not the file: the row must name a
  memory id that exists and already holds that same ref in the same project.
  The import then updates that row and never creates a new number; any other
  D≥1001 in the file is refused. Every write that carries a D≥1001, on either
  path, passes the same shape checks as `next`.
- Until a pack switches to a generated DECISIONS.md, its writers stay below
  D1001. The `--check` of a generated pack, and the import, refuse a
  hand-written D≥1001 that the server did not issue.
- Slug refs (Millwright `entry-rule`) and dated refs (mux) stay legacy-style
  and outside the sequence, as D193 (1) already leaves them. New Millwright and
  mux decisions take a global number when their packs switch.

### 2. A question log on the same pattern

- A question is a memory with `memory_type: question`, numbered `Q1001` up by
  `metadata.question_ref: "next"`, with the same allocator and the same rules.
- It is open until a decision answers it. The decision names it in
  `metadata.answers` (`["Q1004"]`), so the link lives on the decision's side, as
  card links do (D195). An unanswered question can also be resolved
  `abandoned`.
- Required on write: content (the question itself), project, and `blocking`
  (`y` or `n`). That closes the Apprentice AI Q14 gap: a numbered question
  without text can't be stored. Tag and source are not required on a question.

### 3. Legacy numbers bridge, never renumber

- Every existing decision and question keeps its number as written. A legacy
  number is cited with its project: "rusty_term D44", "Apprentice AI Q14". A
  bare `D<n>` or `Q<n>` with n ≥ 1001 is global.
- No row is rewritten. The legacy number stays in `decision_ref`; the project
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
  switches, one pack at a time, as D179 does for decisions.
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

## What rusty_jev gets

jev should read the log directly, with no hand-built extract.

| jev gap | How the log closes it |
|---|---|
| Supersession not marked: 1 of 1,789 builder records flagged; resolve set only an outcome | `remind_me_resolve` now takes `superseded_by` (D186–D189, PR #462 on main). The log adds one **live** predicate: a decision is live when it is not deleted, has no `superseded_by`, and its outcome is not `superseded`, `reverted` or `abandoned`. `done` and `carded` mean it was carried out and stay live. An unlinked `superseded` row is therefore not live, so jev drops it even before it is linked; a dry-run pass lists those rows for Nano to link or leave. Linking across a project spelling needs the D83 fold first, and cross-project supersession stays refused (D187 (2)); widening that is a separate open question. |
| Project spelling varies (`rusty-remind-me`, `rusty_remind_me`) | On a decision or question write with `next`, `project` is resolved through the project registry (ADR-0027, name or alias) to its canonical name. An unregistered project is refused with "register <p> first". Existing rows become canonical only after Nano runs D83 `--fold` (D30); until then jev resolves project names through the registry when reading. This supersedes D193 (5)'s "project is not respelled", for numbered writes only. |
| No machine-readable view | The export already writes JSONL (`format: jsonl`) and has a `decisions` template. Add a JSONL form of that template: number, project, date, title, content, rationale, tag, live, outcome, superseded_by, answers. jev reads that file. |
| Recalls, status updates and button labels saved as decisions | A number does not fix this. The log validates shape on write, not meaning: `next` requires rationale (already required), a canonical project, `tag` (stated, default or agreed) and a non-empty `source`. This supersedes D193 (5)'s "any value is kept, none refused" for writes that carry a global number (`next`, or an import of an already-issued one). A decision with a legacy ref, or no ref, is not validated. Content that is only a tap label or a status line still passes, so the existing retype pass (D32) stays the cleanup, and the expert stays the one writer of pack decisions. |

## Alternatives

| Option | Verdict |
|---|---|
| **A. Global sequence from D1001, legacy kept and qualified** | **Adopted (D205, D207).** A number issued from now on is never issued twice while its row exists: update keeps an issued ref and kind (D207), and only a hard delete releases one (Q49); no row rewritten; small change to code already merged. |
| B. Keep per-project numbers and require the project prefix everywhere ("LEL-D44") | Unique, and no code change, but it is not one sequence, and every writer has to remember the prefix. It leaves the problem Nano asked to end. |
| C. One global sequence from D1, renumbering every legacy decision | Clean numbers, but rewrites thousands of rows and breaks every existing citation in PRs, cards, commits and prompts. A large data migration. |
| D. Mill Board as the log | Rejected: reverses D36 and Nano's 2026-12-02 call. |

## Risks and rollback

- **A legacy project reaches D1001 or Q1001 before cutover.** The
  pre-cutover check refuses to switch; raise that log's start (10001)
  instead.
- **Old and new numbers look alike.** "D44" with no project is ambiguous for
  legacy rows. Mitigation: the generated header line, and the expert cites
  legacy numbers qualified.
- **Hard delete reissues a number** (D196, Q49). Same risk as today. So the
  guarantee is narrower than "one number, one meaning forever": a number is
  never issued twice while its row exists. Permanent
  non-reuse after a hard delete is a separate decision (Q49), not part of this
  one.
- **Ordinary edits could release a number** (closed by D207). The allocator
  counts only rows of type `decision` (or `question`) that hold a global ref,
  so an update that dropped the ref or retyped the row would take the number
  out of the scan and let `next` issue it again. D207 (Nano, answering Q57)
  keeps an issued global ref and its row's kind through every
  `remind_me_update`, for both logs: an update that replaces `metadata`
  without the ref keeps the stored ref, and an update that clears it or
  retypes a numbered row is refused. Legacy refs (below 1001) and ref-less
  rows keep today's update behaviour. This is an update behaviour change,
  approved under D3 by D207.
- **Refusing an unregistered project** blocks a first decision in a new
  project. The refusal names the fix; registering is one call.
- **New `question` memory type and `answers` key** are additive API changes
  under D3 and D17.
- **Rollback is a pause, not a revert.** A plain revert would bring back the
  per-project allocator, which would issue D1001 and up in every project and
  break the ceiling. The supported path is a forward change that pauses global
  allocation: `next` is refused with "global numbering is paused; save without
  a ref", while the refusal of explicit D≥1001 and Q≥1001 on ordinary writes
  stays in force. Decisions and questions can still be saved without a number;
  numbering them after allocation resumes needs `next` on update, which is
  open as Q48. The per-project
  allocator is not restored. Rows already written, question rows included, stay
  readable (`memory_type` is a string), so no data needs undoing.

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
