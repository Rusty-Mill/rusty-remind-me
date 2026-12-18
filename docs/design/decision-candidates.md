# Review list for decisions and questions found in saved sessions (Mill Board #1878)

Status: **proposed, not built.** No code, migration or schedule until Nano approves (D3, gate:owner).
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

- **Queue.** `remind_me_queue` with `kind: "decompose"`, `idle_minutes: 60` (the refine window), the
  `dialog` half of each capture only. A new queue kind is not needed; the run needs its own
  "candidates scanned" mark so a session is read once per capture revision. That mark is
  `metadata.candidates_scanned_revision` on the dialog row, set by a new `remind_me_candidates` call
  (below), not by `remind_me_decompose`, so refinement and candidate scans stay independent.
- **Schedule.** Daily, once, off-hours, as a scheduled Claude run (a routine file
  `docs/routines/decision-candidates.md` holds the prompt, like `session-ladder.md`). A run takes at most
  `limit: 20` dialogs and stops; the backlog drains over days.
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

`key` is `sha256(capture_id + normalised quote)`. Adding a candidate with a key that already exists is a
no-op, so a re-scan after the session grows never duplicates. No new column: all of it is `metadata`
(D2, D3).

## 3. Whose words: stated or inferred

D1161 says an answer counts as Nano's only from a typed or spoken message, a card tap, a server-marked
relay of his message, or a board comment under his identity. An assistant's summary is a pointer only.
The saved dialogs mix these: `**user:**` blocks also hold wake envelopes, task notifications, relays and
context summaries (seen in the last two days of captures). So the server decides, not the run:

1. The run supplies `quote`, a verbatim span.
2. On write the server finds the span in the dialog `capture_id` and reads the turn it sits in.
3. `basis: stated` only if the span is inside a `user`/`human` turn that is **not** a harness envelope
   (`<wake`, `<task-notification`, `<system-reminder`, a "session is being continued" summary) **or** is
   inside a relay's `<cited author="user">` / a wake `from="human" trust="principal"` message.
4. Anything else, including a span in an assistant turn or a span not found, is stored `basis: inferred`.
   A span not found is stored with an empty `quote` and a `found_by` warning, still only as a candidate.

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

These are estimates, not measurements; the first week's runs record real tokens in the run record and
the note is corrected from them. A run is capped at 20 dialogs, so the worst day is bounded at about 0.5M
input tokens. Nano's review time, not tokens, is the real cost: at 2 to 5 candidates per session the list
could grow 30 to 100 rows a day, which is why the prompt prefers silence and the list groups by project.

## Open questions for Nano

1. **Backfill the 766 waiting captures?** Recommend no: start from approval, and run an opt-in slice
   (newest first, 20 a day) only if the list proves worth reading.
2. **Does keeping an agent's inference count as `agreed`?** Recommend yes: it is his approval, not his
   words, and the tag says which.
3. **Who counts as human on the dashboard?** Keep needs a trusted identity (D1161). The dashboard has no
   login today (`clients.registry: off`); recommend the CLI keep path first and the dashboard button only
   after its identity is settled.

## Build plan if approved (three PRs, each with tests)

1. Candidate shape, server-side `basis` check against the dialog, dedup, `remind_me_candidates` add.
2. Keep/drop operations and the CLI, with the transaction tests (unregistered project, taken number,
   non-human refusal, replay).
3. Candidates screen, the routine file, and the schedule.
