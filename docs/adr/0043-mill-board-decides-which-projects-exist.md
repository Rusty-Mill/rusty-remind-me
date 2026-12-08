# ADR-0043: Mill Board decides which projects exist

Status: Accepted (2026-12-07; D245, D246, D247; card #1717)
Date: 2026-12-07

Amends [ADR-0027](0027-projects-are-entities-with-evidenced-claims.md) §1 and
[ADR-0041](0041-global-decision-and-question-numbers.md) §4. Design note:
[docs/design/board-project-list.md](../design/board-project-list.md).

## Context

Nano decided on 2026-12-07 that Mill Board is the source of truth for which
projects exist, their status and their repos. remind-me keeps only aliases on
top. Until now a project existed for remind-me when it had a live
`project.stage` claim (ADR-0027 §1), and a numbered decision or question was
refused for any other project (ADR-0041 §4). About three projects were
registered, against 42 on the board, so the global log could not be used for
most of them. `rusty-remind-me` itself was not registered (Q68).

## Decision

1. **The board's list is read behind a port.** `ProjectSource` returns each
   project's name, status (active, experiment, paused, archived) and repos.
   The adapter calls Mill Board's existing `POST /api/board_projects` with the
   workspace's own HTTP client and a bearer token read from a file
   (`REMIND_ME_MILL_BOARD_URL`, `REMIND_ME_MILL_BOARD_TOKEN_FILE`). Mill Board
   does not change. That client speaks plain HTTP, so the URL must be on this
   machine (`localhost` or `127.x.x.x`) and anything else is refused before
   the token is read. A board on another host needs a separately reviewed
   secure transport.
2. **The last good list is a file beside the store.** `board_projects.json`
   is written atomically by each successful refresh: at daemon start, then
   every 10 minutes, and by `rusty-remind-me projects refresh`. A failed
   fetch leaves it as it was. It is a cache, not schema: no memories, no
   migration, and deleting it turns the feature off.
3. **While the file is in force, it decides existence.** A numbered write's
   project resolves when it is a board project's name, or names the same
   entity as one (an alias), compared as entity names are. The row takes the
   board's spelling. Any other name is refused, with a suggestion when it
   differs from a board name only in case, `-` or `_`. Such variants are never
   folded at write time (D210); they need an alias. The update recheck (D209
   (2)) resolves the same way.
4. **Writes never wait on the board.** The write paths read the file only. A
   list older than 30 minutes is still used and is reported as stale, in the
   refusal text and in `remind_me_server_status` (`board_projects`).
5. **Without the file, ADR-0027 decides, as before.** This covers a node
   with no board configured, one that has not fetched yet, and a file that
   does not parse, which `remind_me_server_status` reports as `unusable`
   (Q71).
6. **Aliases stay entity aliases, written by any writer, as today (D246).**
7. **Paused and archived projects still take numbers (D247).** Status is
   shown, not enforced. For `remind_me_search`'s `project_status` filter, the
   board's status maps onto ADR-0027's values: active and experiment are
   `active`, paused is `dormant`, archived is `abandoned`.
8. **ADR-0027 records stay for stage, path, parent and tracker (D245).**
   `remind_me_project` refuses a record for a name that is not on the board.
   Retiring status and repo claims, which the board now owns, is a separate
   change.
9. **`rusty-remind-me projects reconcile` reports, read-only,** every stored
   project name with its memory count and how it resolves, ADR-0027 projects
   not on the board, and board names that differ only in spelling. Nano reads
   it before any alias is added or any fold is run (D30, D83).

## Consequences

- Every board project can take global decision and question numbers as soon
  as a list is fetched, with no registration step.
- A board outage costs freshness, not writes.
- Names stored under spellings the board does not use (for example
  `let-em-loose` against the board's `let_em_loose`) are refused for new
  numbered rows until an alias or a fold covers them. The reconcile report
  lists them.
- Two lists no longer drift: the board's is the only list of projects.
