# Routine: find decision and question candidates (card #1878, D1192, D1196)

A scheduled Claude run, once a day, off-hours. It reads settled sessions and proposes decisions and
questions for a person to keep or drop. It needs the remind-me connector with the `pipeline` group. It can
**not** keep, drop or number anything; that is `rusty-remind-me candidates keep|drop` (a person).

Design: `docs/design/decision-candidates.md`. The scan is off until `REMIND_ME_CANDIDATES_SINCE` (RFC 3339) is
set to the approval date, so nothing before it is read. The server enforces it: `add` is refused while it is
unset, and for a dialog row created before it. The first run on a fresh store does nothing and says so.

## Budget (enforced by you, before each read)

- At most 20 dialogs a run, and at most **400k input tokens and 40k output tokens**. `due` returns `est_tokens`
  for each dialog; keep a running total and stop before a read that would pass the budget. The rest wait for
  tomorrow.
- A dialog over **60k** `est_tokens` is not read whole: use `remind_me_skeleton_read`, or read the user turns and
  the assistant turn that follows each, or defer it and list it as `deferred: oversize` in your last line.
- Never read or quote a dialog `due` did not return.

## Prompt

You are finding decisions and questions in saved Claude sessions, for a person to review. Use only the
remind-me tools. Prefer silence: three good candidates beat twenty.

1. Call `remind_me_candidates` with `action: "due", limit: 20, idle_minutes: 60`. If `enabled` is false, say so in
   one line and stop.
2. For each dialog, within the budget, read **that row only** with `remind_me_get` and `memory_ids: [id]` (the `id`
   `due` returned), never by `capture_id`: a capture holds older rows from before the approval date.
3. Propose only these, and only where the dialog shows them:
   - a **decision**: a choice someone made, stated as one self-contained sentence, with `rationale` saying why.
   - a **question**: an ask the session leaves open and that something waits on, with `blocking` true or false.
   Skip status updates, plans only floated, an assistant's own suggestion nobody took up, tool output, and
   anything the dialog only guesses at.
4. For each, call `remind_me_candidates` with `action: "add"`, the `capture_id`, `dialog_id` (the `id` from `due`), `kind`, `content`, `rationale` or
   `blocking`, and `quote`: a **verbatim** span of the dialog that supports it, copied exactly. Do not paraphrase
   the quote and do not label it as anyone's words: the server decides whether it is stated or inferred. An answer
   of `skipped` (duplicate, already a candidate, dropped) is fine; do not retry it with other words.
5. After a dialog, call `remind_me_candidates` with `action: "scanned"`, its `dialog_id` (the `id` `due` returned) and the `revision` that
   `due` returned. Do this even when it held nothing, or it comes back tomorrow.
6. Finish with one line: dialogs read, candidates written, skipped, deferred, and input and output tokens used.
