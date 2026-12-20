# Review list for decisions and questions found in saved sessions (Mill Board #1878)

Status: **answers recorded (D1192); build waits for Nano's go.** No code, migration or schedule until Nano approves (D3, gate:owner).
Date: 2026-12-18 · main @ `d8568d0`. Part 5 of the capture plan D1167.
Builds on quarantine (D202, `quarantine.rs`), basis (`stated-vs-inferred.md`), the global log
(D205, ADR-0041) and the settled-session queue (`refine.rs`, `docs/routines/session-ladder.md`).

## Problem

The Stop hook saves every session as a `dialog`, but nothing types the decisions and questions in it.
They stay buried. Nano chose a scheduled Claude run over a local model (D1167).

## Recommendation in one paragraph

A daily Claude run reads settled sessions and writes each decision or question it finds as a
**held-back candidate**: an ordinary `decision` or `question` memory that is quarantined, has no
number, and points at the dialog and the words that support it. Nano keeps or drops each one from a
short list. **Keep** is one human-only store operation that lifts the hold and issues the D or Q
number in the same transaction. **Drop** keeps the row, marked dropped, so it is never proposed again.
Nothing the run writes can reach search, the decisions view or an export until Nano keeps it.

## 1. The run

- **Queue.** A new selection mode, `remind_me_queue kind: "candidates"`, with its own predicate applied
  **before** the limit: `dialog` rows only, created after the approval cutoff (D1192), not sensitive (§2),
  settled for `idle_minutes: 60`, and `metadata.candidates_scanned_revision` below the capture's current
  revision. It does not use `undecomposed`, so refinement processing a capture first neither hides it from
  candidate scans nor does a scanned capture keep occupying the batch. The mark is a separate
  `candidate_scan` row `{capture_id, revision}` (writing it to the dialog would move its revision), set only
  by the candidate scan, so the two passes are independent.
  candidate scans nor does a scanned capture keep occupying the batch. The mark is set only by
  `remind_me_candidates`, not by `remind_me_decompose`, so the two passes are independent.
- **Schedule.** Daily, once, off-hours, as a scheduled Claude run (a routine file
  `docs/routines/decision-candidates.md` holds the prompt, like `session-ladder.md`). A run takes at most
  `limit: 20` dialogs and stops, or at its token budget (§7), whichever is first; the backlog drains over days.
- **Backfill.** Off by default. The run only reads captures created after approval. The 766 settled
  captures waiting today are not scanned unless Nano asks (open question 1).
- **Tools.** `remind_me_queue`, `remind_me_get` / `remind_me_skeleton_read`, `remind_me_search` for
  dedup, and one new write tool, `remind_me_candidates` (batch add, §2). The run is stamped `model`
  tier, so it can hold rows but never release them.

## 2. What is a candidate

**Decision candidate:** a choice that someone made and the session shows it was made: "we will use
SQLite", "Dottius merges, agents don't". Needs the choice, the why in `metadata.rationale` when the
dialog gives one, and the words that show it.

**Question candidate:** an unresolved ask the session leaves open and that something waits on, with
`blocking` y/n as the log requires.

**Not a candidate:** status updates, plans the session only floated, an assistant's own suggestion
nobody took up, tool output, and anything already in the log (§5). The prompt tells the run to prefer
silence: three good candidates beat twenty.

**Sensitive sources.** A `sensitive` dialog is excluded by the server in the `candidates` queue and in
`remind_me_get` for this run, before any content is returned, so the run never reads it. A candidate
also inherits `sensitive` from its source if one ever reaches the write (defence in depth), and the flag
survives listing, edit and keep. `CaptureRow` gains the flag so the check is explicit, not implied.

**Shape.** One `remind_me_add`-shaped memory per candidate, `memory_type` `decision` or `question`:

| Field | Value |
|---|---|
| `metadata.quarantined` | `true`, with server-stamped `quarantine {at, by: "model", reason: "candidate"}` |
| `metadata.candidate` | `{key, state: "held", capture_id, quote, found_by, found_at}` |
| `metadata.basis` | `stated` or `inferred`, **set by the server** (§3), never trusted from the run |
| `metadata.decision_ref` / `question_ref` | absent (issued only on keep) |
| `project` | from the session's `git_remote` through the project registry (ADR-0027); unregistered stays unset and the list shows "register first" |
| `source` | pointer to the dialog: `dialog <capture_id>` plus the quoted turn |
| `metadata.rationale`, `blocking` | as the kind requires |

Identity is **server-derived evidence**, not the run's choice of quote boundaries: `key` is
`sha256(capture_id + turn index + normalised subject/predicate/object or, failing that, the claim's
normalised claim)`. On write the server also matches the candidate against every retained
candidate, **held, kept and dropped alike** (quarantined rows included, which the live-log check in §5
skips), and a candidate is a repeat only on **evidence of the same claim**: the same `key`, or the same
project and a word-for-word identical claim once case, spacing and a closing full stop are removed. Every word, number, sign and
separator counts (12 and 64 strips, `foo-bar` and `foo_bar`, `-12` and `+12` are different claims). Approximate word overlap (0.6 or more) is only a
hint: the candidate is written, and `candidate.similar` names up to five near records for the person
judging it. A turn or a dialog alone is never a match, because one turn can hold two independent decisions or questions: the second is written, and
dropping the first has no effect on it. A match to a dropped candidate refuses the write (`skipped:
dropped`); to a held or kept one it is a no-op. A longer or shorter quote of the same claim therefore cannot
bring a dropped proposal back, and a different claim from the same turn is never suppressed by it. No new column: all of it is `metadata`
normalised first sentence)`. On write the server also matches the candidate against every retained
candidate of the same project, **held, kept and dropped alike** (quarantined rows included, which the
live-log check in §5 skips), by the same `capture_id` + turn index, or by the §5 similarity engine above
a threshold. A match to a dropped candidate refuses the write (`skipped: dropped`); to a held or kept
one it is a no-op. A longer or shorter quote of the same claim therefore cannot bring a dropped
proposal back. No new column: all of it is `metadata`
(D2, D3).

## 3. Whose words: stated or inferred

D1161 says an answer counts as Nano's only from a typed or spoken message, a card tap, a server-marked
relay of his message, or a board comment under his identity. An assistant's summary is a pointer only.
The saved dialogs mix these: `**user:**` blocks also hold wake envelopes, task notifications, relays and
context summaries (seen in the last two days of captures). So the server decides, not the run:

Text inside a dialog is not an authenticated channel: `importer::conversation_turn` renders message
bodies verbatim, so a pasted or forged `<cited author="user">` or `trust="principal"` envelope proves
nothing. The server therefore never promotes on envelope text.

1. The run supplies `quote`, a verbatim span.
2. On write the server finds the span in the dialog `capture_id` and reads the turn it sits in.
3. `basis: stated` only if the span is in a `user`/`human` turn of a dialog written by a trusted tier
   (not the capture-only credential, D67/D202), the turn contains no harness envelope marker (`<wake`,
   `<task-notification`, `<system-reminder`, `<cited`, `<relay`, a "session is being continued"
   summary), and the span is not also present in an assistant or tool turn (so it was not pasted back).
4. **Everything else is `inferred`**: assistant spans, spans in envelopes or relays, spans not found, and
   any dialog whose turn provenance cannot be established. Nano's words that reach a session only through
   a relay (Hearth threads, voice) are therefore `inferred` until he keeps them, then `agreed`. A later
   build may add out-of-band provenance (the platform's own turn ids); until then no envelope text is trusted.

Keeping an `inferred` candidate does not turn it into Nano's word: on keep the tag is `agreed` (his
approval of a conclusion), while a verified `stated` one keeps `stated`. Both are existing tag values.

## 4. The list and the release change

**List.** A **Candidates** screen on the dashboard (read model like `decisions_view`/`questions_view`,
plain JS per ADR-0042) and a CLI twin, `rusty-remind-me candidates list`. Each row: kind, the claim, its
project, basis badge, the quote with a link to the dialog turn (`dialog_browse`), and any near-duplicate
from §5. Ordered stated first, then newest. Grouped by project so a batch is quick to clear.

**Keep and drop** (`rusty-remind-me candidates keep|drop <id>`, and the same on the screen). Both are
human-tier only, like `quarantine release` (D202), and refused below it.

- **Keep** runs in one transaction: re-check the §6 guard of the global log, resolve the project through
  the registry (refuse if unregistered, "register <p> first"), set `tag` (`stated`/`agreed`), set
  `source` to the dialog pointer plus the keep record, issue `decision_ref`/`question_ref` from the same
  allocator as `next`, clear `quarantined` and stamp `released_at/by`, set `candidate.state: "kept"`.
  This is the one store change that needs care: today `next` is honoured on add, and an update keeps an
  already-issued ref (D207). Keep is a **dedicated operation** that allocates on an existing row, so
  ordinary `remind_me_update` is not widened and a model still cannot number anything.
- **Drop** sets `candidate.state: "dropped"` and a reason if given; the row stays quarantined and is
  never listed or re-proposed (its key is remembered). A hard delete is available but not needed.
- **Edit before keep** is allowed (fix the wording or project) through the screen; the quote and key stay.

Everything else about quarantine stays as D202 built it: `include_quarantined` search, `get` by id,
the capture-token rule.

## 5. Dedup against the log

Before writing, the run searches live decisions/questions by entity and claim (the same engine as
`contradiction_candidates`, PR #1121). The server repeats it on write and attaches the results to the
candidate as `candidate.similar` (ids, up to 5):

- same claim already live: the candidate is **not written** (reported back as `skipped: duplicate_of`);
- same topic, different claim: written, with the similar ids shown on the list so Nano sees a possible
  contradiction or supersession; keep can carry `supersedes` as an explicit choice, never automatically;
- an open question that a candidate decision seems to answer: shown as `answers?`, set only on keep.

## 6. What it leaves out

Own tables for kinds (#1753; this note uses `metadata` and moves with it later), writing to Mill Board
cards (part 4), the pack export (it only sees kept rows, because held ones are quarantined), auto-keeping
anything, local-model extraction.

## 7. Daily usage cost estimate

Measured from the store today: 66 dialog rows captured in the last two days, many are parts of the same
session, so roughly **15 to 30 sessions a day**. Size per session is not recorded; assuming 8k to 25k
tokens of dialog read per session (the skeleton read cuts long ones) and about 1k tokens written:

| | Per day | First catch-up if Nano wants the 766-capture backlog |
|---|---|---|
| Input | 0.1M to 0.75M tokens | 6M to 19M tokens, over about 5 to 10 daily runs |
| Output | 15k to 30k tokens | about 0.8M tokens |
| Dedup searches | 1 to 3 per candidate, small | same |

These are estimates, not a guaranteed ceiling. The bound is **enforced**: the `candidates` queue returns
`est_tokens` per dialog; a run has a hard input budget of 400k tokens and an output budget of 40k, set
in the routine and checked by the run before each read (it stops, records `stopped: budget`, and the
rest wait for tomorrow). A dialog over 60k estimated tokens is never read whole: the run uses the
skeleton and the user turns with the assistant turn that follows each, or defers it with
`deferred: oversize` listed in the run record. Dedup is server-side on write (§5), so it adds no model
calls. Each run writes its real input/output tokens to the run record, and the note is corrected from the
first week. A hard ceiling on spend stays outside remind-me, in the scheduled run's own usage limit.

Nano's review time, not tokens, is the real cost: at 2 to 5 candidates per session the list could grow 30
to 100 rows a day, which is why the prompt prefers silence and the list groups by project.

## Decided by Nano (D1192, 2026-12-18)

1. **Backfill: no.** The run starts from approval; the waiting captures are not scanned.
2. **Keeping an inference is tagged `agreed`.**
3. **CLI first.** Keep and drop ship as `rusty-remind-me candidates keep|drop`. The dashboard button
   waits until its identity is settled; the screen is read-only until then.

## Build status

PR 1 (core, `candidates.rs`): shape, server-side basis, retained-row and live-log dedup, the sensitive
refusal, the selection predicate and the scan mark. Built as library functions; the MCP and CLI surface
(`remind_me_candidates`, `candidates list|keep|drop`) lands with PR 2. Differences from the plan above:

- An `inferred` candidate carries `metadata.premises: [<dialog id>]`, because the basis rules (#1553) refuse
  `inferred` without a premise.
- Dedup: the same key, or the same project and an identical normalised claim (live records too). Word
  overlap >= 0.6 only writes `candidate.similar` (shown on the list). Matching on shared entities comes later.
- A held row has no review date; keep schedules it.

PR 2 (keep, drop, CLI): `candidates::keep` and `drop_candidate` (human tier only, through the quarantine
edit rules; keep resolves the project, issues the number from the global allocator in one transaction and
schedules the review), `list_held`, three daemon ops and `rusty-remind-me candidates list|keep|drop`. The run's
MCP surface is not here: release is CLI-only for the same reason (D203, a new tool is a D3/D17 ask), so the
`remind_me_candidates` tool was raised with Nano and approved (D1196).

PR 3 (the run's surface): `remind_me_candidates` (`pipeline` group; `due`, `add`, `scanned`), the cutoff
`REMIND_ME_CANDIDATES_SINCE` (scan off while unset), and `docs/routines/decision-candidates.md` with the enforced
token budget. Not built: the read-only dashboard screen (the CLI list is enough to start; D1192 puts the dashboard
buttons after its identity is settled), and `candidate.similar` hints on the list. Scheduling the run itself is
the owner's step: set the cutoff on the server, then create the scheduled task from the routine file.

## Build plan (three PRs, each with tests)

1. Candidate shape, server-side `basis` check against the dialog, dedup, selection predicate (library).
2. MCP/CLI surface for the run, keep/drop operations and the CLI, with the transaction tests (unregistered project, taken number,
   non-human refusal, replay).
3. Read-only Candidates screen, the routine file, and the schedule. The dashboard keep/drop buttons are out until dashboard identity is settled (D1192).
