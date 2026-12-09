# ADR-0041: One global numbering for decisions and questions

Status: Accepted (2026-12-02; D205, Nano adopted option A; D207 to D210)
Date: 2026-12-04

Design: [docs/design/global-decision-log.md](../design/global-decision-log.md)
(card #1673). Built by card #1674.

## Context

A D-number meant different things in different places: "D44" exists in
six packs, and parallel writers inside one project collided often enough to
need about 20 renumber commits in Let Em Loose. D192/D193 stopped the
collisions inside a project, but a number still did not mean one thing
across projects. Nano's intent is one sequence, like Mill Board card
numbers, held in remind-me (D206). Questions have the same problem.

## Decision

1. **One sequence per log, assigned only by the server.** A decision
   saved with `metadata.decision_ref: "next"` gets the next global number,
   and a question saved with `metadata.question_ref: "next"` gets the next
   `Q` number. Both start at 1001 (`DECISION_START`, `QUESTION_START`, one per log), above every legacy
   number (D443 and Q113 today), so size alone tells them apart.
   `next = max(1000, highest number held by any row of any type, project or
   state, tombstones included) + 1`, read and written in the add's
   transaction (`MemoryStore::ever_holding`). A retype or resolve never
   releases a number. A hard delete in a store that doesn't sync still
   can (D196). Permanent non-reuse is Q49.
2. **One store-free guard on every write path.** `decision_ref::guard`
   refuses any write that would give a row a `decision_ref` or
   `question_ref` of 1001 or above that it did not hold before. Every type
   is covered, compared by parsed number and suffix. It runs in
   `PreparedAdd::new` (add, import, distill), `write_update`, normalise
   (`edit_for`) and the import fill. Normalise never proposes `add_ref` or
   `retype` for a global ref, and `--rename-duplicates` and `--ref-prefix`
   never touch one.
3. **The import accepts only issued numbers.** A global ref in a
   DECISIONS.md is matched by parsed ref to exactly one stored decision in
   the same project that already holds it. Then it can only be unchanged,
   filled or changed, and the fill only adds missing keys. Any other global
   ref is a conflict: "global number not issued by the server". A link to a
   global number held only in another project is reported as ambiguous and
   not applied (D187 (2), Q54). Refs of any width parse, so D10000 and up
   round-trip. The import runs as a daemon op that any holder of the daemon
   token can call, with no caller restriction; this store match is the
   safeguard (D208 (3), Q60).
4. **Numbered writes are checked** (D205 (5), D208 (6)). In order: `tag`
   and `source` are normalised. Then the project is resolved through the
   registry (ADR-0027) and stored under its canonical name, and an
   unregistered project is refused with the way to register it. Then, for
   decisions only, `tag` must be stated, default or agreed, and `source`
   must be a non-empty string. Legacy-ref and ref-less writes are not
   checked.
5. **A number survives every update** (D207, D209). An update that
   replaces `metadata` without the ref keeps the issued one. Clearing or
   changing it is refused, and so is retyping the row, whether through
   `remind_me_update` or the reclassify paths (MCP `remind_me_reclassify`,
   REST bulk reclassify). An update of a numbered row reruns the checks in
   (4) on the resulting row.
6. **Legacy numbers stay as written.** A hand-picked `D<n>` below 1001 is
   checked per project, as D193 did. Slug and dated refs are stored as
   written. No row is rewritten.
7. **Rollback is a pause, not a revert.** `REMIND_ME_GLOBAL_REFS=paused`
   refuses `next` with "global numbering is paused; save without a ref". A
   value other than `on` or `paused` also refuses `next`, naming the value.
   The guard stays in force either way. A plain revert would bring back the
   per-project allocator, which would issue D1001 and up in every project.

## Consequences

- This supersedes D192's "the project's next D-number", D193 (3)/(4)'s
  per-project scan and, for numbered writes only, D193 (5)'s "project is
  not respelled" and "any value is kept".
- A first decision in a new project needs that project registered first.
- Allocation is per store. A second store taking `next` needs a node-safe
  allocator first (ADR-0032 phase 2).
- Out of scope: legacy backfill (Q55), `--fold` and unlinked-superseded
  passes (Q56), cross-project supersession (Q54), the Q49 high-water mark,
  `next` on update (Q48), the LEL stamp, and the order packs switch in.
