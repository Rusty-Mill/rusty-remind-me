# remind-me takes its project list from Mill Board

Card #1717 (Mill Board, `kind:design`, `gate:owner`). Status: **approved** by Nano (decision card cmsg_012spbR8vYb6jWVUuV6ALzxuK7u3kbEi3afMHuuPxXieLk, 2026-12-07; D245-D247).
Expert answers: Q71, Q72 in `docs/handoff/OPEN_QUESTIONS.md`.

## Why

Nano, voice 2026-12-07 (`mem_1a9e80529bb54907a323746f1a7cfb03`): Mill Board is the source of
truth for which projects exist, their status and their repos. remind-me reads that list and keeps
only aliases on top. Today a numbered decision or question (ADR-0041) is refused unless the project
is registered through ADR-0027 claims, and only about three are. Mill Board lists 42 projects.
`rusty-remind-me` itself is unregistered, which is why D232 to D238 were numbered by hand (Q68).

## Design

1. **Port.** `remind_me_core` gets a `ProjectSource` port that returns `BoardProject { name,
   status: Active | Experiment | Paused | Archived, repos }`. No I/O in core.
2. **Adapter.** It calls Mill Board's existing read, `POST /api/board_projects`, with the
   workspace's own `std` HTTP client (`sync/http.rs`, `http://` only; no new dependency). Because
   the token travels unencrypted, the URL must be on this machine (`localhost` or `127.x.x.x`);
   a remote board needs a separately reviewed secure transport. Config: `REMIND_ME_MILL_BOARD_URL` and
   `REMIND_ME_MILL_BOARD_TOKEN_FILE`. Unset means the feature is off and behaviour is as today.
   No change to Mill Board.
3. **Last good list (Q71).** Kept in memory and written atomically to `board_projects.json` beside
   the store, with `fetched_at` and the URL. It is a rebuildable cache: not memories, no schema
   change, no migration. Refresh at daemon start, every 10 minutes, and on `rusty-remind-me projects
   refresh`. (Built without the proposed refresh on an unknown name: that would put a network call
   inside a write's lock.) A failed fetch keeps the last list and marks it stale; `remind_me_server_status`
   shows its age. Writes are never blocked by the board being down. If the feature is on but the
   list was never fetched, numbered writes fall back to today's ADR-0027 check.
4. **Resolution.** A project name resolves when it is a board project's name, or an explicit alias
   of one. Nothing else: no case or `-`/`_` folding at write time, because that would put new
   global rows under one spelling while legacy rows stay under another (D210, D30, D83). An unknown
   name is refused with "did you mean <board name>" when a normalised match exists. This serves the
   add path and the update recheck (D209 (2)).
5. **Aliases.** Stored as entity aliases on the project's entity (ADR-0027 §2, D112), not in a
   second list. Any writer may add one, as today (question B).
6. **ADR-0027 records.** Question A below: Nano chose to keep them for stage, path,
   parent and tracker, and stops status and repo claims, which the board now owns.
7. **Status.** Question C below. `remind_me_search`'s `project_status` filter takes ADR-0027's
   values (active, dormant, abandoned) today. Proposal: keep the parameter and its values, and map
   board status onto them (active and experiment → active, paused → dormant, archived →
   abandoned), so no public parameter changes (D17). ADR-0027's 60-day dormant proposal stops for
   projects the board knows.
8. **`remind_me_project`** stays (removing it would be a D17 ask). Once the feature is on it refuses
   a claim for a name that is not on the board, and refuses status and repo predicates. That is a
   change to a public tool's behaviour, so it is listed here for approval (D3).
9. **Dry-run report.** A read-only CLI, `rusty-remind-me projects reconcile`, fetches the list
   without writing it (so it runs before the list is turned on) and lists every
   distinct `project` value on stored memories with its count and how it resolves (board name,
   alias, normalised suggestion, ambiguous, unknown), every ADR-0027 project not on the board, and
   the board's own spelling-duplicate pairs. It writes nothing. Nano reviews it before any alias is
   added or any fold is run.
10. **ADR.** The implementing PR adds ADR-0043, amending ADR-0027 §1 and ADR-0041 §4.

## What the store already shows (top 10 projects only, `remind_me_digest` stats, 2026-12-07)

| Stored project | Memories | Against the board |
|---|---|---|
| let-em-loose | 1209 | board spells it `let_em_loose`: needs an alias (D71 chose `let-em-loose`) |
| rusty_mill | 979 | on the board |
| rusty-remind-me | 808 | on the board |
| memory | 703 | not a board project |
| rusty_term | 598 | on the board |
| pythrust | 350 | on the board (paused) |
| user | 241 | not a board project |
| rusty_mux | 203 | on the board |
| baileyrd | 192 | not a board project (a GitHub login) |
| portfolio_intelligence | 152 | on the board, which also has `portfolio-intelligence` |

The full list needs the dry-run CLI (step 9). The board itself has spelling-duplicate pairs:
`converge-continuum`/`converge_continuum`, `portfolio-intelligence`/`portfolio_intelligence`,
`attest`/`rusty_attest`, `homelab`/`homelab-images`. Cleaning those up is Mill Board work, out of
scope here.

## Questions for Nano

- **A. ADR-0027 project records once the board decides existence.** Answered: **keep them for
  stage, path, parent and tracker**; drop status and repo claims; refuse projects not on the board
  (D245; Nano, decision card cmsg_012spbR8vYb6jWVUuV6ALzxuFg9GBbPdySQnANnNwJ9AyF, 2026-12-07).
- **B. Who may add an alias that maps a name to a board project.** Answered: **any writer, as
  today** (D246; Nano, decision card cmsg_012spbR8vYb6jWVUuV6ALzxuKuAGCHNP7csLvku9o8gLWc, 2026-12-07).
  No change to the alias write path; the dry-run report lists aliases so a bad one can be seen.
- **C. Paused and archived projects and numbered decisions.** Answered: **both still take
  numbered D/Q**, status shown, not enforced (D247; Nano, decision card
  cmsg_012spbR8vYb6jWVUuV6ALzxuRYHtDpxfM2BxhCYhpB7e4s, 2026-12-07).

## Build order after approval

1. The dry-run CLI (step 9), read-only; run on the remindme host and the report goes to Nano.
2. Port, adapter, cache and resolution (steps 1 to 4), with tests: happy path, alias match,
   unknown project, paused and archived, board unavailable, never fetched.
3. Aliases Nano approves from the report, then `--fold` per spelling, each dry-run first (D83).
4. ADR-0043 and the `remind_me_project` changes.

## Out of scope

Mill Board's registry and API, the GitHub repo list (#1716), and renaming `project` on existing
memories in bulk without a dry run and Nano's go.

## As built (PR #500)

Steps 1 to 5, 7, 9 and 10, plus the off-board refusal in step 8. Still to do, as a separate
change: retiring `project.status` and `project.repo` claims (D245 part 2, which touches the
ADR-0027 projection) and stopping the 60-day dormant proposal for board projects.

Rollout on the remindme host: run `rusty-remind-me projects reconcile` (writes nothing), send the
report to Nano, add the aliases he approves (for example `let-em-loose` on the `let_em_loose`
entity), then set `REMIND_ME_MILL_BOARD_URL` and `REMIND_ME_MILL_BOARD_TOKEN_FILE` for the store
daemon. Until those are set nothing changes.
