# Release Notes

Dated entries, newest first. One entry per merged pull request.

## 2026-12-29 — the connector's health check names the commit

### Added
- The remote connector's unauthenticated `GET /health` returns `commit` beside `status`, so the public address shows which build is running.

## 2026-12-28 — see which commit is running

### Added
- The build records its git commit. `rusty-remind-me --version` prints it, the Admin page and `remind_me_server_status` show it, and the unauthenticated `GET /health` returns it as `commit`. A build that is not this workspace's own git checkout says `unknown`; uncommitted edits are not detected.

## 2026-12-28 — follow a wiki compile while it runs

### Added
- An automatic compile writes each step (start, batch, page written, why it stopped) to the wiki's `log.md` and to stderr. The dashboard Wiki screen shows the last eight under the Compile button, and `GET /api/wiki/compile/log` returns them, so the reason a run stopped survives a restart. The logged reason is a fixed category with ids and counts: a model server's reply and page text are never written. A change-log entry is now always one line.

## 2026-12-27 — compile recent memories first (D1289, D1290)

### Added
- A **recent lane**: give the compile a start date and it takes memories from that day on first, while the older backlog waits. Set it on the dashboard Wiki screen, with `remind_me_wiki_compile`'s `since`, `POST /api/wiki/compile/since`, or `wiki-compile --since YYYY-MM-DD`. `dry_run` (CLI `--count`) shows the counts first; `none` drops the lane, after which its sources are compiled again in backlog order.
- A lane date may not be in the future, or one the compile has already reached or briefed.

### Changed
- While a lane exists, `mark_integrated` needs the brief's `through`. A `through` from a lane since dropped is refused.
- Memories imported later but dated inside a range the lane has passed are not compiled.
- `/api/wiki/status` adds `since`, `recent` and `backlog`.

## 2026-12-24 — wiki compile holds a flagged capture whole, and after deletion (D1262, D1263)

### Fixed
- When any row of a capture is sensitive or quarantined, compile and its pending count now skip everything linked to that capture, summaries and facts included, not only its dialog and skeleton.
- Deleting that flagged memory no longer makes the rest of the capture compilable again. A capture whose flagged memory was deleted before this change cannot be recognised.
- A memory that names two captures is held by either, and holds both.
- The model compile no longer saves a page from a memory flagged while that page was being written.

## 2026-12-24 — topics rebalance retries a stalled split with more parts (card #1951)

### Fixed
- `topics rebalance` used to try only two parts for a leaf of 300 to 449 members. When that came out as one part (a few strays took both seeds and folded back), the leaf was reported "too alike to split". It now retries with four, then eight parts before giving up. A split that already worked is unchanged. The dry-run line shows every part count tried.

## 2026-12-24 — wiki compile leaves out hidden memories and their dialogs (#570, D1245, D1246)

### Fixed
- Wiki compile, by hand or with the model, no longer reads sensitive or quarantined memories, and the pending count matches. Pages already written are not changed.
- Compile also skips a capture's dialog and skeleton when the dialog was written with the capture-only token or the capture has a sensitive or quarantined summary or fact, superseded and tombstoned ones included. A dialog with private text that nothing flags is still compiled.
- A memory or dialog unflagged after the compile has passed it is not picked up later.

## 2026-12-24 — topics rebalance says why a leaf is "too alike to split" (card #1951)

### Changed
- The "members are too alike to split" line of `topics rebalance` now adds the part sizes each seeding gave before and after folding parts under 25 members, such as `k=2: typical 380/30/16 -> 396; all 395/31 -> 426`. Three topics stayed over 300 after the live apply (#1816) with only that line to go on. Dry-run output only; nothing about how splits are chosen changes.

## 2026-12-22 — remove the engine store (card #1756 phase H, D1226, D1228)

### Removed
- `db/engine/` (about 12,800 lines), `EngineTables`, the `engine` and `engine-test-support` features, the `rusty_multimodal_db_engine` dependency (and `memmap2` from the lockfile), and the engine-only tests. Nothing keeps an `engine-import`: D1226 supersedes D1193's keep-engine-import clause and D1070 point 3 (D1228), because reading an engine store needs the engine code itself. An older release still reads it.
- `store copy|parity|preflight` and `copy-store` now exit with a "retired" message; `REMIND_ME_STORE=engine` and a node holding only `memory.engine` are refused with the remedy. `store_copy`, `store_parity` and `store_preflight` (only the engine copy used them), the R3 `store_bench` and `embed_queries` examples and the standalone `bench/attest_store` crate (it built on `EngineTables`) are gone too. No MCP tool changed.
- Two `deny.toml` advisory ignores (RUSTSEC-2023-0018, RUSTSEC-2025-0141) that only the engine needed; `cargo deny check advisories` is clean. The aws-sigv4 vendored patch stays: it belongs to `cloud-backup`, not the engine.
- The engine data on the remindme host is untouched; deleting it is a separate ask (D1173 point 5).

## 2026-12-21 — export mask covers files kept under a backup suffix (D1203)

### Fixed
- A file name kept under a backup suffix, such as `node.env.pre-profile-<YYYYMMDDTHHMMSSZ>`, now renders as `[backup]` in Decision, Why and question text. Before, a dot in the name before the suffix stopped the backup-label rule from matching, so the name reached the regenerated rusty-remind-me DECISIONS.md. Found by the acceptance scan before republication.

## 2026-12-20 — topics rebalance: no tiny parts, no outlier seeds (card #1816, D1152)

### Fixed
- `topics rebalance` left about 80 parts of 1 to 7 members and 13 topics still over 300 on a hive scratch copy. Cause: farthest-first seeding picks outliers as seeds, so each level peeled a few strays into parts of their own until the depth cap. A split now tries two seedings, one from the most typical three quarters of a topic's members (strays still join the nearest part) and one from all of them, folds any part under 25 members (`MIN_PART`) into its nearest sibling, and keeps the one whose largest part is smaller (typical on a tie), so a real group under a quarter of the topic is still split off. `topics seed` is unchanged (`SeedParams::min_part` defaults to 0).
- Not measured on real data yet: the acceptance (no topic over 300, none undersized) needs another hive scratch run before `--apply` on the live store.

## 2026-12-20 — dashboard Candidates screen (card #1878, D1192)

### Added
- `#candidates` on the dashboard and `GET /api/candidates`: the held-back decisions and questions the daily run found, stated before inferred, with the quote, a link to the session, similar records and the `candidates keep|drop` commands. Read-only: keeping and dropping stay human-tier CLI until dashboard identity is settled.
- `GET /api/candidates` fails closed: 401 when no API key is configured, 403 for a `read`-scoped key, allowed for `read-write` (the flat dashboard key) and `admin` (D1211). It lists quarantined claims and session quotes, which other reads do not.

### Tests
- `tests/candidates_test.rs` (API: order, counts, kept and dropped not listed, project filter, key required) and the scope checks in `auth_test` (no key configured) and `api_keys_test` (none, unknown, read, read-write, admin, flat key) and `dashboard_js/candidates.test.js` (grouping, commands, age); the nav, source-order and smoke lists include the screen.

## 2026-12-20 — strip dry run counts revisions that still hold dialog text (card #1655, D1046)

### Added
- `dialogs strip` (dry run) reports `revision_text` (`revisions`, `bytes`): revisions of store dialogs whose snapshot still holds text, such as pre-#408 `recapture` revisions. The strip leaves them as they are, so the count is information only: not a refusal and not in `strip_digest`. `--apply` never reads revisions. A report from an older daemon prints `revision_text: null` (not counted), never a zero.

### Tests
- `tests/dialog_strip_test.rs`: a dialog revision with text is counted with its bytes, an empty one and a non-dialog revision are not, findings stay 0 and the digest does not change; the apply's plan carries no count and strips as before; a legacy report reads as not counted, and measured zero and non-zero fixtures read back exactly.
## 2026-12-20 — public decision and question exports drop source pointers (D1201, D1203, #1712)

### Changed
- `export --template decisions` renders four columns: D, Date, Decision and Why. Rejected, Tag, Status, Superseded by and Source are gone, so no Claude message id, memory id, capture id or backup file name reaches a committed file. With `--include-superseded` a fifth Status column says `superseded by D<n>` (by number only, never a memory id).
- `export --template questions` shows `—` instead of a memory id for a question or an answering decision with no number. Numbered lines are unchanged.
- Pointer ids quoted inside Decision, Why and question text (content, options, interim, recommend) are masked as they render (D1203, answers Q1043). `cmsg_`, `mem_`, `cap_`, `user_`, `session_`, `chan_` or `file_` followed by 16 or more letters and digits becomes `[message id]`, `[memory id]`, `[capture id]` and so on, and a code span holding only the id loses its backticks. A backup label written as `<label>-<YYYYMMDDTHHMMSS[digits]Z>` with optional `.ext` parts (the names `admin backup` and the dialog passes write) becomes `[backup]`. Field names such as `capture_id`, short test ids, ISO dates and ordinary hyphenated words stay. Only these patterns are masked; any other pointer written in prose still shows, so a regenerated file needs an acceptance scan for known labels before it is published. The stored text is never changed, and `decisions import` counts a row as unchanged when it matches the stored text as masked.
- The seal and `--check` are unchanged. `decisions_jsonl` (read by jev, not committed) is unchanged. `decisions import` still reads older files with a Source column.
- Not in this PR: regenerating `docs/handoff/DECISIONS.md` and `OPEN_QUESTIONS.md`, which only hive can do. Until then, `--check` against the old files reports them stale.

### Tests
- `decisions_log_test`: no source, capture, card, user, backup, tag or rejected text reaches a row; a superseded row names a numbered replacement and only its status for an unnumbered one; an unnumbered question and answer show `—`; ids in decision, why and question text are masked and the files stay sealed. The export → import round trip still plans every row as unchanged, masked rows included, and an edited masked row still plans as changed. Unit tests for `mask_pointers`: ids at the start, end and inside code spans; synthetic backup labels in prose, code spans and paths, in Decision and Why cells; text with no id, field names, short ids, ISO dates and hyphenated words unchanged.

## 2026-12-19 — decision and question candidates from saved sessions (card #1878, D1192, D1196)

### Added
- Held-back candidates: a scheduled Claude run proposes decisions and questions found in settled sessions. Each is a quarantined `decision` or `question` with no D or Q number, a verbatim quote and a pointer to its dialog. The server decides `stated` or `inferred`: only a plain `user` turn of a trusted dialog, with no harness envelope and no assistant echo, is `stated`. Sensitive dialogs are never read, and a claim already live in the log or one you dropped is skipped. Design: `docs/design/decision-candidates.md`.
- `rusty-remind-me candidates list|keep|drop`, human tier only. `keep` issues the next global number in one transaction, lifts the hold and tags the row `stated` or `agreed`; the project must be registered.
- One new MCP tool, `remind_me_candidates` (group `pipeline`; actions `due`, `add`, `scanned`), approved as D1196. It cannot keep, drop or number a candidate. The scan is off until `REMIND_ME_CANDIDATES_SINCE` (RFC 3339) is set; nothing before that date is read (D1192: no backfill).
- `docs/routines/decision-candidates.md`: the run's prompt, schedule and token budget.

## 2026-12-19 — documents store backup: the `.docs` package, check, verify and restore (#1884, ADR-0044)

### Added
- `admin backup` writes `backups/<stem>.docs` beside the `.dialogs` and `.artifacts` packages when the node has a `docs.sqlite3`: a `VACUUM INTO` copy plus a manifest of every revision of every path (deleted ones too, each with its change and a move's other path, so move lineage is verified). Retention is the same ten; a node without the file writes none and the receipt says so (`docs` in the outcome).
- `store check` checks the documents file and re-hashes every revision's body; `store verify` takes a `.docs` package; `store restore` puts it back as `memory.db.docs/` and compares it with the receipt like the others. A lost or tampered `.docs` package is a finding, and a restore of it is refused and leaves nothing.
- `docs/backup-restore.md` lists the package.

### Tests
- `docs_backup` unit tests: round trip with history (an edit and a delete come back), tampered body, changed move lineage with every other field equal, dropped manifest row, bad manifest, damaged file, empty store, missing parent.
- `store_tools` drill: a full backup restores main, dialogs, artifacts and docs with a clean check; a lost or tampered `.docs` package is found, with and without a receipt.
- No live change: nothing writes `docs.sqlite3` on a host until a surface exists.

## 2026-12-19 — documents store: `<db>.docs/docs.sqlite3` through the vmd `DocStore` port (#1884, ADR-0044)

### Added
- `db::docs`: `DocLog` saves, reads, lists, deletes and gives the history of markdown documents with whole-document revisions, in `docs.sqlite3` inside `<db>.docs/`. A save names the revision it read: a stale base is `Conflict` and the newer head stays, even for the head's own text. Saving the same text on the current head adds no revision. The file is made at the first write; `docs::state` only looks. The daemon logs a file it cannot use and carries on.
- `rusty_vmd` and `rusty_vmd_sqlite` (rusty_mill `libs-2026.12.1`) are new dependencies of `remind_me_core`; D1195 is Nano's go.
- No MCP tool, HTTP route or CLI command yet, and no backup package yet (the next PR), so nothing writes this file on a host.

### Tests
- `tests/docs_store_test.rs`: absent at start and looking creates nothing; save, history and read at a time across a reopen; same text adds no revision; a stale editor gets `Conflict` and the newer head stays; delete keeps history; a file-and-directory clash is refused; a foreign file is reported and left byte-identical.

## 2026-12-19 — engine retirement slice 5: docs describe SQLite as the store (D1193)

### Changed
- README, ARCHITECTURE, `docs/handoff/DOMAIN.md`, `docs/handoff/SPEC.md`, the `backup.rs` module doc and `docs/backup-restore.md` now say SQLite is the store and the engine is import-only behind the `engine` feature (until about 2027-06-12, D1070). The engine sections stay, marked as applying to an `engine` build. The SQLite restore steps are written but not yet drilled.
- Not in this PR: regenerating `docs/handoff/DECISIONS.md` and `OPEN_QUESTIONS.md` from the live store, which only hive can do.

## 2026-12-19 — Monorepo crates move to libs-2026.12.1 (first tag with the vmd crates)

### Changed
- Every `Rusty-Mill/rusty_mill` dependency moves from `libs-2026.12.0` to `libs-2026.12.1`, all together (D45). The tag is the first to carry `rusty_vmd` and `rusty_vmd_sqlite`, which the documents store (card #1884, `docs/design/vmd-docs-store.md`) needs. Nano's go on that plan on 2026-12-19 is the D3 go for this bump. No code changes; the vmd crates are added by the store PR.

### Tests
- `cargo check --workspace --locked` passes on the new tag.

## 2026-12-19 — engine retirement slice 4b: the default build no longer compiles the engine crate (D1193)

### Changed
- `rusty_multimodal_db_engine` is now an optional dependency of `remind_me_core`, enabled only by the `engine` feature. The crate's `test-support` fault hooks are behind a separate test-only `engine-test-support` feature (CI has its own leg), so an import-only `engine` build carries none. The default build, CI's default legs and a hive image do not compile or link it (`cargo tree -p remind_me_core` no longer lists it). `Cargo.lock` is unchanged.
- The engine-crate tokenizer comparison test added with the port (4a) is removed: the port is still checked against SQLite FTS5 itself over U+0000..U+2FFFF, now for token text and for byte offsets (`highlight()` marks each match at the range the tokenizer reports; NUL texts are skipped because `highlight()` returns a C string).
- Not deleted: `db::engine` and `EngineTables` stay behind the `engine` feature as the import-only build D1070 keeps for six months, because `store copy|parity|preflight` read an engine store through them. Deleting them, the crate and its test-support hooks is the last step (about 2027-06-12, with the engine data on the remindme host, which is a separate ask). The vendored `aws-sigv4` patch belongs to `cloud-backup`, not the engine, and stays.

## 2026-12-19 — engine retirement slice 4a: the unicode61 tokenizer moves into this repo (D1193)

### Changed
- `fts::words` (the SQLite-side phrase match on tags and category, D239) now uses `crate::unicode61`, a port of the engine crate's tokenizer, so search no longer needs that crate. Tokens are unchanged.
- Tests: every code point from U+0000 to U+2FFFF (bar U+FFFE and U+FFFF) is tokenised the same as by SQLite FTS5 itself, and the whole range, offsets included, the same as by the engine crate. U+FFFE and U+FFFF stay token characters, as before: SQLite turns them into a separator. Slice 4b deletes the engine and that crate test (Mill Board #1756 phase H).
- `scripts/gen_unicode61_tables.py` moves with the tables.

## 2026-12-18 — engine retirement slice 3: the engine is a cargo feature, off by default

### Changed
- `remind_me_core` and `rusty-remind-me` gain an `engine` feature (off by default). Without it the engine module is not compiled: `REMIND_ME_STORE=engine`, `store copy|parity|preflight` and `copy-store` answer that they need a build with the feature, and nothing is opened or written. A node on the SQLite store (hive) is unaffected.
- A node that still runs on the engine store must build with `--features engine` until it moves to SQLite.
- Engine-only tests, the `store_bench` example and two integration tests need the feature. CI gains a `feature engine` leg that tests core and the CLI with it on; the other legs run without it.
- The engine crate stays a plain dependency: `fts::words` still uses its tokenizer (Q1041). Slice 4 deletes the engine (Mill Board #1756 phase H, D1185).

## 2026-12-18 — engine retirement slice 2: shared row code leaves `db::engine`

No behaviour change. `MemoryRow` (now `db::memory_row`) and the rules both stores run over it (`db::row_rules`: review-queue and contradiction rules, window and cursor helpers, timestamp shapes) moved out of `db::engine`, which re-exports them. The SQLite store no longer imports from the engine module (Mill Board #1756 phase H, D1185). The engine crate's tokenizer is still used by `fts::words` (Q1041).

## 2026-12-18 — open questions keep their blocking condition (Mill Board #1712, D1180)

### Added
- A question may carry `metadata.blocking_until` (text). The questions export renders its blocking cell as `n until <text>`, for example `- [ ] Q3 (2026-11-20, n until Phase 3): …`. `blocking` itself stays `y` or `n`, so validation and the blocking view are unchanged. Without the key a line renders as before; answered and abandoned lines ignore it. Lets hand-written packs such as rusty_fuse's keep conditions like "n until Phase 3" when they become generated files.
- `scripts/check_question_fold.py` reads `(<date>, n until <text>)` as an open question with flag `n`, so a kept condition passes and a dropped one is reported.

### Tests
- Unit tests for a line with and without `blocking_until`, and an answered line; fold-check tests for a kept and a lost `until` condition.

## 2026-12-18 — default store is SQLite; engine retirement slice 1 (Mill Board #1756 phase H, D1173, D1178)

### Changed
- `REMIND_ME_STORE` unset now means `sqlite` (it meant `engine`). Unset, a node opens its SQLite store; a node with nothing yet creates one; a node that has `memory.engine` or an old `memory.db` and no SQLite store is refused with the remedy (set `REMIND_ME_STORE=engine`, or `store copy`), and nothing is created beside it. `REMIND_ME_STORE=sqlite` still never creates a store.
- `Database::open_in_memory` is an in-memory SQLite database, not temporary engine tables. The engine-only tests use `Database::open_engine` (the old engine open, now its own function) or `db::engine::testing::database()`.

### Tests
- Fresh unset node creates and reopens SQLite; an unset node with an engine directory or an old file is refused and left alone; an unset node with both a SQLite store and a leftover engine opens SQLite. The rest of the suite passes unchanged on in-memory SQLite.

## 2026-12-18 — drift check covers Expert-Agents (Mill Board #1712)

### Changed
- `scripts/check_export_drift.sh` also checks baileyrd/Expert-Agents, whose `docs/handoff/DECISIONS.md` and `OPEN_QUESTIONS.md` became remind-me exports in Expert-Agents #39 (map `docs/handoff/packs.tsv`, project `expert-agents`).

## 2026-12-17 — decisions import keeps table rows after a heading (Mill Board #1712)

### Fixed
- `decisions import` silently dropped table rows that come after a heading or a paragraph with no header row of their own. rusty_fuse's log has a `### Provenance clarification for D16` note inside its table, and its dry run lost D17 to D25, D1096 and D1108 to D1112. Each such row now carries on the last table when it has that table's width; any other row is reported under Unparsed as `row outside a table`, never dropped. The width is checked row by row, so one wrong row neither lets the next through unchecked nor reports a valid one.
- A table inside a fenced code block is an example and no longer imports. A fence closes only on its opener's marker (backticks or tildes), at least as long, with nothing after it.

### Tests
- Rows after a heading carry on the table; mixed-width continuation rows in both orders; rows with no table before them; complete tables in ```` ``` ````, `~~~` and longer fences; a different or shorter marker not closing a fence.

## 2026-12-16 — export filters rows by tag or ref prefix (Mill Board #1712, D1154, D1155)

### Added
- `export --only <F>` keeps, and `--except <F>` drops, the rows `F` matches; at most one per export. `F` is `tag:<T>` (`metadata.tag`, brackets and case ignored; decisions and `decisions_jsonl` only, since questions carry no tag) or `ref:<P>` (a `decision_ref` or `question_ref` that starts with `P` and a space, the form `decisions import --ref-prefix` writes). A row with no tag never matches `tag:`, so `--except` keeps it. CLI only; the MCP export tool is unchanged.
- Lets one project feed two generated files: Millwright's handoff log is `--only tag:default` and Nano's log `--except tag:default`; rusty_term's gui-design legacy rows are `--only ref:gui-design`.
- The header's command names the filter after the project, so `--check` and a regeneration reproduce it.
- `scripts/check_export_drift.sh`: the drift check of pack-switch-plan §4.3. On the store's host it shallow-clones both repos, runs `export --check` through the store container's daemon for each repo's own pack-map rows, prints `ok`/`stale:` per file and exits 1 on any stale row. Each map row is validated before anything is copied: a regular file inside its checkout (no absolute path, `..` or symlink), a known template, a plain project, and a filter of `--only|--except tag:|ref:` with a plain value (a value with spaces is refused). `scripts/test_check_export_drift.sh` covers the refusals with disposable fixtures (CI). Meant for a daily user timer beside `dialogs check`.
- `docs/handoff/packs.tsv` gains a last column, `filter`, with the exact flag text (empty for none). `scripts/check_export_seals.sh` reads it and requires the header to name it, so a filtered export copied over its sibling fails.

### Not in this change
- `ref:` reaches legacy rows only: global `D1xxx`/`Q1xxx` refs carry no prefix (Q1027). Don't switch rusty_term's two logs or Millwright's two question files to generated until it is answered.

## 2026-12-10 — import-sessions reads Antigravity CLI sessions (Mill Board #1726)

### Added
- `import-sessions DIR [--format claude|codex|antigravity]` also reads Antigravity (`agy`) logs: each session's `brain/<session>/.system_generated/logs/transcript_full.jsonl` (the compact `transcript.jsonl` only when there is no full one; the `chunks` slices are never read). The session id is the `<session>` folder, because the records carry none, nor a cwd or branch, so these sessions have no project. User turns, assistant text and tool calls become the same dialog rows (a call-only turn stays); thinking, tool results, system messages and checkpoints are dropped. Compact logs' stringified arguments are parsed back. Stamped client `antigravity` in every registry state. Re-running imports nothing new; a session that grew is not refreshed.
- Named `antigravity`, not `gemini-cli`: the machine checked has no legacy Gemini CLI sessions, so that format is not adapted.

### Tests
- Fixtures are hand-written from a record-shape report of agy 1.5.27 (the scrubbed real fixtures stayed on the owner's machine). `~/.gemini/antigravity-cli/history.jsonl` is not read.

## 2026-12-09 — Dashboard loads faster: Today counts without paging, boot loads only the open screen (Mill Board #1727, #1728, #1731)

### Added
- `GET /api/memories?content_max=N` clips each row's `content` to N characters (a bad value is a 400), so a screen that shows titles or counts does not download whole dialogs.

### Changed
- Today reads three windowed lists (today, yesterday, decisions in 48 h) and takes its counts from `total`, instead of paging up to 10 full pages twice. The feed shows the newest 20 rows a day with titles only, then "and N more". Open actions are fetched once without bodies. Today no longer reads `/api/status` itself.
- Boot loads the open screen's own data once (Search: results, stats, saved searches, entities; Explore: entities; Wiki; Dialogs; Admin: its panels), then the shared set: `/api/status`, the project list, and the rail badges. Other screens load when first shown. The window-focus re-read applies to Wiki only. The rail's memory count comes from the shared status. The proposals list loads with the Projects page, not at boot.

### Fixed
- Today and the Admin stats show "…" and "Loading…" until their data lands, not zero counters or "nothing new yet / nothing is waiting".

### Tests
- `memories_window_test` covers `content_max`; `today.test.js` covers the windowed queries and totals; the smoke test checks the loading state and that Today's cold load calls each route once.

## 2026-12-09 — import-sessions reads Codex sessions (Mill Board #1726, D1033)

### Added
- `import-sessions DIR [--format claude|codex]` also reads a Codex CLI `sessions` folder (`rollout-*.jsonl` at any depth). Without `--format` it reads both kinds, each file as its first record says. Codex turns and tool calls (a call-only turn stays, as in the Claude path) become the same dialog and summary rows; developer messages, injected context, reasoning and tool output are dropped. Sessions are keyed by `session_meta.payload.id`, so a re-run imports nothing new, and stamped client `codex` in every registry state (a built-in pin, not a caller claim). Read-only on the source. A session that grew after import is not refreshed (same as the Claude backfill).
- Adapter parsers live in `remind_me_core::session_import`; the capture seam is unchanged, so the dialog store cutover (#1655) needs nothing here.

### Tests
- Fixtures are hand-written to the Codex rollout shape (codex-cli 0.4x to 0.5x), not scrubbed real logs: none were reachable from the build session. Replace with real scrubbed ones before relying on a new Codex version. Gemini CLI follows in its own PR.

## 2026-12-08 — DECISIONS.md and OPEN_QUESTIONS.md are generated from remind-me (Mill Board #1712 pilot, D248, D249)

### Changed
- `docs/handoff/DECISIONS.md` and `docs/handoff/OPEN_QUESTIONS.md` are exports of the remind-me log, rendered on the remindme host through the running store; never hand-edit them. OPEN_QUESTIONS.md now lists the 31 open legacy questions folded into the store.
- The answered questions moved unedited to `docs/handoff/QUESTIONS-legacy.md`, frozen (D248).
- The expert and CLAUDE.md record a new question as a remind-me `question` row and regenerate the file, instead of appending to it.

### Added
- `docs/handoff/packs.tsv`: which repo file is generated from which project and template.
- CI job `generated pack files are unedited` (`scripts/check_export_seals.sh`): recomputes each listed file's seal and fails on a hand edit, checks that each file's header names its row's template and project, and fails on a missing map or a repo with no row. Store-free.
- `.gitattributes` keeps the generated files and every `*.sh` LF, so a `core.autocrlf=true` checkout neither breaks a seal nor the script's shebang.

- DOMAIN.md and the expert's hard lines say dialogs are never deleted, by anyone (D80 removed the owner delete D13 allowed; Q62, D1048). ADR-0041 states that the decisions import has no caller restriction and the store match is its safeguard (Q60, D1047).
- README no longer says no `rusty_*` crates are dependencies (Q6); the DBS audit's seam 6 row names Attest, not Ledger's store, as the third R3 candidate (Q16).

### Fixed
- The questions export and dashboard link a decision's `answers` entry to a legacy question ref that is not `Q<n>` (Wheelhouse's `PT5`, `Q-MB1`) by exact text in the question's project. Before, such questions could never show as answered.
- When two questions of one project share such a text ref, a decision naming it answers neither; both stay open. `scripts/check_question_fold.py` reports a ref listed twice in OLD or NEW instead of letting one row hide another.
- The fold check also reads hand-written Markdown table questions (`| PT5 | … |`, Wheelhouse's format), reports an OLD in which it finds no open question, and prints the count it checked on success.

### Not in this change
- CI cannot tell whether a file is behind the log; that drift check (`export --check` on a host timer) is a later step of #1712.

## 2026-12-07 — Monorepo crates move to libs-2026.12.0 (MCP 2026-07-28 and Skills)

### Changed
- Every `Rusty-Mill/rusty_mill` dependency moves from `libs-2026.10.0` to `libs-2026.12.0`. It brings `rusty_mcp_server` up to the MCP 2026-07-28 conformance fixes (rusty_mill #2081: resource-not-found is `-32602` on 2026-07-28, `x-mcp-header` checks) and the Skills extension (#2082). rusty_mill Mill Board #1676.
- `rusty_oauth_server`'s `ClientSummary` and `RevokeSummary` no longer derive serde, so `remind_me_core::remote::{oauth_client_json, oauth_revoke_json}` build the same JSON field for field. `remind_me_revoke_clients` and the `revoke-clients` admin verb answer exactly as before.

### Tests
- `cargo test --workspace` passes on the new tag.

## 2026-12-07 — Dashboard: a Questions screen beside Decisions (Mill Board #1714, D244)

### Added
- `GET /api/questions`: the question log in four groups, `blocking` (open, `blocking: y`), `open`, `answered` and `abandoned`, each by Q-number, with counts and, for answered ones, the live decisions that answered them (`answered_by: [{id, ref}]`). `?project=` narrows, case-insensitive; `?blocking=y|n` keeps one kind, anything else is a 400. Sensitive and quarantined questions are never listed. Read-only (`remind_me_core::questions_view`), using the questions log's own answered and abandoned rules, so the screen and the generated OPEN_QUESTIONS.md agree.
- `GET /api/decisions`: each decision gains `answers: [{id, ref}]`, the questions its `metadata.answers` names.
- Dashboard: a Questions view in the rail after Decisions (`#questions`). Blocking questions come first in magenta, then open ones, then answered and abandoned ones folded. Each shows its Q-number, project, age, blocking flag, options, recommendation and interim choice, and links to the decisions that answered it. Decisions show "Answers Q…" links back.

### Not in this change
- Answering or editing a question from the screen; questions on Today. The questions in the hand-written OPEN_QUESTIONS.md files are not in the store, so they show only once card #1712 moves them in.

### Tests
- Core: group order and counts, a question reopening when its answer stops being live, a sensitive decision answering nothing, project and blocking filters, legacy `answers` matching only their own project, an empty store. API `questions_test.rs`: happy path, filters, a bad flag (400), empty, the key, no write route, and `answers` on decisions. Node `questions.test.js` for the screen's pure functions.

## 2026-12-07 — Dashboard rail: the dialog browser is labelled "Dialogs" again (Mill Board #1715, D214)

### Fixed
- The #1686 shell labelled the dialog browser (#1651) "Sources", a word from the direction A mock, so the Dialogs tab D214 approved looked missing. The rail now reads Today, Search, Explore, Timeline, Decisions, Wiki, Dialogs, Admin. The route stays `#sources` and `#sources-<capture id>`, so existing links and the summary cards' "Dialog" button keep working. The palette still finds it by "sources".

### Tests
- `logic.test.js`: the rail's labels; "sources" and "dialogs" both reach the view in the palette, and "dia" ranks the Dialogs view first. `smoke.playwright.js`: at 390 px, the Decisions and Dialogs rail entries land on `#decisions` and `#sources` and show their screen's heading, so a missing entry or route fails.

## 2026-12-07 — Generated decision and question files carry a seal CI can check (Mill Board #1712, D248, D249)

### Added
- `docs/design/pack-switch-plan.md`: the approved plan (D248) for switching every pack's DECISIONS.md and QUESTIONS.md to generated exports: inventory, preconditions, per-pack fold, switch order, checks and rollback. Answered legacy questions are frozen, not folded.
- A markdown export (`decisions` and `questions` templates) ends with a seal line, `<!-- remind-me sha256:<hex>; verify: sed '$d' FILE | sha256sum -->`, the SHA-256 of every byte before it (`remind_me_core::export_seal`). CI can spot a hand edit with that one-liner and no store.
- `rusty-remind-me export --verify PATH`: the same check, store-free; exits 1 and says why when the seal is missing or the body changed.

### Changed
- Every generated DECISIONS.md and OPEN_QUESTIONS.md gains one last line, so each changes once when regenerated; `--check` against an unsealed file reports it stale. The `decisions_jsonl` template is unchanged. No tool, argument or template name changed.

### Tests
- `export_seal` unit tests: known hash of `a\n`, byte-stable, edited body is a mismatch, missing or malformed seal. The decisions and questions export tests expect the sealed bytes; the CLI test covers `--verify` on a sealed, an edited and a missing file.

## 2026-12-07 — Serde JSON security update

### Security
- Update the workspace lockfile to `serde_json` 1.0.157 for RUSTSEC-2026-0649 and RUSTSEC-2026-0650. Advisory checks and the existing Rusty Mill library pins are unchanged.

## 2026-12-07 — Explore: an empty topic tree says so; the Source filter stays on the page

### Fixed
- An empty Explore root with no filters set said "Nothing here under these filters". It now says that this server's topic tree has not been built. A filtered empty level keeps the filter message.
- The Source filter grew to fit its longest source name (263 characters on remindme), so the page scrolled sideways. The filters wrap, and each select is capped at 18rem with an ellipsis.

### Tests
- `sky.test.js`: `skySummary` for an empty root with and without filters, and an empty level below it. `skyStatusLine` stays silent while a read runs, after a failed read, and for a graph read under older filters, so clearing the last filter never briefly claims the tree is unbuilt. A browser check on an empty store with a 262-character source shows no sideways scroll at 1440 or 390.

## 2026-12-07 — Admin gets buttons: POST /api/admin/{verb} behind an admin key scope (Mill Board #1696, D233, D241, D243)

### Added
- `POST /api/admin/{verb}` runs one of the MCP admin group's tools: `backup`, `reindex`, `archive-prune`, `api-key` and `revoke-clients`, through the same core functions (`remind_me_core::admin_verbs`). The body is the tool's argument object; the answer is `{verb, ok: true, result}` with `result` the tool's own JSON. 400 for bad arguments, 401 without a known key, 403 for a key that is not admin, 404 for an unknown verb or a name that does not exist, 405 for anything but POST, 500 when the handler fails. `archive-prune` is a dry run unless `dry_run` is `false`. `reindex` runs synchronously: the API answers nothing else until it finishes (D241).
- A third key scope, `admin` (`read` < `read-write` < `admin`). Only an admin key reaches the admin route; elsewhere it behaves as read-write. The flat `REMIND_ME_API_KEY` stays read-write, so it is refused there (D243). An admin key is issued only on the host: `rusty-remind-me admin api-key '{"action":"issue","name":"ops","scope":"admin"}'`. The MCP `remind_me_api_key` tool and the admin route refuse to mint one.
- Dashboard Admin: the copy-the-command rows are buttons. Server has Back up now, Reindex embeddings (asks first: it holds the API), Check transcript archives (dry run) and Prune transcript archives (asks first), each with its outcome beside it. Keys and clients lists named keys and the remote connector's clients, issues a read or read-write key (shown once, on the page, until dismissed) and revokes a key or a client after a confirm. The admin key is typed per admin session (Start admin session). It is held in the tab's memory only, never in localStorage, and is sent only on admin calls. The ordinary dashboard key is unchanged. The session ends on End admin session, on leaving Admin, on a reload or pagehide, and when the key is refused. Ending it drops the key and any just-issued key, the key list and the outcomes. An admin reply that lands after its session ended or was replaced is dropped, so it cannot bring any of that back. A 401 retry on the ordinary key uses the key just typed. On pagehide the page ends the session, closes an admin form and renders the signed-out Admin at once, before the back-forward cache keeps it, and renders again on restore. A key refused as not an admin key ends the session and gives the host command that issues one.

### Not in this change
- No per-verb routes, no self-update over HTTP, no schema or store change. The MCP tool's schema is unchanged; its `scope` enum still lists `read` and `read-write`.
- A 202 job for `reindex`: a follow-up card if it proves slow.

### Tests
- `admin_test.rs`: every verb refuses read, read-write and the flat key (403) and an unknown key (401); an admin key runs each verb; archive prune defaults to a dry run and refuses `"false"` as a string; an issued key is in the response, not on disk, works as read-write and stops after revoke; an admin key is never minted over HTTP; status codes for an unknown verb, bad JSON, a missing name, an unknown client and GET. Core: scope order and fail-closed parsing, verb parsing. MCP: the tool refuses an admin scope. CLI: only an admin-scoped issue is handled on the host. Node: `ADMIN_ACTIONS`, `adminSummary`; `admin_session.test.js` runs `api.js` alone in a VM with a fake localStorage and fetch to check the admin-session lifecycle, including late replies from an ended or replaced session and the ordinary key's 401 retry. Playwright `admin_teardown.playwright.js` (a disposable context, fake values only): after pagehide neither memory nor the page holds the admin key, a typed key or an issued key, and a restored or back-navigated page shows the signed-out Admin. Playwright `admin.playwright.js` (light and dark, 1440 and 390): the flat key typed as an admin key is refused with the host command, backup and the dry run report, a real prune asks first, a key is issued once, listed and revoked, the admin key never reaches localStorage, and leaving Admin ends the session and drops the issued key.

## 2026-12-07 — Explore: the topic constellation with semantic zoom (Mill Board #1315, D220, D223, D242)

### Added
- **Explore** (`#explore`) opens on the constellation: the top-level topics as stars in a dark inset, sized by how many memories they hold. A click on a star, or scrolling in over it, goes one level deeper: its subtopics and its own memories. Scrolling out at the widest zoom goes back up, and the crumbs jump to any level. Drag pans; the wheel zooms about the pointer. A memory star opens its Item, an entity star its Explore page. `#explore-<name>` still opens an entity, as before.
- Scale without drawing everything: each level is one capped `GET /api/graph` read around its focus (300 nodes), members past the cap fold into one "N more" cluster star that lists them beside the sky through `GET /api/topics/members` (50 a page), and labels thin out as the view zooms out (memories are labelled only when a level has a few, or once zoomed in). Plain canvas 2D, no new dependency (D242).
- Filters: the project chip, category, source and time (past week, month or year), all read server-side through the filters `/api/graph` already takes. Under the sky, the same stars as a list of buttons, for the keyboard and screen readers.

### Not in this change
- No API, MCP or schema change: the view reads the two routes from part 1 (#483). No WebGL: a level never holds more than the cap.

### Tests
- Node `sky.test.js`: the graph query, the cluster star, a deterministic layout inside the box, label thinning, hit-testing, click actions, the summary line. `graph_test.rs` gains an ignored `sky_fixture` that writes a store for the browser test. Playwright `sky.playwright.js` (light and dark, 1440 and 390): the root shows three topics, a canvas click expands one level, a topic over the cap shows 299 memories and a 101-member cluster whose list pages, the category filter is applied by the server, scrolling out goes up, a memory opens its Item; no page errors or 4xx, no sideways scroll, AA contrast off the canvas.

## 2026-12-06 — Primary search keeps dialogs found by their tags; parity reads past the top (Mill Board #1655, D239, D240)

### Fixed
- In `primary`, ranked search (`remind_me_search` with dialogs) and the paged `GET /api/memories/search` missed dialogs that match a query only by their tags or category: those are indexed in `memories`, not in the dialog store's text index. Both now keep the dialogs `memories` matches by tags or category (never by text, which is the store's to match), merged with the store index's hits, each dialog once (D239). Found by the parity probe on the host before the switch; no dialog was ever lost.

### Changed
- `dialogs parity`: the primary side is now what primary search ranks (the tag and category matches, read before the depth cut, plus the index hits; a hit from either lane counts only when the dialog store holds its row, so a stale index entry differs). A query whose tops differ only by ranking, with both sides full and each side's top inside the other side's hits to depth min(10N, 1000), counts as `ranked_apart` (new field, reported, not a finding). A dialog missing from either side is still `differing` (D240).

### Not in this change
- No MCP, REST, schema or store change. The dialog index still holds text only.

### Tests
- `fts.rs`: whole-word phrase matching per field. `db/memories.rs`: the merged page and the conformance test (both backends) keep a tag-matched dialog and move a text-only one to the store's place. `dialog_search_test.rs`: after the strip, primary ranked and paged search find a dialog by its tags and by its text, once. `dialog_parity_test.rs`: a tag-only dialog passes on both paths; one the store lacks differs; a stale index entry with no store row differs; one ranked below the depth still leads primary. Tags match as their indexed JSON text in both search paths. `dialog_parity.rs`: `ranked_apart` versus a missing dialog, and short tops compared whole.

## 2026-12-06 — Timeline: the daily record with hanging times (Mill Board #1690, #764, D220, D221)

### Added
- **Timeline** screen (`#timeline`): direction C's daily record in A's tokens. A day rail on the left holds Today, Yesterday, the five weekdays before and Last week, each with its count; "Any day" opens any past day as its own page (`#timeline-2026-11-03`; a week is `#timeline-2026-11-22+7`, grouped by day). Each entry hangs its local time in the margin and shows its kind as a word, its title and summary, who wrote it, the surface and the project. Decisions are underlined, never marked by colour alone.
- A captured conversation is one entry, however many rows it left (summary, dialog parts, facts drawn from it). **Unfold** opens it in place as StretchText (#1688), from its summary down to the original dialog; **Fold** closes it. Other entries open in `#item-<id>`.
- After any add, edit or delete in the dashboard, the Timeline reads its day and counts again (at once when it is showing, else when next opened), so a day already loaded never shows stale rows. It re-reads from the server whether or not the write took, so a refused write shows nothing new. An unfolded conversation stays unfolded and is read again. The rail's counts behave the same way: a refresh of the same project and day keeps them up until the new ones land, while another project or day hides them at once, so no count shows under the wrong chip.
- Filters: the shared project chip (read server-side) and a writer row (Everyone, then each writer that day with a count). ← and → step a day (or a week) when nothing else has the keyboard; "Newer" stops at today.
- `GET /api/memories` takes `since` and `until`, parsed as search and `GET /api/dialogs` parse them (the read-only window approved on #764). A window lists newest first by instant through the search's dated listing, so visibility rules, the dialog store bound and the other filters (`project`, `category`, `source`, `tags`, `include_sensitive`) hold; raw dialog rows are kept, as in the plain list. A bad bound is a 400. Without them the route is unchanged. Core: `queries::list_memories_in`, which `dialog_browse::list` now also uses.

### Not in this change
- No MCP tool or schema changed. The writer filter is applied in the page over the day's rows, so its counts stay whole; a day over 1,000 rows shows the newest 1,000 and says so.
- The rail's counts load once per day and project; they do not refresh as memories arrive.

### Tests
- `memories_window_test.rs` (new): a day window with `until` exclusive and raw dialogs kept, the project chip, paging with a whole-window total, `source` and `category` inside a window, sensitive rows, a bad or backwards bound, and no window being the plain list. `dialogs_test.rs` passes unchanged over the shared path.
- `timeline.test.js` (new, Node; CI now runs every `dashboard_js/*.test.js`): periods and their routes, local-midnight windows across a month, labels, the rail, stepping, hanging times, writer labels, conversation grouping and its lead row, writer counts and day groups. Passes in UTC and Pacific/Auckland.
- `timeline.playwright.js` (new, run by hand against a seeded server): a memory added from Search shows on return to a loaded day, one added on the Timeline shows at once, a refused add (500) changes nothing, and one deleted from its own screen is gone on return, each with the rail count following (fails without the refresh, passes with it); with the rail's count reads held back, switching project shows no counts until the new project's land and then its own total, and a same-project refresh keeps the old count up (fails without the fix, passes with it); the rail and counts, hanging times, unfold to Original and fold, the writer and project filters, ← and →, a past day and Last week, AA contrast in light and dark with a conversation open, and no sideways scroll at 390 px. Passed.

## 2026-12-06 — The Item screen: content first, where it came from, and its history (Mill Board #1691, #764, D220, D223, D235, D238)

### Added
- `#item-<id>` is now the Item screen of direction A. The memory reads as StretchText, opened at the Facts rung. Beside it, a quiet column says who wrote it and through which client, its session, rung and source (with a link to its dialog), type and category, project, topics, entities (each links to Explore), references (issues and PRs link to GitHub, URLs open), vitality and confidence, its validity window, whether it is sensitive, and when it was saved and edited.
- Actions under the content: Edit, Remind me, Reclassify (sets `memory_type` through `POST /api/memories/bulk/reclassify`) and Delete behind a confirm. A refused delete or reclassify, such as a dialog row's, now says why.
- History: every revision, newest first, with which fields the edit after it changed (content, category, tags, metadata, sensitive, project) and the version itself. "Restore this version" reverts to it; the replaced text becomes the newest revision, so a restore can be undone the same way.
- "Was it useful?" Helpful and Unhelpful buttons, which say the new vitality.
- A sensitive memory's content stays hidden, in the ladder and in every revision, until "Reveal content" is pressed; Edit and Remind me wait for the reveal too, because their forms show the content. A version that was itself marked sensitive stays hidden even after the memory's flag is cleared, behind "Reveal earlier versions". "Hide content again" hides it.
- `GET /api/memories/{memory_id}/history` (D223, approved read-only by Nano on #764, 2026-12-04): `{memory_id, revisions, entities, topics, references}`. `limit` defaults to 20 and is capped at 50 (D235). An unknown or deleted memory is a 404. Built on `remind_me_core::provenance::trail`, which only reads what the store already holds. No MCP tool or schema change.
- `POST /api/memories/{memory_id}/revert` with `{revision_id, reason?}` and `POST /api/memories/{memory_id}/feedback` with `{signal, query?}` (D238, approved by Nano 2026-12-06). They call `history::revert` and `vitality::record_feedback`, the paths `remind_me_revert` and `remind_me_feedback` take, so a revert keeps its rules (a revision first, quarantine kept, dialog rows refused). A missing memory or revision is a 404, a revert that changes nothing a 200 with `status: no_change`, a refused one a 400; unknown body fields are refused. No MCP or schema change.

### Tests
- `history_test.rs` (new, 11 tests): links, topics and references; one revision per edit, newest first; the cap of 50; 404 for unknown and deleted; a bad limit is a 400; revert restores and can be reverted, no change, another memory's revision is a 404, bad bodies are a 400; feedback moves vitality both ways, bad signal 400, unknown memory 404; the key is required.
- `item.test.js` (new, 10 Node tests): which fields each revision changed (key order is not a change, pre-v33 revisions skip project), reference links (only http(s) and GitHub `owner/repo#n`), validity, the metadata rows, what revert and feedback answers say. CI now runs every `dashboard_js/*.test.js`.
- `item.playwright.js` (new, run by hand against a server): opens at Facts, the metadata rows, one revision per edit, reclassify by keyboard, Helpful, restoring a version, the sensitive gate in ladder, history, Edit and Remind me, a sanitised memory's sensitive earlier version, AA contrast in light and dark, 390 px without sideways scroll, an unknown id. Passed five runs in a row.
- `smoke.playwright.js` waits for the new screen when the palette opens a memory; `dashboard_test.rs` checks the two new files are served after `views.js`.

## 2026-12-06 — Search: filter chips, plain-English dates, StretchText results, saved and watched searches (Mill Board #1689, #764, D220, D237)

### Changed
- The Search screen (`#search`) replaces Browse. The rail's box holds the query; removable chips under the heading narrow it: project, category, tag, entity, type, writer and date. "+ Filter" adds one from a short form; each chip has a remove button and "Clear all" takes them all off. Date chips are plain English: Today, Yesterday, Past 7 days, Last week, Past 30 days.
- Results page 20 at a time with Previous and Next, through the API's `limit`/`offset`. The old 200-row list is gone.
- Each result is a StretchText card (#1688) opened at its first rung with text, with its writer, surface and time above it, and an Open link to `#item-<id>`, where the edit, reminder and delete actions are. A capture's dialog and summary are read only when the card's depth is changed.
- The side lists categories, counts on this page by type, writer and surface (type and writer add a chip), saved searches (one click runs one, with its chips) and popular tags.
- "Save search" and "Watch for new matches" save the query with every chip.
- A saved search's window runs as stored, whatever it is: a date phrase shows as its chip, and an RFC 3339 time, an age such as `2d`, or an `until` shows as its bounds rather than being dropped. Changing the project returns to the first page.

### Fixed
- `GET /api/memories/search` no longer returns sensitive memories. They were hidden from `GET /api/memories`, MCP search, the brief and the digest, but the paged search admitted them, for typed queries on `main` and, with this change, for filter-only browsing too. The route has no opt-in; `?include_sensitive=1` stays on the list only.

### Added (D237, approved by Nano 2026-12-06)
- `GET /api/memories/search` takes `project` (any case), `written_by` (exact), `memory_type` and `since`/`until` (RFC 3339, an age or a date phrase, as MCP search reads them). A blank `q` with any filter lists the filtered memories newest first; with no filter at all it is still a 400. A bad value is a 400 naming it. Read-only and additive: without them the route behaves as before.
- `POST /api/saved-searches` takes `entity`, `project`, `written_by`, `memory_type`, `since` and `until`, kept in the existing `filters` JSON (no column, no schema change) and honoured when the search runs or is polled. Dates stay as typed, so a saved "past 7 days" keeps rolling. No MCP tool changed.

### Tests
- `search_chips_test.rs` (new): each chip on a query, a chip without a query, exact writers, date phrases, 400s for bad chips, a saved search that keeps and runs its chips, and a sensitive memory kept out of a query and of a chip alone.
- `memories.rs`: a unit test for the page filter's project, writer, type and window.
- `search.test.js` (new, 14 Node tests): requests, chips, date phrases, saved-search round trip, facets. CI now runs every `*.test.js`.
- `search.playwright.js` (new, run by hand against a seeded server): a query with two chips gives paged results, chips come off cleanly, a card moves through its rungs, Next pages past 20, a watched saved search runs again with its chips, AA contrast in light and dark, and 390 px. Passed. `smoke.playwright.js` opens a memory's actions from a result's Open link. Passed.

## 2026-12-06 — Today: the dashboard's landing screen, with a control strip, a day feed and what waits on you (Mill Board #1687, #764, D220)

### Added
- Today (`#today`) is the landing screen. A headline names the day, what is new and how much needs you. The control strip shows memories captured today (and the change against yesterday), decisions in the last 48 hours, open action items, and how many things wait on you.
- A feed of today's and yesterday's memories as tickets: the kind is written out beside its colour swatch, then the first line, who wrote it, the project or source, and the local time. A ticket opens the memory.
- Waiting on you, in magenta (reserved for this): decisions due for review (Open), and overdue reminders (Done clears the reminder). Contradiction candidates join this list once `GET /api/decisions` lands (#1692).
- One health line from `GET /api/status`: healthy or what is wrong, the version, the memory count, the last backup, and the wiki compile backlog.
- `GET /api/memories?memory_type=` (#764 API decision, approved by Nano 2026-12-04): only memories of that type; blank means no filter. It is additive, with no MCP tool or schema change.

### Changed
- The reminder windows that Today showed before now sit folded under "All reminders" at the foot of Today.
- The project chip narrows Today's counts and feed. Reviews and reminders still cover every project, and the panel says so.

### Limits
- Counts come from paging existing routes, 100 at a time: up to 1,000 recent memories and 500 action items. Past that, a count shows as "N+".
- No source reports ingest progress yet, so the strip has no ingest cell.

### Tests
- `today.test.js`: 11 Node tests for the day boundaries, the counts, tickets, open actions, the waiting list, the headline and the health line. They pass in UTC, Chicago, Kolkata and Auckland time.
- `memories_test.rs` and the store's list test cover the `memory_type` filter.
- `smoke.playwright.js` checks that Today is the landing view, that its numbers match the API, that Done clears an overdue reminder, that a memory added from Today joins the feed and the count, and that a ticket opens its memory by keyboard.
- Today refreshes after every add, edit, delete, reminder change and chip change (all go through `loadMemories`). The headline keeps the "N+" of a capped count.

## 2026-12-06 — The Decisions screen: open, due for review, contradicted and resolved, with review and resolve in place (Mill Board #1692, #764, D223, D232, D234)

### Added
- The Decisions view (`#decisions`). A strip counts four groups and filters to one: Due for review, Contradicted, Open and Resolved. Each decision is in exactly one, first match wins: resolved (any outcome, a replacement, or a review that found it reverted), contradicted, due, then open (D232). Due and contradicted sit in a magenta "Waiting on you" box; magenta marks nothing else, and every state is also written out. Each decision shows its D-number, project, day, tag, review state, statement, rationale, what it replaces or was replaced by, and the decisions it may contradict, each linking to the item. The project chip narrows it.
- Review (held up, revised, didn't hold up) and Resolve (done, carded, abandoned, reverted, superseded), with an optional note, write from the screen; the decision then moves group.
- An Action items tab (`#decisions-actions`): owner, due, status and an overdue flag, open items first. It reads `GET /api/memories?memory_type=action_item` (D223 (1), added by #1687) and keeps only action items. When the page is not the whole list (the filter is not there yet, or more pages remain), it says so and marks the count with a `+`.
- `GET /api/decisions` (D223 (3), approved by Nano 2026-12-04): counts per group and each decision with its group, review state and due date, outcome, supersedes chain and contradiction partners. Live decisions by default; `?include_resolved=1` adds the rest; `?project=` narrows, case-insensitive. Sensitive and quarantined decisions are never listed, and a replacement is named only when it is a listed decision itself. Read-only. Contradictions are found in one pass over the contradiction queue's entity pairs plus same-claim pairs, by the same rule as the check on save, rather than one link scan per decision.
- `POST /api/memories/{id}/review` (`{review, note?}`) and `POST /api/memories/{id}/resolve` (`{outcome, note?, superseded_by?}`) (D234, approved by Nano 2026-12-06): thin wrappers over `review::record_review` and `resolve::resolve_memory`, the paths `remind_me_resolve` uses, so a reverted review also resolves and demotes. They return the memory with its version; 404 for an unknown id, 400 for what core refuses or an unknown field. They need the API key. No MCP or schema change.

### Tests
- `decisions_view.rs`: grouping and precedence, conflict rules, filters and order (8 unit tests). `decisions_view_test.rs`: the batched contradiction pass finds exactly what `check_on_save` finds decision by decision.
- `decisions_test.rs`: the route's groups, counts, filters and auth, and the two write routes, including refusals that change nothing.
- `decisions.test.js`: 7 Node tests for the screen's logic; CI runs it beside `logic.test.js`.
- `smoke.playwright.js`: on Decisions, a due decision is reviewed from the screen and leaves the due count, and the action items tab opens. It passed on this branch, with the existing contrast, 390 px and no-foreign-host checks.

## 2026-12-06 — Dashboard Admin and Wiki: compile is one button, plumbing moves to Admin (Mill Board #1693, #764, D220, D16, D233)

### Changed
- Wiki is for browsing and reading: the page list, search, the reader with links and backlinks, and edit, delete and new page. Above it, one line says how many memories are pending, next to one "Compile now (local model)" button. The button starts the existing auto-compile run (`POST /api/wiki/compile/auto`, 5 batches a click). Progress, the last run's outcome and any error show under it, and the pages reload when the run ends. The run still starts only from a click (D16).
- The maintainer brief, the watermark and "Mark integrated" moved off the Wiki screen to Admin › Wiki upkeep, behind an Advanced disclosure. The dialog is now called "Wiki maintainer brief" and no longer has the local-model panel.
- Admin has six pages: Server, Stats, Wiki upkeep, Projects, Saved searches, and Keys and clients. Server is the default.
  - Server shows the server status (version, schema, memories, subsystems), storage and backups, and export. The database path shows only here; it is gone from Stats.
  - Stats keeps tiles, bars, vitality, trend, top tags and the digest.
- Backup, reindex, archive pruning, API key issue, list and revoke, and connected clients and revocation are MCP admin tools with no HTTP route, so no button can run them yet. Admin shows the exact `rusty-remind-me admin <verb>` command for each, with a Copy button. Nano chose this for now and one `POST /api/admin/{verb}` route behind an admin-only key scope for later (D233, card #1696).

### Added
- Export download on Admin › Server: JSON or JSONL from the existing `GET /api/export`, fetched with the browser's key.
- `wiki.js` and `admin.js` in `DASHBOARD_SOURCES`, after `forms.js`. `api(path, {raw: true})` returns the response itself, for a download that is not JSON.

No route, query parameter or schema changed.

### Tests
- `logic.test.js`: the compile line (idle, running, failed, finished, stopped), shell quoting of admin commands, that admin actions name only real CLI verbs, export file names, and that the Admin pages are reachable by route and palette (31 tests in all).
- `smoke.playwright.js`: visits the six Admin pages, checks the Wiki compile strip and button, checks that no everyday screen shows the database path, and opens the maintainer brief from Advanced, in light and dark mode.
- `dashboard_test.rs`: the new script order.

## 2026-12-05 — StretchText: read a memory from its title down to the original (Mill Board #1688, #764, D220, D221)

### Added
- `stretchtext.js`: one standalone component for text that unfolds in place, rung by rung. It reads no page global, needs no other file, adds the one global `stretchText`, and injects its own styles using the host's tokens, so Mill Board can take the file as is. Inputs are documented at the top of the file: rungs of `{label, text | list | verbatim | node, missing}` and `{level, label, onLevel, key}`. Each open rung has a "Fold up to …" button (`aria-expanded`); "Unfold to …" controls the next rung; the rung picker takes ArrowLeft, ArrowRight, Home and End; folded rungs are `inert`; `prefers-reduced-motion` turns the animation off. A rung with nothing says why in words ("Not here: …"), and its picker button reads "(none)".
- A **Read** button on every memory card opens the memory as StretchText: Title, Summary, Facts, Original. The ladder (`memoryLadder` in `logic.js`) is built from what the API already serves: the memory, its capture's dialog (`GET /api/dialogs/{capture}`) and that dialog's summary (`GET /api/memories/{id}`). It works for a capture's summary or dialog, a decomposed fact, a memory distilled from a clipped page (`metadata.source_artifact`) and a memory written directly.

### Not in this change
- No route, query parameter or schema changed. Two rungs are therefore missing on purpose and say so: the facts drawn from a capture or a page (nothing lists memories by `source_capture_id` or `source_artifact`), and a clipped page's original (no route reads the artifact store). Each needs an API addition that #764's approved set does not include.
- The reader is a modal for now. The Item screen (#1691) and Search (#1689) will embed the same component once the shell (#1686) lands.

### Tests
- `logic.test.js`: 7 new Node tests for the ladder, including a missing summary, no kept dialog, a clipped page, and that `stretchtext.js` loads without a DOM and exports only `stretchText`.
- `stretchtext.playwright.js` (new, run by hand, no server needed): the component on a bare page holding only its own file. Four rungs, the missing rung, click down to Original and back by each rung's own control, keyboard, inert folds, reduced motion, nothing above moves, 390 px, clamping, and that the file adds no window property. Passed.
- `smoke.playwright.js` now opens the reader on a seeded capture's summary, unfolds to Original, checks AA contrast there in light and dark, and folds back to Title. Passed against a seeded store.
- `dashboard_test.rs`: `stretchtext.js` is served first.

## 2026-12-05 — The dashboard shell: a rail of views, project chips, a command palette and hash routes (Mill Board #1686, #764, D220, D223)

### Changed
- The top bar is direction A's rail: Today, Search, Explore, Timeline, Decisions, Wiki, Sources, then a quiet Admin, plus one search box. Each view has a URL: `#today`, `#search`, `#wiki-<slug>`, `#explore-<entity>`, `#sources-<capture id>`, `#item-<memory id>`, `#admin-<page>`. Back and forward work, and a link can be shared.
- Views whose slices have not shipped show the old screen: Today shows Reminders, Search shows Browse, Explore shows Entities, Sources shows Dialogs, and Admin collects Stats, Projects, Saved searches and the API key. Timeline and Decisions show a short "coming" note naming their cards.
- The search box in the rail is the memory query, from any view; `/` focuses it. Browse no longer has its own box.
- Ctrl+K (⌘K on a Mac) opens a command palette instead of focusing search. It jumps to a view, an Admin page, a project, a wiki page or a memory by id, or searches memories for what was typed. Each view also answers to spoken names, such as "home", "dialogs" or "settings". It works from the keyboard alone.
- A memory's id is a link to `#item-<id>`.

### Added
- Project chips under the rail: All projects, then each active project from `GET /api/projects`. The choice is shared by every screen and kept in the browser. The memory list honours it. Search and the other screens say that they show every project.
- `GET /api/memories?project=` (D223, approved by Nano 2026-12-04): case-insensitive, and blank means no filter, as in `ScopeFilter`. It is additive: without it, the route behaves as before. No MCP tool or schema change.

### Tests
- `memories_test.rs`: the project filter, its case-insensitivity, and that blank is no filter.
- `logic.test.js`: 9 new Node tests for routes, active projects, the project query and palette matching (26 in all).
- `smoke.playwright.js` now visits every rail view and Admin page in light and dark mode. It drives the palette by keyboard to a view and to a memory id, opens a wiki page by URL, and checks that a chip narrows the list and survives a reload. It also checks 390 px on every screen. It passed on this branch.

## 2026-12-05 — The dashboard is plain JavaScript served from the binary: no CDN, works offline (Mill Board #1685, #764, D220, D221, ADR-0042)

### Changed
- `GET /` no longer loads React, ReactDOM or Babel from unpkg.com, or compiles JSX in the browser. The page is plain JavaScript and CSS embedded in the binary: `logic.js`, `dom.js`, `api.js`, `stores.js`, `views.js`, `forms.js` and `app.js`, in that order (`DASHBOARD_SOURCES`). It asks no other host for anything and works offline. The page is about 95 KB; first contentful paint was about 50 ms on localhost.
- Mill Board's tokens and fonts (D220, D221). Light and dark follow the OS, and `data-theme` on `<html>` overrides it. Every text colour passes WCAG AA in both themes; the old muted text was 2.7:1. Light-mode cyan is `#066e9b`, because Mill Board's `#0a7fb3` is 4.47:1 as text on white.
- The API key is asked for in an in-page form instead of `window.prompt`. Requests that get a 401 while it is open wait for it, then retry once.
- Wiki search snippets render as text with bold matches, no longer as HTML.
- Every screen (Browse, Stats, Wiki, Entities, Projects, Reminders, Searches, Dialogs) and every form keeps its behaviour. No route, query parameter or schema changed.

### Added
- `GET /ui/fonts/{file}`: Hanken Grotesk and Barlow Condensed woff2 (SIL OFL 1.1, licence texts beside them), with no key and a one-year `Cache-Control`. A new `Body::Bytes` serves bytes that are compiled in.
- ADR-0042, which supersedes ADR-0008's vendored-JSX and CDN part and keeps its CORS part.

### Tests
- `dashboard_test.rs`:
  - the page asks no other host for anything;
  - every font the CSS names is served as woff2 and is cacheable;
  - the scripts are served in dependency order, with the boot in the last block;
  - the endpoint checks are kept.
- `tests/dashboard_js/logic.test.js`: 17 Node tests for the pure logic. A new CI job runs them and `required-gate` needs it.
- `tests/dashboard_js/smoke.playwright.js` is run by hand (it needs Playwright and a running server). It opens every screen and form in light and dark mode, checks AA contrast on all visible text, checks that 390 px does not scroll sideways, checks that focus is kept while typing, and runs the key form. It passed on this branch.

## 2026-12-05 — The S2 strip and its rollback: `dialogs strip` and `dialogs restore-bodies` (Mill Board #1655, S2b, D219, D225, D229, D231)

### Added
- `dialogs strip` (dry run, the default): for every live store dialog it reads the store blob and checks that it exists, has the row's size, hashes to the row's hash and equals the `memories` text. It reports `would_strip`, `would_free_bytes`, `already_stubbed`, the refusals (`no_store_row`, `blob_missing`, `blob_mismatch`, `body_differs`) and `strip_digest` (sha256 over the sorted id and hash of the rows to strip). Any refusal is a finding.
- `dialogs strip --apply --strip-digest HEX`: refuses unless the mode is `primary`, the plan has no findings and the digest matches, and refuses off Unix (`NotUnix`), where a directory entry cannot be synced. It then takes an engine backup (`pre-strip-<UTC>`), publishes the strip marker durably under the capture write gate (a synced `.partial` renamed into place, then the directory synced; a failed directory sync takes a new marker back, and an earlier marker is never removed), and strips in batches of 256. Each batch re-checks every row's blob inside its transaction, writes the row as a stub (empty text, `dialog_store: true`, `stripped_at`) and deletes its vectors; any failure rolls the batch back and stops the run. At the end every planned row is checked to be a stub with a sound blob.
- `dialogs restore-bodies [--apply]` (dry run by default): writes each stub's text back from the store, checked by hash, and removes the marker once no stub is left. This is the rollback; restoring the pre-strip backup is the last resort.
- `Memories::set_dialog_body`, the only write that changes a dialog row's text: it refuses anything but a store dialog, writes no revision and leaves `updated_at` alone (D231).

### Changed
- After a strip (the marker exists), the database refuses to open in `shadow` or `off`; run `dialogs restore-bodies --apply` in `primary` first (D229).
- In `primary`, the paged HTTP search (`GET /api/memories/search`) takes dialogs from the dialog store's index, as ranked search does, so a stripped dialog is still found by its body. Its filters (category, tags, entity, quarantine) apply to those dialogs too, and `total` counts them. The two lists alternate: `memories` hits in their order, and dialogs best first. The index gives ids only. Each dialog is checked by its filter columns (id, category, metadata, subject, object, liveness), one at a time, and only the dialogs on the requested page are read whole (`MemoryStore::keyword_page_with`). SQLite reads just those columns; the engine can only hand out whole records, so it drops each one for its key at once.
- After a strip, new captures and transcript continuations write their `memories` row as a stub; the text lives in the dialog store only (D231).

### Not in this change
- Running the strip on the host needs its own go, after a week of clean daily `dialogs check --full` in `primary` (D226). Cloud backup uploads only the engine backup, not the dialog package (Q63), and old revisions may still hold dialog text (Q64); both are open.
- `restore-bodies` restores every stub; the design's `--ids FILE` is not built (the rollback is all or nothing).

### Tests
- `tests/dialog_strip_test.rs`:
  - strip, then every read unchanged, a rerun plans nothing, restore dry run then apply brings the text back;
  - a wrong digest, or a mode other than `primary`, is refused before anything is written;
  - a missing or corrupt blob is refused in the dry run and the apply, and its text is kept;
  - after a strip the database opens in `primary` only, new captures are stubs, and a restore lets `shadow` open.
- `dialog_strip::tests`: `set_dialog_body` writes store dialogs only, leaves `updated_at`, and edits stay refused.

## 2026-12-05 — Primary mode shows every dialog's text from the store; checks know stubs (Mill Board #1655, S2a, D219, D231)

### Changed
- In `primary`, every reader that shows or exports a dialog's text takes it from the dialog store, read by id and checked against its hash (`dialog_read::bodies_from_store`, which opens the store once per call):
  - `remind_me_get` (`memory_id` and `memory_ids`) and `GET /api/memories/{id}`, through the new `queries::read_memory_by_id`; write paths keep `get_memory_by_id`;
  - `list_memories`, paginated search, and ranked search: dialog hits get their text before rerank and the token budget, and every shown result is filled before the cut;
  - dated listings, dialog browse (list and read), the session timeline, the export records, the decompose batch snippet, pending wiki sources, the CLI `get`, and the Explore graph's topic members and memory node labels.
- A missing or bad blob is an error, never empty text. `shadow` and `off` read `memories` as before.
- A `memories` dialog row with `metadata.dialog_store: true` is a body-less stub (D219), detected by `dialog::is_stub`. `dialogs check` matches a stub against its store row by the store's body hash, and the cover check takes no hash from its empty text. `dialogs backfill` never appends a stub: one the store lacks is listed in the new `stub_missing` field, which counts as a finding.

### Not in this change
- Nothing writes stubs yet. The strip, `restore-bodies`, the startup refusal and stub captures come in the S2b PR, and running the strip needs its own go (D219, D226).

### Tests
- `tests/dialog_stub_test.rs` uses a hand-made stub:
  - get and list show the store text, while the write path still sees the stub;
  - search finds the stub through the store index and shows its text;
  - browse, export and the decompose batch carry the text;
  - a stub whose blob is gone is an error;
  - the full check takes a stub as matching its store row;
  - a stub the store lacks is a backfill finding and is never appended.

## 2026-12-05 — Parity probe for the dialog store switch (Mill Board #1655, D228)

### Added
- `rusty-remind-me dialogs parity --queries FILE [--limit N]` is read only and goes through the running daemon. Each query in FILE (one per line; blank lines and `#` comments skipped) runs against dialogs on both read paths: the `memories` keyword index, which `shadow` ranks, and the dialog store's keyword index, which `primary` ranks. Both sides see every dialog whose text the store keeps, so the probe compares the indexes, not visibility. The design's pass rule applies: the same dialog ids in each side's top N (default 20, at most 100). The report lists both sides per query and counts `differing` (findings, exit 1), `order_differs` (reported only, since the two indexes score different corpora) and `empty` (no hit on either side). A run where every query is empty is a finding too: it shows nothing. The per-query lists name dialog ids (sensitive and quarantined ones included) and carry the query text, so they stay with the operator; share the counts only. It runs in any mode, so it can run in `shadow` before the cutover. It opens the dialog index read only and never creates it or its schema: a missing or unbuilt index is an error. Read only covers dialog data and the index schema, not the shared lock file beside the index or SQLite's own sidecar files.

### Tests
- `tests/dialog_parity_test.rs`: both paths agree on a shadow vault; a dialog whose `memories` text and store text differ fails and names its queries; no queries or a bad limit is refused; a missing index, or an unbuilt index file (left as it was), is an error; a run where every query is empty is a finding. CLI: flag parsing and the query file format.

## 2026-12-05 — Explore graph reads: topic members and the focus-node graph (Mill Board #1315, D223)

### Added
- `GET /api/topics/members`: one page of a topic's memories, newest first, optionally with its subtopics (`below=true`). `limit` at most 200; filters `project`, `category`, `source`, `since`, `until`.
- `GET /api/graph`: the capped neighbourhood of one focus node for the dashboard's Explore view. Root: the top-level topics with subtree counts (depth 2 adds subtopics). Topic: its subtopics, then its own members. Entity: related entities within `depth` hops, then the memories linked to it. Memory: its topics and entities (depth 2 adds their relations). `depth` 1-2 and `cap` 1-500 nodes are clamped; `truncated` says when the cap cut the answer, and an edge is returned only when both its ends are. Node counts leave out hidden memories but not the caller's filters; a relation ending at a topic shows the topic node and is not walked through.
- Both are read-only and additive (Nano's #764 API approval, D223): no MCP tool, schema or existing-route change. Deleted, superseded, sensitive and quarantined memories and the topic tree's own claims never appear. The logic lives in `remind_me_core::graph_view`; `topic_curate::level` now shares its rollup with it.

### Not in this change
- The Explore view itself (#1315 parts 2 and 3): it builds on the plain-JS dashboard from #1685, #1686 and #1688.

### Tests
- `graph_view` unit tests: paging, filters, hidden memories (in lists and in node counts), limit and cap clamps, a relation walk cut by the cap, relations ending at a topic, depth clamp, empty store, unknown and malformed focus, each focus kind's nodes and edges.
- `tests/graph_test.rs`: the HTTP contract (defaults, caps, filters, 400 and 404).

## 2026-12-05 — Rebuild check reads the dialog store in primary mode (Mill Board #1655, D133, D224, D227)

### Changed
- `dialogs rebuild-check` (D133) in `primary` takes the dialog store as its source: each live `memories` dialog row whose text the store keeps is replayed and compared with the store's body, read by id and checked against its hash, never with the `memories` text. Summary halves filed as dialogs still use `memories`. `shadow` and `off` are unchanged.
- New report fields: `source` (`memories` or `store`); `store_only_skipped`, store rows with no live `memories` row, counted and not replayed (D224); `missing_from_store`, live dialog rows the store lacks; `blob_unreadable`, store rows whose blob is missing or fails its hash. The last two are findings. A capture with such a row is not also listed as an orphan, and its skeleton is not checked. A missing dialog store in `primary` is an error.

### Not in this change
- No CLI, MCP or schema change. Stubs left by the S2 strip are tested with the strip's own PR.

### Tests
- `tests/dialog_rebuild_test.rs`: primary and shadow give the same counts on one vault; a store-only row is skipped; a dialog the store lacks is a finding in primary only; a missing blob is a finding and nothing is replayed from `memories`; primary with no dialog store is an error.

## 2026-12-04 — Primary mode reads dialog text from the store; after-switch check (Mill Board #1655, D76, D211)

### Changed
- In `primary`, every capture read (`get_capture`, and through it decompose, skeleton and the transcript recapture bookkeeping) takes a dialog row's text from the dialog store by id, checked against its hash (`dialog_read::body_from_store`). The `memories` row still supplies the title, tags, sensitivity and links. A dialog the store does not hold is an error, never the `memories` text. `shadow` and `off` read `memories` as before.
- `dialogs check` and the check on open, in `primary`: `unresolved_capture` lists live non-dialog memories whose `capture_id` names no dialog in the store (D76's after-switch check), and counts as a finding.

### Not in this change
- The rebuild check (`dialogs rebuild-check`, D133) still takes `memories` as its source in every mode; moving it to the store in primary is a follow-up.
- A dialog fetched by id (`remind_me_get`) or shown in a search hit still carries the `memories` text; that only differs after the S2 strip, which has its own PR and go (Q61, D219).

### Tests
- `tests/dialog_primary_test.rs`: primary reads the store's text and shadow the `memories` text for the same row; a dialog missing from the store is refused in primary; an unresolved `capture_id` is a finding in primary only; switching shadow, primary, shadow, primary loses and duplicates nothing (store count, one store row per capture, reads in both modes, full check clean in both).

## 2026-12-04 — Primary mode ranks dialogs from the dialog store's index (Mill Board #1655, D81, D212)

### Changed
- In `REMIND_ME_DIALOG_STORE=primary`, a ranked search that admits dialogs (`include_raw`, the `dialog` category, or `session_id`) takes them from the dialog keyword index, not from `memories`. Each hit is the live `memories` dialog row, held to the search's own filters (sensitivity, category, scope, window, tags/entity/topic/repo, quarantine, vitality), so a store row with no visible `memories` row is never returned (D175, D213). Dialog and non-dialog keyword hits are merged by rank into one keyword list (the two indexes' bm25 values come from different corpora and do not compare); a dialog hit takes the bm25 of the non-dialog hit at its rank.
- Semantic search over dialogs stops in `primary` (D81 is keyword search); facts and other memories still rank by keyword and meaning. `shadow` and `off` are unchanged, so setting the mode back restores hybrid dialog search.
- A dialog store with no index file in `primary` is an error naming `dialogs reindex`, never a silent fall back to `memories`.

### Not in this change
- Dialog bodies (`get_capture`, skeleton, decompose, recapture bookkeeping) still read from `memories`: the next PR of #1655.

### Tests
- `tests/dialog_search_test.rs`: on one vault, primary returns the same dialogs and facts as shadow for several queries; dialogs stay out without `include_raw`; a sensitive dialog is hidden unless asked; a store-only dialog is never shown; a missing index errors in primary and is not read in shadow.

## 2026-12-04 — Dialog keyword index (Mill Board #1655, D212)

### Added
- `dialog_index`: a contentless FTS5 keyword index over dialog bodies in a derived file, `<database file name>.dialogs/dialogs-fts.sqlite3`. The dialog store's own file and schema are unchanged (D3); the index only reads the store and can be deleted and rebuilt at any time.
- Filled after each append to the store (shadow and primary); a failed index write is logged and counted, never fails the capture. Caught up from the store once per node open on a background thread (not in `off`).
- `rusty-remind-me dialogs reindex [--full]` (daemon op `DialogsReindex`): catches up, or with `--full` empties and refills the index in place in one transaction (readers keep the old index until it commits; the file is never swapped under an open connection), then catches up with rows appended meanwhile. Prints `{rows, indexed, already, unreadable, rebuilt}`; exits non-zero when a body blob is missing, does not match its row's hash and size, or is not UTF-8 (`dialogs check` reports the blob itself). A damaged body is never indexed, so a later pass indexes the repaired one. Only an index file SQLite reports damaged (not a database, corrupt, or failing the integrity check after a failed refill) is deleted and made again, and only while no other connection holds it; every index connection holds `dialogs-fts.sqlite3.lock` shared and recovery takes it exclusive. A damaged index in use is reported as needing offline recovery. The damage is checked again under the exclusive lock, so a second repair never deletes the sound file a first one already made. A failed commit or rollback of the rebuild transaction is followed by a second rollback, and the error reports both failures (the refill's error is kept, not masked); if that second rollback fails too, the connection is closed (SQLite rolls the transaction back on close) and every later call on it fails, so nothing more is done inside it. A busy, locked or I/O failure, or a check that cannot run, leaves the index and its sidecars untouched.

### Not in this change
- Search does not use the index yet; that is the next PR of #1655.

### Tests
- `tests/dialog_index_test.rs`: indexed on append in shadow and primary, summaries left out; off indexes nothing; catch-up is idempotent and leaves the store's file byte-identical; catch-up on open fills a missing index; a full rebuild replaces a file that does not open and one whose pages are damaged past the schema, leaves the index and sidecars untouched when its open meets a lock or its refill finds the index busy, leaves a damaged index another connection holds for offline recovery, a failed refill rolls back and frees the connection, a repair on stale evidence keeps the sound replacement, a transaction whose rollback and retry both fail closes its connection and the half-written rows are gone, and in place drops what the store does not hold while another connection stays open; a missing body is reported; a damaged body is not indexed until repaired; no store is `None`.
- Unit: index once per id, `replace_all` commits or leaves the index as it was, any-word match, punctuation-only and zero-limit queries, bm25 order; CLI parsing of `reindex`.

## 2026-12-04 — Dialog store mode: shadow by default, primary on request (Mill Board #1655, D211, D213, D218)

### Changed
- `REMIND_ME_DIALOG_STORE=off|shadow|primary` picks how captures use the dialog store. The default is now `shadow` (it was off): every captured dialog is also appended to `<database file name>.dialogs/` and a store failure only warns, as `REMIND_ME_DIALOG_SHADOW=1` did. `REMIND_ME_DIALOG_SHADOW` is still read when the new setting is absent (`1` shadow, anything else off); when both are set the new one wins, with a warning. An unknown value warns and reads as `shadow`.
- `primary` writes the dialog store first, for first captures and transcript continuations. If the store does not take the dialog, the capture fails with the error and writes no `memories` row and no summary (D76's fail-closed order). `memories` still gets the row afterwards, so setting the mode back to `shadow` loses nothing.
- `dialogs check` and the check on open: in `primary`, a store row with no `memories` row is reported as `store_only` (a capture whose second write did not land) instead of `no_memory`. It counts as a finding only once it is over an hour old and no later capture covers it (`store_only_stale`, D213). A rerun never completes the row, since it mints new ids; an old row whose session has a later dialog in `memories`, or whose text a `memories` dialog holds, is `store_only_covered` and not a finding (D224). Shadow and off report `no_memory` as before.

### Not in this change
- Search and capture reads still use `memories`; reading dialogs from the store, the derived keyword index and the after-switch checks are the next PRs of #1655. Nothing on the remindme host changes until Nano's cutover go.

### Tests
- `tests/dialog_shadow_test.rs`: the settings read as documented; shadow by default; off by either setting; primary writes the store and `memories` and checks clean, first capture and continuation; a store failure fails the capture and leaves no rows, first capture and continuation; store-only rows in primary versus `no_memory` in shadow.
- Unit: mode parsing; the store-only grace boundary and an unparsable time.

## 2026-12-04 — One global log for decisions and questions (Mill Board #1674, D205, D207 to D210)

### Changed
- `decision_ref: "next"` takes the next **global** number, D1001 and up, one sequence for every project. It scans every row that holds a `decision_ref`, whatever its type or state, tombstones included, so neither a retype nor a resolve frees a number. A store holding only legacy D443 issues D1001. ADR-0041 has the details.
- Only `next` issues a global number. Any write that would give a row a `decision_ref` or `question_ref` of 1001 or above that it did not already hold is refused, on any type: add, import, distill, update, normalise and the import fill. A hand-picked number below 1001 is a legacy number, checked per project as before.
- A numbered write is checked. Its project must be registered (`remind_me_project`), and the row is stored under the project's canonical name. A numbered decision also needs `tag` stated, default or agreed (after normalising), and a non-empty `source`. Legacy and unnumbered writes are not checked.
- An update keeps an issued global ref (D207). Leaving it out of replaced metadata keeps it. Clearing it, changing it or retyping the row is refused. An update of a numbered row reruns the checks above (D209). `remind_me_reclassify` and REST bulk reclassify list a numbered row as refused instead of retyping it.
- `decisions import` accepts a global ref only when a stored decision in the same project already holds it, and then only fills that row. Any other global ref is reported as "global number not issued by the server". Global refs are never renamed or prefixed. A link to a global number held in another project is reported as ambiguous. Refs of any width parse, so D10000 and up round-trip. `decisions normalize` never proposes a global ref or a retype around one.
- Exported DECISIONS.md files gain one header line: "D1001 and up are global; lower numbers are this project's legacy numbers." Every generated pack reads as stale until it is regenerated.

### Added
- `memory_type: question`. It needs `metadata.blocking` (`"y"` or `"n"`; a bool is normalised) and a project. `question_ref: "next"` numbers it from Q1001. It can only be resolved `abandoned`, and it never goes dormant.
- `metadata.answers` on a decision lists the questions it answers. An entry of Q1001 or above must name a live question.
- Export templates `questions` (an OPEN_QUESTIONS.md list: open, then answered, then abandoned, each state derived from live decisions) and `decisions_jsonl` (one JSON object per decision row, non-live rows included with `live: false`). Both are available through MCP `remind_me_export_memories` and `rusty-remind-me export --template`.
- `REMIND_ME_GLOBAL_REFS=paused` is the rollback. It refuses `next` with "global numbering is paused; save without a ref" and leaves the guard in force. Any value other than `on` or `paused` also refuses `next`.

### Not in this change
- Legacy backfill (Q55), `--fold` and unlinked-superseded passes (Q56), cross-project supersession (Q54), a high-water mark against reuse after a hard delete (Q49), `next` on update (Q48), the LEL stamp, and the order in which packs switch.
- The pre-cutover check that no legacy log has reached 1001 is a read-only run before deploy, not code here.

### Tests
- `tests/decision_ref_test.rs`: one sequence across projects; legacy D443 only gives D1001; D999 plus D1001 gives D1002; a retyped global row still blocks reuse; explicit global refs refused on add with nothing written; unregistered project, bad tag and empty source refused; canonical project stored; update keeps, refuses clearing, changing and retyping, and rechecks; reclassify refuses only numbered rows.
- `tests/decisions_backfill_test.rs`: import matches an issued number only in its own project; a fill is a numbered write; repeated global refs are never renamed or prefixed; cross-project links are held; normalise never proposes a global ref.
- `tests/question_test.rs`, the forwarded-call test in remind_me_mcp, `tests/decisions_log_test.rs` (questions list states, `decisions_jsonl` rows), unit tests for the allocator, guard, pause switch and update rules, and a store conformance test for `ever_holding` on both backends.

## 2026-12-04 — Browse and read dialogs in the dashboard (Mill Board #1651, D214, D215)

### Added
- `GET /api/dialogs`: dialog rows newest first, a page at a time (`limit` default 50, max 100; `offset`), with `since`/`until` parsed as search parses them (since inclusive, until exclusive; a date names the whole day). A bounded window goes through the dated listing the dialog store bounds (#1650, D172, D175); an unbounded one is the ordinary `memories` list. Both give `total`. A dated window is in exact time order: it sorts the window by `created_at` as instants (search orders it by validity and trust). The unbounded list keeps the `memories` list order, `created_at` as stored text like `GET /api/memories`, which can misplace rows stored in different UTC offsets (imported timestamps); the dashboard says so and points to a date range for exact order. Items are `{id, capture_id, source, created_at, title, chars, preview}`: a 280-character preview, never the body. A bad bound or a dialog store the dated listing cannot read is a 400.
- `GET /api/dialogs/{capture_id}`: the capture's dialog read whole from `memories` (the record in the D82 shadow phase), every dialog row in `chunk_index`, then time order, plus the summary's id and title. Visibility is per row, as on every `memories` read: a sensitive (unless `include_sensitive=1`) or quarantined row is left out of the reader as it is out of the list, so every listed row opens and no hidden row shows; a capture with no visible dialog row is a 404.
- Both are read only, as `include_sensitive` is on `GET /api/memories`. Core module `remind_me_core::dialog_browse`.
- Dashboard: a Dialogs tab (newest first, From/To day filter, Newer/Older paging) and a read-only reader. A summary card carrying a `capture_id` gets a "Dialog" button that opens its dialog.

### Not in this change
- No MCP tool, no edit or delete (D13, D17), no change to the dialog store; the reader reads `memories`, and the store only bounds a dated window. The store read path stays card #1655's switch work.

### Tests
- `remind_me_api/tests/dialogs_test.rs`: empty store, empty range, since inclusive and until exclusive, a bad and a backwards window, paging with `has_more`, a dated window kept newest first when confidence would rank it otherwise, sensitive rows hidden by default in both list paths, a 200,000-character dialog listed as a 280-character preview and a long dialog read back whole, chunk order, an unknown capture, a sensitive part left out of list and reader, a capture with only hidden rows (sensitive or quarantined), and no write methods.

## 2026-12-04 — Import a claude.ai data export as dialog captures (Mill Board #1652, D216, D217)

### Added
- `rusty-remind-me import-claude-export PATH` (daemon op `ImportClaudeExport`) captures a claude.ai data export with no model tokens. PATH is the export's `conversations.json` or the unzipped export folder. claude.ai chat and voice run no hooks, so this is their zero-token path (D216).
  - Each conversation becomes one capture keyed `claude-ai:<conversation uuid>`, with reason `claude-export` and no cwd or project. It uses the folder watcher's capture (`capture_unless_held`, `Replace::IfLonger`), so importing a later export captures new conversations once and adds only the new turns of one that grew (append-only, D13).
  - The capture writes the usual mechanical summary, which waits in the undecomposed backlog for the routine.
  - A long conversation is captured in steps, as a hook captures a growing session: a first capture of at most 200,000 transcript bytes (so its dialog is not cut to `MAX_DIALOG_CHARS`), then continuation steps of at most `MAX_TRANSCRIPT_BYTES` each. Only lines that carry a message count toward a step, and the first capture's contiguous source span (lines between its messages included) is also held to `MAX_TRANSCRIPT_BYTES`, so every archived source span stays replayable. A conversation with one message too large for its step is listed in `failed` and nothing of it is stored.
  - A conversation without a user turn and an assistant reply is counted in `skipped_trivial` and not stored.
  - A conversation that cannot be stored (no uuid, a store error) is logged to stderr and listed in `failed`; the rest still import, and the command exits 1 after printing when `failed` is not empty.
  - Prints `{imported, refreshed, unchanged, skipped_trivial, failed}`.

### Not in this change
- No zip reading: unzip the export first (reading it directly would add a dependency).
- auto_capture guidance is unchanged and still sends the dialog until this import is proven (D216), so a chat captured both ways exists twice (D217).
- No MCP tool and no watcher on an export folder.

### Tests
- Unit (`claude_export`): step cutting; a 600 KB conversation keeps every turn once and re-imports as unchanged; an oversized message is reported with nothing stored; a first import and an identical re-import; a grown conversation gains only its new turns; trivial conversations are skipped; one failed save while the others import; folder or file path, and refusals.
- CLI: argument parsing and the non-zero exit on any failure.

## 2026-12-02 — Quarantine and tier-weighted search (Mill Board #1442, D202, D203)

### Added
Builds on the trust-tier module from the entry below.

- Search multiplies each hit's score by its tier's weight, after validity and confidence (defaults 1.00 / 0.95 / 0.90 / 0.85 / 0.85). `trust.json` beside the store (or `REMIND_ME_TRUST_FILE`) tunes them, re-read per search; keys left out keep their default; a file that does not validate (a factor outside (0, 1], an unknown key, a lower tier above a higher one) falls back to the defaults. `remind_me_server_status` reports it under `trust` (`off`, `unusable` with the reason, or `ready`, and the weights in force).
- Quarantine (`remind_me_core::quarantine`), in `metadata`, no schema change: `metadata.quarantined: true` and a server record `metadata.quarantine = {at, by, reason}` (plus `released_at`, `released_by`).
  - `remind_me_search` takes `include_quarantined` (default false; also allowed on a dated blank-query search). The three expansions (`expand_entities`, `include_neighbors`, `expand_co_retrieval`) follow the same rule, before their caps. Listings, briefs and the prompt hook, the digest, dead-end warnings, persona promotion and the decisions log always leave held memories out. `get` by id returns them with the flag.
  - Any writer may quarantine, at add or with `remind_me_update`. A metadata replacement that leaves the keys out keeps them. The record is the server's on every memory, held or released: a caller's copy is dropped and the stored one kept, and a hold after a release keeps the earlier record under `previous`. A non-boolean flag is refused.
  - Only a human-tier writer may release: `rusty-remind-me quarantine release <id>` (daemon op `QuarantineRelease`). A model, hook, importer or capture-token writer setting `quarantined: false` is refused and nothing is written.
  - Non-raw memories written with the capture-only token are quarantined at write (reason `capture-only credential`); dialogs and skeletons are never marked (D13, D80). Anything that token later rewrites, such as a session summary it refreshes, is held again even if it was released.
  - The rules hold at the store's one edit boundary (`Memories::apply_edit`), so every edit path follows them, the work-log refresh included. A revert (`remind_me_revert`) follows them too: it keeps a hold and cannot release one. A held fact is not promotion evidence (scenario candidates leave it out, and promoting one is refused) and supersedes nothing, whether by decompose or by annotation.
  - The paged HTTP search (`GET /api/memories/search`) leaves held memories out of its page and its total; it has no opt-in.
  - `remind_me_decompose` holds facts drawn from a capture-token session (reason `derived from capture-token dialog`), and a held fact never supersedes a live one. Answers Q23.
- `docs/routines/session-ladder.md` says so.

### Not in this change
- The wiki compile still reads every live memory as a source; holding quarantined ones out there needs its watermark and count to agree, a follow-up.
- No dashboard release action yet (D203 names one); the CLI is the release path.
- Whether a model or hook may quarantine a human-tier memory is open (Q53); until it is answered, any writer may (D203).

### Tests
- Unit: tier ordering and prefix mapping, unset and unrecognised writers, the capture-token pin and a look-alike, weights (defaults, partial overrides, refusals), the three config states; quarantine on write and edit (forged records, replacements, releases by each tier, bad flags).
- `tests/quarantine_test.rs`: search excludes and `include_quarantined` restores; listing count agrees with the page; capture-token writes held, dialogs not; a bad flag refused at write; only a person releases, by update or the release call; a higher tier outranks an otherwise equal hit; decomposed facts from a capture-token session are held and supersede nothing; expansions; a revert keeps the hold; a held fact is refused as promotion evidence; a capture-token summary refresh is held again; the paged API search leaves held memories out; an annotated held fact supersedes nothing; a direct metadata edit keeps the hold and a model cannot release through it.
## 2026-12-01 — Writer trust tiers, library slice (Mill Board #1442, D201)

### Added
- `remind_me_core::trust`: `Tier::of(written_by, client)` ranks a memory's writing channel `Human > Model > Hook > Importer > Untrusted`. The D67 capture-only credential (`remind-me-capture-token`, exact name part as D68) is `Untrusted` whatever the writer; an unset `written_by` reads as `Model` so old rows are not demoted; an unrecognised value is `Untrusted`.
- `TrustWeights` (defaults 1.00 / 0.95 / 0.90 / 0.85 / 0.85), parsed from JSON with per-key defaults; refuses factors outside `(0, 1]`, unknown keys, and a lower tier weighted above a higher one. Every `Deserialize`, direct or nested in another config, goes through the same check (`serde(try_from)`), so no invalid value can be built.
- Nothing reads it yet: search, update, ranking and the quarantine flag wait on Nano's approval of the design (D3, D17; Q50).

### Tests
- Tier ordering, prefix mapping, unset and unrecognised writers, the capture-token pin and its look-alike, default weights, partial JSON overrides, refused weights, and the same refusals through direct and nested deserialization.

## 2026-12-01 — Distil clipped pages into `research` memories with the local model (Mill Board #1311 step 2, D197, D198)

### Added
- `rusty-remind-me research distill [--limit 1-20] [--dry-run]` (daemon op `ResearchDistill`). It sends up to `limit` stored artifact versions that aren't distilled yet, oldest first, to the wiki compile's local model (`REMIND_ME_WIKI_LLM_URL` / `_MODEL` / `_TIMEOUT_SECS` / `_MAX_TOKENS`). Each answer is written as ordinary memories in category `research`, source `distill`:
  - one summary (`memory_type: reference`, content "<title>: <summary>");
  - one memory per fact (`memory_type: fact`).
  Each memory carries the page's tags plus `raindrop`, `metadata.source_artifact` (the link back to the version), `metadata.occurred_at` from the page's published date, and `metadata.distill` (role and whether the page was cut). Topics come from the normal write path (#1188), and search finds the memories like any other.
- Guards: the answer's summary must be non-empty and at most 2,000 characters, with 1 to 12 facts of at most 500 characters each. A refused answer, a timeout or a reply cut at the token limit gets one retry with the reason as feedback. A second failure is reported, writes nothing, and leaves the page pending; the run goes on to the next page.
- Pages longer than 40,000 characters are cut and their memories say so (`distill.truncated`, #743).
- Resumable with no new state: the summary's memory id is derived from the artifact version's id, so a rerun skips what is done. One page's memories are written in one transaction.
- The run holds the wiki compile's model slot, so the two never share the single local model.
- A dry run lists what it would take and calls no model. With no artifact store beside the database, the command refuses and creates none.
- Dashboard: the Import dialog has a "Distil with local model" panel (1 to 20 pages, default 5, with a Preview that only lists them). It goes through `POST /api/research/distill/auto` (`{"limit", "dry_run"}`), which starts the run on its own thread and answers 202, or 409 while one runs; `GET` reports the current or last run. The server-side runner is now shared with the wiki compile's (`background::Runs`); `/api/wiki/compile/auto` answers exactly as before.
- The distiller opens the artifact store read-only (`SqliteArtifacts::open_read_only`). It creates nothing and runs no pragma or DDL, so a preview never initialises or changes the file, and a file without a current `artifacts` table is refused.
- Titles, urls and retry reasons sent to the model are cut to 1,000 characters each (`MAX_LINE`), so the whole prompt stays bounded, not only the body. The stored artifact keeps them whole.
- A dashboard run writes as the caller that started it: the worker thread carries the request's credential, forwarded client and daemon session (`sync::CallContext`), so its memories are stamped with that client and not the server's. The wiki compile's runs get the same.
- Manual only: there is no scheduler (D16).
- Search (card step 3): distilled memories are ordinary memories, so `remind_me_search` finds them like any other, `category: research` included. Their `metadata.source_artifact` leads back to the stored page through `ArtifactLog::resolve`. No tool or route returns the artifact; that would be a public API change for Nano (D3, QA.md).

### Tests
- The distill endpoint, against a gated fake distiller: it starts at once and refuses a second start; an empty body takes the default limit; a dry run is passed through; a run that cannot start reports why; a panic does not leave it running; bad bodies, a missing key and other methods are refused before anything runs. The dashboard references the path, and the path answers.
- A dashboard run sees the requesting key as its caller. A captured call context carries credential, client and session to another thread. A preview over an empty `artifacts.sqlite3` refuses and leaves it empty. The read-only opener creates nothing, refuses a file with no table, reads rows and refuses appends. Title, url and feedback are bounded.
- Card step 3: the search `remind_me_search` runs finds a distilled fact under `category: research`, and its link resolves to the stored page's title and body.
- Against a scripted distiller:
  - a good answer becomes linked `research` memories, and the provenance link round-trips to the stored body;
  - a rerun resumes and never distils a page twice;
  - a refused answer is retried once with feedback;
  - a truncated reply followed by a timeout writes nothing, and the page stays pending;
  - a long page is cut and marked;
  - a dry run writes nothing;
  - the limit is bounded;
  - the length guards hold.
- Against a stub model server:
  - a good answer, including one after a `<think>` block, is read back;
  - a reply cut at the token limit names the setting to raise;
  - a silent server times out.
- A missing artifact store is refused and not created.
- CLI argument parsing.

## 2026-12-01 — Ingest clipped pages into the artifact store (Mill Board #1311 step 1, D197, D198)

### Added
- `rusty-remind-me artifacts ingest DIR [--dry-run]`: reads every `*.md` file in `DIR` written by the knowledge pipeline's clip core (rusty_dbs `dbs-clip`) and stores each one as an artifact version in `artifacts.sqlite3` beside the database. Source is `raindrop`, the source id is `raindrop_id`, the url is the `source` key, and `saved` and `published` are stored as midnight UTC. The body is the markdown after the frontmatter, so re-clipping an unchanged page is a duplicate even though its `clipped` date moved, and a changed page is a new version. It prints a JSON report (files, inserted, duplicate, rejected with reasons) and exits 1 if any file was refused. `--dry-run` only parses and creates no store. Manual only: nothing runs it on a schedule, and the first live run, which creates `artifacts.sqlite3` on the host, waits for Nano (D3, Q46).
- `clip_import` (library): `parse` validates the frontmatter at the boundary. It refuses a file with no frontmatter, a repeated key, a line the clip core never writes, a missing or non-numeric `raindrop_id`, a non-http(s) `source`, or a `saved` or `published` that is not `YYYY-MM-DD`. Errors name the line and key, never the value.
- `ArtifactRecord.published_at` and `NewArtifact.published_at` (optional, canonical UTC like `saved_at`, not part of the id), a column in the initial `artifacts` table. No migration: no `artifacts.sqlite3` exists on any host yet (D198). ADR-0039 item 3 names it.

### Known limitation
- An `artifacts.sqlite3` made with #1190's first table (no `published_at`) is not migrated. `SqliteArtifacts::open` refuses it with a reason naming the column, before any pragma, DDL or blob write, and leaves the file as it was. Move such a file aside and ingest again; none exists on a host.

### Security
- Ingest reads only regular files directly in the folder (ADR-0040, D200). It opens the folder once and lists and opens every entry through that handle, with `openat(O_NOFOLLOW | O_NONBLOCK)` from `rusty_libc`. A `.md` entry that is a symbolic link (to a file inside or outside the folder), a hard link with another name, a FIFO or any other non-regular file is refused when it is opened and never read, in both dry run and write mode. An entry swapped for a link after the listing is refused the same way. The folder path itself is the operator's choice and is trusted. Ingest runs on x86_64 and aarch64 Linux only (where `rusty_libc` exists). Elsewhere, macOS and Windows included, `artifacts ingest` (dry run too) refuses before it reads a file or creates a store.

### Tests
- The clip core's exact shape parses, including escaped quotes, nulls, CRLF and empty lists. Each kind of bad frontmatter is refused with a clear reason, and a refusal never echoes the value (sentinel). Ingesting a folder twice adds nothing. A re-clip with a new `clipped` date is a duplicate, and a changed body is a second version that keeps `published_at`. Non-page files are reported, not ingested. A dry run creates no store. Links out of the folder (symbolic, symbolic within, hard) are refused in both modes and only the real page is stored; a page moved out and linked back is refused at the open; a FIFO is refused without blocking; off x86_64/aarch64 Linux, both modes refuse and create nothing; an older-schema file is refused byte-for-byte unchanged, before any blob is written. Conformance now covers `published_at` round-trip and refusal. CLI argument parsing.

## 2026-12-01 — `remind_me_add` numbers decisions: `decision_ref: "next"` (D192, D193)

### Added
- A decision saved with `metadata.decision_ref: "next"` gets its project's next `D<n>` (one past the highest `D<n>` any decision in the project holds, `D1` in an empty project), assigned in the add's transaction so two writers never take the same number. The saved memory returns the assigned ref. Nano approved this one additive behaviour on `remind_me_add` (D192); REST and daemon adds share the path. `remind_me_update` and the decisions import are unchanged (Q48).
- An explicit `D<n>` (including suffixed refs such as `D93b`) that another decision in the same project holds, in any zero-padding (`D012` and `D12` are one number; `D12b` is its own), is refused with nothing written: "D7 is taken in p by mem_…; pass \"next\"". A sensitive or deleted holder keeps its number but is not named. Superseded, resolved and tombstoned decisions keep their numbers taken; a store that doesn't sync removes a deleted row outright, so that number can be given out again. Refs of any other form (Millwright slugs, mux dated refs) are stored as written.
- `"next"` on a memory that isn't a decision, or with no project, is refused with nothing written, as is `"next"` when the project already holds `D4294967295` (no number is left).
- New store port method `MemoryStore::ever_of_type` (every memory of a type, tombstones included), on the engine and SQLite, with a conformance check.

### Changed
- On add, a decision's `metadata.tag` loses brackets, surrounding space and case (`[Stated]` becomes `stated`), and a string `metadata.source_message` folds into `metadata.source` (appended after ` · ` unless `source` already contains it). Other keys and other memory types are untouched; stored rows are not rewritten (D193, D194).

### Tests
- Allocation per project, after an explicit ref, past a superseded decision and after a hard delete; refusal of a taken ref naming its holder, of `"next"` off a decision and without a project; other ref forms kept; tag and source normalised on add; `ever_of_type` keeps tombstones on both backends.

## 2026-12-01 — Retrieval eval: gated scores no longer move with the calendar

### Fixed
- The gated retrieval eval (`retrieval_eval_test` and `store_bench`'s golden set) failed on 2026-12-01 with no code change: `hashed/keyword_favored` MRR 0.8148 against a baseline of 0.7915. Fixture rows with a `during` phrase were placed mid-way through that window on today's calendar, so their age moved with the date; on the 1st, "this month" is hours old instead of about two weeks, and `store_bench` refuses an engine more than two points from the baseline either way. The gated modes now read those phrases on a fixed day (2026-11-18, a mid-month, mid-quarter Wednesday) and move the row to today, so each row has the same age every run. The `+dates` modes, printed and never compared with the baseline, keep today's calendar so a date phrase still finds the row; the printed date-phrase lift now compares the `+dates` arm with the same store searched without inference, so the two placements can't pass for lift. The baseline is re-blessed on the fixed day: every gated MRR moves by at most 0.006, recall unchanged.

### Tests
- A steady `during` row has the same age at every hour across 40 days, through a month and a quarter boundary.
- A `+dates` run places its fixture and infers its queries on one clock: loaded a second before a month ends, "this month" finds its row on that clock and not two seconds later.

## 2026-11-30 — Artifact store: the DBS knowledge rung's own store and ingest (Mill Board #1190, ADR-0039, D190)

### Added
- `db::artifacts` (library only, `#[doc(hidden)]`): an append-only `ArtifactStore` port for raw artifacts (clipped pages from #763, DBS items), one row per version, with an id derived from source, source id and body hash, so ingest is idempotent by content and a changed body is a new version. `ArtifactLog::ingest` redacts every text field before hashing (D15), publishes the body to a `BlobStore` and then appends the row (metadata and a 512-byte head). `ArtifactLog::resolve` follows a memory's `metadata.source_artifact` back to its version; `SourceArtifact::artifact` builds that link. Every text field (source, source id, url, title, tags, highlights, fetch path, body) is redacted before the id and hash are derived. `ingested_at` and `saved_at` are stored as canonical UTC with nine fractional digits (years 0000 to 9999), so versions sort in time order (ties by id); ingest checks the whole row before any blob is written, and every adapter's `append` refuses a non-canonical row.
- `db::sqlite::SqliteArtifacts`: the adapter, in `artifacts.sqlite3` inside `<db>.artifacts/` (WAL, `synchronous = FULL`); triggers refuse UPDATE and DELETE and ignore a REPLACE.
- Nothing opens the store yet: no server wiring, no tool, no backup change, and `dbs_import` is unchanged.

### Tests
- A conformance suite (`artifact_conformance!`) run against an in-memory fake and the SQLite adapter, in memory and on disk; idempotent ingest, including a rerun with other metadata; a changed body as a second version; redaction before hashing; a failed blob publication appends no row; a missing or altered blob is an error; the provenance link round-trips through memory metadata; update, delete and replace leave a row unchanged; two connections racing on one id. Mixed-precision and offset timestamps order by instant with ties by id, and malformed or out-of-range timestamps (`ingested_at` or `saved_at`, including local times that leave years 0000 to 9999 in UTC) leave the store and the blob root unchanged. A refused time's error names the field and a fixed reason, never the supplied value (checked with a sentinel, at ingest and on direct append).

## 2026-11-30 — `remind_me_resolve` can link a superseded memory to its replacement (Mill Board #1564, D186, D187)

### Added
- `remind_me_resolve` takes an optional `superseded_by`: with `outcome: superseded`, the id of the existing memory that replaces this one. It sets `superseded_by` in the same transaction as the outcome, so the memory leaves search and the decisions log and the log names its replacement. Refused, with nothing written, when blank, null or not a string, with any other outcome or with `review`, or when the target is the memory itself, missing or deleted, already superseded or in another project, or when the memory is already superseded (clear it first with `remind_me_update` `clear_superseded`, which is also the undo). A memory already resolved as `superseded` without a link can be resolved again with one. Nano approved the MCP parameter (D186); no REST route or CLI flag changes (D187). In Rust, `resolve::resolve_memory` keeps its four arguments; the link is the new `resolve::resolve_memory_superseded_by`.

### Tests
- A link is written with the outcome and one revision and leaves the replacement untouched; an earlier unlinked `superseded` gains its link; each refusal, including a blank id, writes nothing; an existing link is not replaced; a link or metadata written just before the resolve is seen and kept; over MCP the schema lists the field, a blank, null, numeric or list `superseded_by` and one with `review` are refused with nothing written, and a resolve returns the link.

## 2026-11-30 — Decisions import: the applied summary no longer calls held rows "already stored" (Mill Board #1564)

### Fixed
- The `decisions import --apply` summary said "N skipped as already stored" for every skipped row, including rows held for ambiguous link wording, a supersedes cycle, or a memory that changed since planning. It now says "N skipped (reasons under Skipped)"; the Skipped section already gave each row's reason. Found on the remind-me pack pilot apply, where 5 fills held for link wording were reported as already stored.

### Tests
- The applied report for an ambiguous fill row counts it as skipped without calling it already stored.

## 2026-11-30 — Decisions log: pack columns, D-number order, and a metadata fill on import (Mill Board #1564, D182, D183, D184, D185)

### Changed
- The decisions log gains Rejected (`metadata.rejected`) and Tag (`metadata.tag`, shown as `[stated]`/`[default]`) columns, and Source shows `metadata.source` before the memory id and capture (D182). Rows with a `D<n>` ref come first, by number (`D9` before `D10`, `D93b` after `D93`); the rest follow by date, `created_at` and id. An imported row with none of `occurred_at`, `valid_from` or `metadata.date` shows `—` instead of its import day. The Decision cell is the whole content on one line, no longer cut at 100 characters and no longer replaced by `metadata.title` (D184, D185), so the file reads back as stored. No tool, argument or template name changes.
- `decisions import` reads the Rejected and Source columns into `metadata.rejected` and `metadata.source`; a cell holding only `—` or `-` counts as empty. In a table the log rendered (one with a `Superseded by` column), Source drops the memory id and capture the log appends, so they are never read back as a source. Tags compare without brackets or case (`stated` = `[Stated]`).

### Added
- A `fill` bucket in the import plan (D183): the stored decision matches the file's text and rationale but lacks `tag`, `rejected` or `source`, which the file gives. `--apply` adds only those keys, rechecked in each row's transaction, with a revision and no review; text, rationale and keys already stored are never replaced, and a row whose memory changed type, project or ref since planning, or whose refs no longer agree, is skipped; only a fill that was written makes its decision a target a new entry may retire. Fills follow the import's refusals: a row with ambiguous link wording is not filled, and a supersedes cycle among the new and fill rows, including one between a fill and a new row, writes nothing. A decision whose stored metadata conflicts with the file is never retired as the file's entry. A key stored with another value is `changed` (`same text; tag differs`) and left for a person. Dry-run and apply reports list the bucket and its keys.

### Tests
- Export column rendering, D-number order and the `—` day for an undated import; the import reads Rejected and Source and treats a dash as empty; a fill adds the missing keys once, leaves text, rationale and provenance as they were, and a second run is unchanged; a differing key is `changed` and nothing is written beside it; the dry-run report lists fill rows with their keys; an exported log, with and without stored sources, bare tags, a display title, an undated import and long multi-line text, plans back as all unchanged, while an edited statement still plans as changed; a fill row moved, retyped or re-ref'd after planning is skipped and nothing is written; an ambiguous fill row, a fill beside a cycle, a cycle through a fill row, and a fill target whose tag came to conflict are neither written nor retired.

## 2026-11-29 — Decisions: event-time dates, a regenerate command in the export header, `export --check`, and a `memory_type` search filter (Mill Board #1564, D177, D178, D180, D181)

### Changed
- The decisions log's Date is now the decision's event time: `metadata.occurred_at` (a point, or a span's `from`) first, then `valid_from`, then the imported log's `metadata.date`, then `created_at` (D177, item 8; event time from #62). A malformed `occurred_at` reads as absent. Rows are ordered by that day.
- `decisions import --apply` also writes `metadata.occurred_at` as the logged day's span, midnight to midnight UTC, beside `metadata.date`. The 685 decisions already imported are not rewritten; their Date still comes from `metadata.date`, so their logs do not change.
- The generated header names the command that regenerates it: ``Generated from remind-me on <day> by `rusty-remind-me export --template decisions --project <p>`; do not hand-edit.`` (D178). The project is one shell-quoted word (single quotes, or `$'...'` with fixed-width `\xHH`/`\uHHHH` escapes when it holds a control character), and the code span's fence outgrows any backticks inside, so the command can be pasted as is.

### Added
- `remind_me_search` takes an optional `memory_type` (one of the `remind_me_add` types). It keeps only memories of that type, combined with the other filters, in ranked search and in a queryless window listing. Superseded memories stay hidden as before, so `memory_type: decision` returns the live decisions. An unknown value is refused, naming the allowed ones; a blank one is unset. Nano approved the MCP signature change (D180); the HTTP search route and CLI `search` are unchanged (D181).
- `rusty-remind-me export --template decisions --project <p> --out PATH --check` writes nothing: it exits 0 when PATH already holds the rendered log, else prints `stale: PATH` and exits 1 (a missing file is stale). It reads through a daemon that is already running and fails closed without one, since opening the store runs housekeeping that writes. The output is byte-stable (D20), so a CI step or an agent can tell a hand-edited or out-of-date DECISIONS.md. CLI only; the MCP `remind_me_export_memories` signature is unchanged.

### Tests
- Event time dates a decision ahead of `valid_from` and the logged day, a point time is taken as its UTC day, and a malformed one falls back. An import row with a Date gets the day span and one without gets none. The header carries the command, with `--include-superseded` when asked; projects with spaces, shell syntax, a quote, a backtick or a newline stay one literal argument and keep the code span intact (compared as text, never run). `--check` flags a missing file and a hand edit, passes a freshly written one, and never writes; `--check` without `--out` is refused. - Only live decisions come back for `decision`, a type with no rows returns nothing, a blank value is unset, a window listing is narrowed too, and an unknown value is refused with the allowed list.
## 2026-11-29 — Dated dialog listing is bounded by the dialog store (Mill Board #1650, D172, D175)

### Changed
- A search with no query, a bounded `since`/`until` window and `category: dialog` now lists only dialogs the dialog store holds in the window, newest first (`since` inclusive, `until` exclusive; `project`, `session_id` and `limit` apply, decided on the `memories` row with the search's own rules, so project matching stays case-insensitive). `memories` stays the authority on what a caller may see: the existing filters (sensitive off by default, scope, dormancy, expiry) run on the `memories` row, and the result is that row. The store has no visibility flag, so a dialog the store holds but `memories` lacks or hides is never returned.
- A database file with no dialog store beside it now fails this search with an error naming the store, instead of listing `memories` rows. The store is read unordered, with no sort, keeping only ids; the search deadline is checked before the read, on every row and after the read (an empty scan too), and the read stops with an error once it has passed. Lock waits on this one read connection are capped at the time left in the budget (`SqliteDialogs::open_read_only_within`); other callers keep the default wait, and an unbounded search keeps it too. A database with no file (in memory) and any search the store cannot answer (tags, entity, topic, repo, branch or writer filters, or a window over `updated_at` or `occurred_at`) keep the `memories` path. No search API, MCP tool, schema or dependency change.

### Tests
- A missing store is an error; an empty store lists nothing even when `memories` has dialogs; newest first with capture id, source and created time; an empty range; `since` inclusive and `until` exclusive; a dialog only in the store, or only in `memories`, is not listed; a sensitive dialog stays hidden unless `include_sensitive` is set; project, session and limit; a scan past the deadline errors; a locked store waits no longer than the deadline; a tagged search keeps the `memories` path.

## 2026-11-29 — Dialog status (Mill Board #1650, D172, D173)

### Added
- `rusty-remind-me dialogs status` prints the dialog store's newest and oldest dialog (id, capture id, session, project, created time) and its row count as JSON, all taken from one scan. Both ends are `null` on an empty store. It reads the store read only through an already-running daemon, and says so when there is no dialog store. The ends are chosen by the parsed `created_at` instant (not the stored text, so mixed precision and offsets order correctly), ties go to the id, and a row whose date is not RFC 3339 is counted in `unparsed_rows` and is never an end. No port change: it reads through the existing `scan`.

### Not done
- The dated listing (`since`/`until`, newest first, from the dialog store) is not part of this change; #1650's listing acceptance stays open (D173).

### Tests
- `bounds` on an empty store, one row, and several rows; `status` on an empty store, on rows, and on a database with no dialog store; the CLI verb takes no arguments.

## 2026-11-29 — Dialog restore never replaces a destination created mid-run (Mill Board #528, D170, D171)

### Fixed
- `dialog_backup::restore` (behind `dialogs package-restore` and the restore drill) now publishes with `renameat2(RENAME_NOREPLACE)`. Before, it checked that the target was absent and then used a plain rename, which on Unix silently replaces an empty directory that appeared in between. Now anything that appears at the target during the run is kept as it is, the restore is refused, and only this attempt's staging directory is removed. A filesystem without no-replace rename fails closed. A parent flush error after a successful publish still says the store is in place.
- The rename comes from the monorepo's `rusty_libc` (raw syscalls, zero dependencies, already in `Cargo.lock`), at the pinned `libs-2026.10.0` tag, on x86_64 and aarch64 Linux only. On every other target restore refuses before staging anything (Q41). Backup creation is unchanged. ADR-0038 records the exception to ADR-0012; D170 records Nano's choice of `rusty_libc` over the `libc` crate and D171 the shape.

### Tests
- A directory or file created at the target just before the publish is kept unchanged, the restore is refused, and its staging directory is gone; with nothing in the way the same path publishes. Where restore is unsupported, the round-trip test checks that it refuses and writes nothing, and the drill tests that need a successful restore are ignored.

## 2026-11-29 — Dialog package verify, restore and restore drill (Mill Board #528, D169)

### Added
- `rusty-remind-me dialogs package-verify PACKAGE` checks a `.dialogs` backup package (D78) against its manifest and prints `{package, dialogs}`. It reads files only and needs no daemon.
- `rusty-remind-me dialogs package-restore PACKAGE --into DIR [--compare-live]` restores a package as a new store directory, checked against the manifest, and prints the restored row count and `store_digest` (the backfill report's digest). It never writes over an existing directory, and it refuses, before restoring anything, a target, or its `<target>.partial` staging directory, that is the live dialog store, lies inside it or contains it (after resolving `..` and symlinks), whether or not a daemon is running. Replacing the live store is an offline operator step in the runbook (restore beside it, then move it into place), not something the command does.
- `--compare-live` is the restore drill's pass rule: it opens the live dialog store read only and requires every restored row to be there with the same canonical hash. `missing` and `mismatched` fail the run (exit 1); `live_only` counts captures made after the backup and never fails it. It refuses a live path with no store before restoring anything.
- `docs/backup-restore.md` gains the dialog steps for restoring the live store and a "Drill: dialog package" section. `docs/handoff`: D169 sets this shape. Nothing in this change runs on the remindme host; the backfill apply still waits for the drill to pass and Nano's separate go (D144, D167).

### Tests
- A restored package matches the live store, and a capture after the backup is counted as `live_only` without failing; two restores give the same digest. A live store missing a row or holding a different one fails the drill and names the ids. The restore refuses the live store, a directory inside it, and one that contains it, spelled directly, through `..` or through a symlinked parent, with or without `--compare-live`, and writes nothing then; a target whose staging directory holds the live store is refused and the live store survives; the live path stays refused while its store is moved aside, and a restore beside it works. An existing `<target>.partial` staging directory is refused and kept with its contents, and nothing is published (core `dialog_backup::restore` no longer clears one it did not create). It also refuses an existing target, a missing live store with `--compare-live`, and an unresolvable `..`. The CLI parses both verbs and refuses a missing package, a missing or repeated `--into`, and a repeated `--compare-live`.

## 2026-11-29 — Dialog backfill apply, gated on the approved dry run (Mill Board #528, D166–D168)

### Added
- `rusty-remind-me dialogs backfill --apply --append-digest HEX [--export-dir DIR]` copies the live `memories` dialog rows into the dialog store, as the dry run planned. Nano's go to build it (D167) is not a go to run it: running it on a live store waits for the restore drill and his separate go (D144, D3).
- The dry-run report gains `append_digest`, a sha256 over the rows the apply would write, with their resolved capture ids. The apply recomputes the plan exactly as the dry run does and writes nothing unless the plan has no findings and its `append_digest` is the one given. The check sits in `dialog_apply::apply` itself, the only write entry point, so no caller can reach the backup or a write with an unchecked plan. The digest is recomputed there from the records about to be written, not read from the report, and each record must match its row's id, body hash and size. A plan's rows can be read but not changed outside the core crate. A capture that lands in between (the shadow write is on) is already in the store, so it does not change the digest. A change to any planned row does (D168).
- Before the first write, the apply packages the dialog store into `backups/pre-backfill-<time>.dialogs` (D78). With no store yet, there is nothing to package, and the apply creates the store.
- Rows go in batches of 256, each batch under the database lock. Each row is re-checked against `memories`, then written blob first and row second (D76). A row that changed since the plan stops the run. A row already present with the same hash is counted, not written again. After a crash or a stop, rerun the dry run and apply its new `append_digest`: the rows already written are then present, and the rest go in.
- Afterwards, every planned row must be in the store with its planned hash, and its blob must exist and hash to the row's `body_hash`; a missing or altered blob fails the run instead of counting the row verified. Rows the shadow write added meanwhile are reported as `appended_since`. `memories` is never written, and no capture id is written back (D147, D148, D152).
- The op is `dialogs_backfill_apply` and runs in the daemon only; a bare store refuses it.
- The per-row check compares every column the plan read, including `session_id`, `project` and the metadata that picks the row's import. A row moved to another import after the plan stops the run instead of being written under its old group. The export-folder revision (D163) now covers `session_id` and `project` as well.
- `dialogs check` and the check on open accept the generated capture id the store holds for a `memories` row with no capture id, so rows applied under a conversation's id are not reported as drift (D152 (5)). The backfill plan does the same, so a replan after the splitting export is pruned, or without the `--export-dir` first given, counts those rows as present instead of blocking the apply with drift.
- `docs/handoff`: D166 records that the 49 unarchived July imports are single Claude Code session transcripts, each already one conversation, so no original exports are needed for the host migration. D167 records Nano's go to build. D168 sets the apply's design.

### Tests
- An approved plan is backed up, appended and verified, `memories` is unchanged, and a second dry run has nothing left with the same target digest. With no store yet, the apply creates it without a backup. A row added after the dry run changes the digest and is refused with nothing written. A row edited after the plan stops the apply, and a fresh plan finishes the rest. A row written by an interrupted run counts as present. A row moved to another import after the plan is refused. A plan with findings is refused by `apply` with nothing appended and no backup. A damaged blob under a row already in the store stops the apply at the backup, with nothing appended. The after-apply check fails on a missing or altered blob and counts nothing verified. An archived export applied under conversation ids passes `dialogs check` with no findings. With that export then removed, a new plan has no findings and nothing to append. A plan changed after the dry run (a row dropped, a record regrouped, a body swapped, or a report relabelled) is refused with no store or backup made. The gate refuses findings before it checks the digest, and a wrong digest is refused by `apply` with no store or backup created. The op refuses a bare store and a wrong digest. The CLI parses the apply flags and refuses a missing, short or uppercase digest, and a repeated flag.

## 2026-11-28 — HTTP add route takes `project` and `memory_type` (Mill Board #1632)

### Added
- `POST /api/memories` reads optional `project` and `memory_type`, as MCP `remind_me_add` does: a blank project is unset, and the kind goes through the same core validation (the enum; a `decision` needs `metadata.rationale`, a `dead_end` its fields). Omitting both behaves as before. Unblocks the Let Em Loose lessons writer (#599, bbp_factory #1414).
- **Compatibility:** a write the core refuses as invalid (bad kind, missing rationale, an over-long project) is now a 400 with the reason, not a 500. A non-string `project` or `memory_type` is a 400.

### Tests
- Both fields are stored and read back; omitted or `null` matches today's add; a blank project is unset; an unknown kind, a decision without rationale and a non-string field are each a 400.

## 2026-11-28 — Dialog backfill dry run: split old imports from the original export files (Mill Board #528, D154–D165)

### Added
- `rusty-remind-me dialogs backfill --export-dir DIR`. The #451 host dry run found that none of the 49 July chat-export imports has an archive: they came before raw-transcript retention, so the split moved 0 rows. Nano chose to supply the original exports (D154). The new `dialog_exports` module reads every regular file directly in `DIR` (no subfolders, no symlinks), hashes it the way the importer did, and looks the hash up in the `chat_imports` ledger. A matched file is split by conversation exactly like an archived one, so a renamed file still matches and a stray file never stands in for another import (D155, D156). An archive, where one exists, still wins. The daemon reads and hashes the folder before it takes the database lock, within limits (256 files, 512 MiB each, 1 GiB in all; over any limit is an error), and keeps the very bytes it hashed, so a file changed afterwards cannot reach the split. It then holds the lock only to match the hashes and snapshot the rows and their source bytes, releases it while it parses and splits, and takes it again to build the report, so normal reads and writes go on during the analysis (D162). Before the report it reads the dialog rows and each file's source (archive or export ledger entry) again; if any changed, it builds no report and replies that the inputs changed and to retry (D163). Nothing is written either way. With `--export-dir`, archive bytes held by one snapshot are capped at 1 GiB in all; over that the dry run is refused (D164). Without the flag the dry run is unchanged: it reads, splits and drops one archive at a time under one store, with no cap (D165). One export-folder scan runs at a time in the daemon; a second request is refused as busy. The folder must be trusted and stable while it is read: a symlink swapped in between the entry check and the open is not detected. The folder is only read: nothing is archived or written.
- **Compatibility:** the report gains an optional `export_dir` object (`files`, `matched`, `unmatched`, `skipped`), present only when the flag is given (D157). The daemon op `dialogs_backfill` takes an optional absolute `export_dir`; a request without it parses as before. `target_digest` still binds only the planned output rows, including the capture ids the export bytes produce; it does not prove which folder or files were used, and an export that changes no row leaves it unchanged. An input fingerprint is left for the apply, if it needs one (D160, superseding D158). Still a dry run; the apply waits for Nano's go.

### Tests
- A folder exactly at each limit is read and one over any limit is refused, including a file that grew past its reported size; a second scan while one runs is refused as busy; the op reads the folder before it takes the store, a normal store read completes while the split is paused, an edit made during the pause gets the retry reply, an edit, delete or new archive after the snapshot makes it stale, archives are read within one budget, the no-flag plan and the snapshot mode give the same report, and an export folder through a bare store is refused. A renamed export matched by its ledger hash splits two conversations, while an unrelated file, a nested folder and a symlink are counted and left unread. The digest is stable across runs and differs from the run without the folder, and a missing folder is an error. The CLI parses `--export-dir DIR` and refuses a missing value. An old op request without the field still parses.

## 2026-11-28 — Dialog backfill dry run: one id per conversation inside chat exports (Mill Board #528, D151, D152, D153)

### Changed
- Nano's host dry run grouped the 11,094 old imported rows into 49 generated ids, one per imported file, and a chat export holds many conversations. He chose to split them by conversation (D151). `dialog_split` re-reads each file's archived bytes (read only, `archive::archived_bytes`). For a JSON list of conversations, as the importer tests it, each row takes the generated id of the one conversation with a single importer output (one message in a mode, or the whole exchange) that contains it (D152). A row with `[REDACTED:<kind>]` markers is matched the way the importer made it. The importer cut a span of the output, then redacted that span on its own. So the row matches when some span of the output, starting with the row's first literal and ending with its last, redacts to exactly the row. The span keeps each secret's context, such as `password:` before it or the URL around it, and a secret that crosses a cut redacts the way its chunk did. Surplus text, such as `card old 4111…`, does not match, nor does a span that only matches loosely. A row that starts or ends with a marker cannot be verified, so it places nothing. Every occurrence of each boundary literal, overlapping ones included, starts or ends a candidate span. At most 256 candidate spans are tried per output. An output whose search hits that cap with candidates left is neither a match nor ruled out, so a short common literal cannot slow the run or decide a row. Matching uses only the pure redaction rules, never the `REMIND_ME_REDACT` switch, so the env cannot change the ids or the digest. No match may span two outputs, and an empty row places nothing. The key is `conv` + import id + the conversation's `uuid` when every conversation has a distinct one, else its position, encoded as D150 netstrings.
- A row takes a conversation's id only when exactly one conversation holds it and every other is ruled out. A match in one output settles its own conversation, but a capped search in another conversation leaves the row `unresolved`. A row that no conversation, or more than one, contains keeps the file's id, as does an unresolved one. A file with no archive, another shape, or no matching row keeps one id. Rows are matched by content, because the July imports carry no `chunk_index`.
- **Compatibility:** the `dialogs backfill` report gains `conversation_split` (`files`, `conversations`, `rows`), `conversation_fallback` (by reason `no_archive`, `not_a_conversation_list`, `parse_mismatch`: `files`, `rows`, `import_ids`), `residual_rows` (`unmatched`, `ambiguous`, `unresolved`), and a `conversation` entry in `minted_by_key`.
- Still read only. The apply is not built and waits for Nano's go after the new counts (D144, D3). Making `dialogs check` and the rebuild check use a stored `cap_gen_` id comes with the apply, because no backfilled row exists before it (D152 (5)).
- `docs/handoff`: D153 (`[default]`, from DottiusMaximus's review) restates the matching, cap and uuid rules as the code has them, superseding D152 (3), (4) and part of (5).

### Tests
- Unit: rows go to the conversation that holds them, two conversations get two ids, the uuid or position keys the id, unmatched and ambiguous rows keep the file id, each fallback reason is reported, a match spanning two importer outputs or an empty row places nothing, and a row redacted at import still matches with `REMIND_ME_REDACT=0` now, a chunk holding a cut key's tail plus a redacted card still finds its conversation, a search that tests every candidate exactly at the cap is decided while one that skips any is unknown, an early match in one conversation does not beat a capped search in another, a match settles its own conversation even when another of its outputs was capped, and a chunk that starts inside `:::` or ends inside `...` still matches.
- Integration: an archived two-conversation export splits into 2 ids for 3 rows, a stray row keeps the file id, and the digest is stable across runs. The same rows with no archive keep one id under `no_archive`.

## 2026-11-28 — Dialog backfill dry run: generated capture ids (Mill Board #528, D146–D150)

### Changed
- `dialog_backfill::plan` no longer leaves out dialog rows that have no `capture_id`. Nano chose one id per conversation (Q38, D147), so each such row now moves under a generated capture id (D148): its group is the first present of session (with its source), doc, `metadata.import_id`, else the row alone. The group key writes the kind and fields as netstrings (`<byte length>:<part>,`), so a colon or comma inside a stored source or session id cannot merge two conversations, and the id is `cap_gen_` plus the first 32 hex digits of the key's sha256. Rows of one conversation share one id, and the same rows always get the same id, so the target digest binds them.
- **Compatibility:** the report drops `no_capture_id` and adds `minted_rows`, `minted_capture_ids` and `minted_by_key` (per key kind: `groups`, `rows`). These rows now count in `would_append` and in `target_digest`.
- `docs/handoff`: D146 (the store sits beside the configured database path, so `~/.remind-me/memory.db.dialogs/` on the host is correct), D147 (Nano: one id per conversation), D148 (the rule above), D149 (Nano: turn the shadow write on now), D150 (netstring group keys, superseding D148 (1)/(2)). Q38 is closed and Q40 answered.

### Tests
- Five old rows with no capture id (two in one session, one from a document, one from an import, one alone) all would append under four generated ids, counted per key kind. A captured row takes no generated id. Source `a:b` with session `c` and source `a` with session `b:c` get two ids. Appending the rows under their generated ids reaches exactly the planned target digest.

## 2026-11-27 — Dialog backfill dry run (Mill Board #528, D144, D145)

### Added
- `dialog_backfill::plan`: a read-only dry run of copying every live `memories` dialog row into the dialog store. It writes nothing; with no store, none is created. The report gives:
  - live rows and how many are sensitive;
  - `would_append` (count and body bytes);
  - `already_present` (same id, same D77 canonical hash);
  - `drift` (same id, other hash: the apply would refuse these);
  - `no_capture_id` (rows that cannot be stored, listed but not a finding; Q38);
  - the store-side problems D132 lists (blob missing or wrong size, no live memory);
  - `store_digest` and `target_digest`: sha256 over the sorted canonical hashes of the store now and of the store an apply would reach. The later apply must finish on the approved target.
- `rusty-remind-me dialogs backfill` runs only in an already-running daemon, as the other `dialogs` verbs do. It prints the report as JSON and exits 1 on findings. `--apply` is refused: it is not built and waits for Nano's go after the counts (D144, D3).
- `docs/handoff`: D144 (Nano: build it, dry run only), D145 (this slice and the planned apply) and Q38.

### Tests
- No store: every row would append and no store is created. A partly shadowed store is counted, and its file and blobs are byte-identical after the run. The target digest equals the store reached by appending the planned rows. Drift, orphans and missing blobs are findings. A dialog with no capture id is listed. CLI parsing refuses `--apply`.
- Cost: 12,500 dialog rows (25,000 memories), half already in the store, took 0.22 s in a release build, and peak RSS from just before the run was 176 MB, which includes what the test process already held. Rerun with `cargo test --release -p remind_me_core --test dialog_backfill_test -- --ignored --nocapture`.

## 2026-11-27 — Dialog rebuild check (Mill Board #528, D133)

### Added
- `dialog_rebuild::check`: replays every live `memories` dialog row into a scratch dialog store and compares, read only. A row with an archived source span re-renders through the capture's own render, cut and scrub; its scratch row keeps the live id and capture id and must have the live canonical hash (D77). Rows with no span are counted as `not_replayable`. A replayed row the dialog store holds must hash the same there; one it lacks is counted. It also lists bodies a second scrub would change and skeletons with a node outside their dialog, using `write_skeleton`'s own range check. A skeleton is checked against the dialog rebuilt from the replayed rows when every row of its capture replayed, and against the live rows otherwise; `skeletons_replayed` and `skeletons_live_only` count each. Finally it lists derived memories whose `capture_id` names no live dialog. Links through `source_capture_id` (facts decomposed from a capture) are not validated, only counted as `source_capture_links_unchecked`.
- The report names `REMIND_ME_REDACT` and `REMIND_ME_MESSAGE_TOOLS` as they are now, since no row records them at capture (Q36).
- A row whose archived source holds a redaction and whose replay differs from the live row is listed in `redacted_source_differs`, not counted as a finding or as replayed. The capture rendered the raw text and then redacted it, but the archive is redacted before it is kept, so a cut (the `MAX_DIALOG_CHARS` cap, a `TOOL_INPUT_CHARS` tool preview) or a re-serialised value, such as a numeric card turned into a string, can land differently. A row with a redaction that replays the same is still replayed and compared.
- `rusty-remind-me dialogs rebuild-check [--scratch DIR] [--keep]`: the scratch defaults to a fresh `rebuild-check-<time>` directory beside the database and is removed afterwards unless `--keep` is given or there are findings. An existing directory is refused. Because the scratch holds replayed conversation bodies and may be kept, it is created owner-only (0700, then checked) before anything is written into it. On platforms other than Unix the check is refused and nothing is created, because setting and checking a Windows ACL is not implemented.
- `archive::span_bytes` reads only a span's own range of its archive blob, up to `MAX_SPAN_BYTES` (twice `MAX_TRANSCRIPT_BYTES`). A span that is inverted, outside its blob or over that bound is not read, and the rebuild check lists it under `unsupported_span` with the reason. Prints JSON and exits 1 on findings.

- `by_kind`: memories by kind on both sides, every live memory and the rows the scratch rebuilt (D133 §4). It is a report only, never a finding. This slice rebuilds dialog rows only, so every other kind shows `rebuilt` 0 until the extraction slice.
- `docs/handoff`: D133 (this slice's shape), D143 (redacted sources) and Q36, Q39.

### Changed
- **Compatibility:** `rusty-remind-me dialogs check`, added by #447, no longer opens the store itself or starts a daemon. It now needs the remind-me daemon already running, as `dialogs rebuild-check` does. With no daemon it exits 1 and reads and writes nothing. Opening the store runs housekeeping that writes, and these commands promise to be read only. This is the rule `decisions` dry runs already follow, and the refusal message now names any read-only command.

### Tests
- A first row with a redacted card number, its continuation and a skeleton replay clean, with a plain capture counted as not replayable; a transcript cut to `MAX_DIALOG_CHARS` replays with its cut; a changed `REMIND_ME_MESSAGE_TOOLS` is a mismatch, named, and keeps the scratch; an existing scratch is refused; CLI argument parsing.
- A skeleton is judged on the replayed lines: a reply that shrinks on replay breaks a node that holds on the live lines. A capture with no source counts as `skeletons_live_only`, and a `source_capture_id` link is counted. Several rows share one synthetic archive and each reads only its range; out-of-blob and inverted spans are unsupported. A kept scratch is 0700, and on Windows the scratch is refused with nothing created. A cut row whose source holds a redaction is counted, not replayed.

## 2026-11-27 — Person-confirmed entity merge, with undo (Mill Board #567, D110-D114)

### Added
- `remind_me_entity_upsert` gains `merge_into`, `confirm` and `revert_merge` (D114, the D3 approval). `name` + `merge_into` previews: counts for both sides, links moved and shared, relations moved and dropped, aliases and kind A would gain; nothing is written. Adding `confirm: true` merges in one store transaction: B's links and relations move to A, B's name and aliases join A's aliases, A's kind is kept (B's fills a hole), the earlier `created_at` wins, a merge record is written and B is deleted. A repeat is a no-op naming the earlier merge.
- The merge record is a fact memory (`B entity.merged_into A`, tag `entity-merge`, undo data in `metadata.entity_merge`). `revert_merge: <record id>` with `name` = B restores B exactly (row, links, relations, A's aliases, kind and `created_at`), keeps what A gained since, skips memories deleted since, and writes an `entity.merge_reverted` fact that supersedes the record (the #702 pattern, D113).
- Refused: merging an entity into itself, a topic on either side, and absorbing a project (kind `project` or the subject of project claims; a project may absorb). A repeat by B's name or id is a no-op; asking to merge an absorbed B into a different entity is refused.
- A revert is refused while a later live merge into or out of the survivor, or into or out of either end of a restored relation, still stands (revert those first), and when a relation end no longer exists, so a revert never deletes rows a later merge relied on or writes a dangling relation.
- `EntityStore::delete_relation`, on both backends, conformance-tested. It is a provided method (D141): an implementation without it still compiles, and a merge or revert on it refuses with `delete_relation_unsupported()` and writes nothing.
- Entity mutes also match the entity's aliases in subject and object, so a mute on an absorbed entity keeps covering facts that name it. Unmuting turns off every mute record that names the entity, since a merge can fold two muted names into one.

### Changed
- `upsert_entity`: a name with no row of its own that matches an existing entity's stored name or alias now lands on that entity instead of creating a new one (D112), so a merge sticks when B's name is mentioned again. It adds the name's aliases there but never fills that entity's kind. Alias ties go to the oldest entity, and `resolve_entity` now breaks ties the same way, so lookups and writes agree. A miss costs one scan of the entity table. Restoring an export (`importer`) keeps exact ids through the new `upsert_entity_exact`; the dbs importer counts only truly new entities as created.
- Relations a merge moves are re-keyed under A's derived id. A B relation that would point A at itself, or whose triple A already has (under any id, since older stores keep pre-derivation ids), is dropped and A's row is left as it was.

### Tests
- Core (`tests/entity_merge_test.rs`, 20, plus two unit tests for a store without `delete_relation`): preview writes nothing; merge moves links, names and kind; an existing kind is kept; relations both ways with self-loop and duplicate dropped; idempotent repeat; revert restores exactly and refuses a second time; revert keeps later links and skips deleted memories; revert checks the name; self, topic and project refusals; project claims refuse; a later mention lands on the survivor; alias ties and the exact upsert; out-of-order reverts refused; a legacy-id triple blocks a duplicate; repeat by id and a different target; no kind fill through an alias; a mute on the absorbed entity still covers facts naming it; unmuting after a merge turns off both entities' mutes. MCP: preview, confirm, repeat, revert and refused argument mixes. Conformance: `delete_relation` on engine and SQLite.

## 2026-11-27 — Opt-in recency buckets for status questions (Mill Board #568, D135–D137)

### Added
- `REMIND_ME_TIME_BUCKETS=recency` (off by default): a search with no time window lifts the best hit of a bucket missing from the top `limit` (the last 2 days, the 5 days before, older; newest first) into the place of the lowest-ranked hit from a bucket that holds more than one slot there, so heavily read old rows cannot crowd the newest week out of "latest on X". No bucket gives up its last slot, so a bucket gets in only while `limit` has room: at `limit=1` the first hit stays, and at `limit=2` with all three buckets present only the newest missing bucket gets in. Everything else keeps rank order. It runs after rerank and before the cut, so pages stay stable. Unset, blank or any other value is off.
- `docs/research/568-time-buckets-spike.md`: the spike write-up. On the #59 fixture recency moved no gated query and added no latency; on a generated status set it took hit@10 from 0.02 to 1.00 (hashed mode). It missed D136's 2-point temporal lift, so it ships opt-in only (D137).

### Not merged
- The `window` mode (spreading a wide window across equal buckets) lowered temporal MRR by 0.025 to 0.092 and was removed.

## 2026-11-27 — Hermes memory provider; `capture-transcript --format messages` (Mill Board #1552 PR C, ADR-0028 step 6, D105, D131, D138-D140)

### Added
- `remind_me_brief` takes an optional `prompt` in place of `project`: the memories most relevant to that text (Prompt mode, as the per-prompt hook injects them; empty when nothing matches). Send one of the two; both or neither is `invalid_input`. `project` is no longer listed as required in the schema (D138).
- `plugins/hermes-memory/`: remind-me as a Hermes memory provider (`memory.provider: remind-me`). Each profile writes as `hermes-<profile>`. It opens the system prompt with `remind_me_brief` for the configured project, adds `remind_me_brief {prompt: <turn text>}` before each answer (both Markdown, within the client's registry `brief_budget`), proxies the tools remind-me lists for the client, and captures the transcript once at session end (not for cron jobs or subagents). Local mode runs `rusty-remind-me server` over stdio; remote mode uses the connector URL and `REMIND_ME_TOKEN`. Captures are keyed `<client>:<hermes session id>` (D139); remotely they go through `remind_me_capture_transcript` with the ADR-0036 capture token (`REMIND_ME_CAPTURE_TOKEN`) when it is set, one per session, else through `remind_me_auto_capture` (D140). Standard library only.
- `rusty-remind-me capture-transcript --format messages --session-id ID` reads a JSON array of `{role, text}` on stdin and stores it like a hook capture: one per session, a later capture of the session replaces the first. Blank messages are dropped; an empty list, a blank role or an oversize input stores nothing. Daemon op `capture_messages`.

### Unchanged
- No tool is renamed or removed; a `remind_me_brief {project}` call works as before. No migration. Existing `capture-transcript PATH.jsonl` is as before.

### Tests
- Rust: a brief `prompt` returns the matching memory with its id and is empty with no match; blank prompt, project plus prompt, and a bad budget are refused; the schema lists `prompt` and no `required`. A messages capture stores hook/auto rows, a second capture replaces in place with the same id, bad lists store nothing; two clients with one Hermes session id keep separate captures; the CLI reads and checks stdin first. A flat `{role, content}` capture (the remote Hermes shape) keeps one capture and summary over a retry and a grown transcript, stays apart per client, and archives scrubbed.
- Python, run by hand (`python3 -m unittest discover -s plugins/hermes-memory/tests -v`; not in CI, per the #1552 design): settings, client id, MCP over a fake server (JSON and SSE replies), stdio and local capture through a fake executable, remote capture with the capture token in its own session over loopback HTTP (escaped-limit tail, session key), every provider method, and failure as empty recall. With `REMIND_ME_TEST_BINARY` set, a round trip against the real server on a throwaway store.

## 2026-11-27 — Refinement runs when there is enough material, and each run leaves a record (Mill Board #1554, D104)

### Added
- `refine` in `remind_me_server_status`: `state` is `due`, `backlog` (with `needed`), `cooldown` or `active` (with `until`), or `misconfigured` (with `reason`), plus `settled_backlog`, `last_run_at` and `last_run_id`. A run is due when at least `REMIND_ME_REFINE_MIN_BACKLOG` (default 50) captures (distinct sessions, not dialog/summary rows) are undecomposed and unchanged for the idle window, `REMIND_ME_REFINE_COOLDOWN_HOURS` (8) have passed since the newest run record, and nothing was captured for `REMIND_ME_REFINE_IDLE_MINUTES` (60). New captures reset the idle clock, so they cancel a due run. A threshold that is not a whole number, or above its maximum (a year for the cooldown and idle window), is reported by name rather than replaced with the default.
- The maintenance nudge adds "refinement due: N settled captures" when a run is due.
- The run record: a `refinement_run` memory whose `metadata.run` holds `decomposed`, `created`, `superseded` and `promoted` id arrays and `started_at`/`finished_at`. Add refuses a record without the object or the two times, or with a non-array id list, naming the key. The newest record starts the cooldown.
- `docs/routines/session-ladder.md`: started by a person when a run is due, its queue window now matches the idle window (60 minutes, was 120), and a new step writes the record.

- `Backend::refine_observation`, a provided method: what the flag reads (settled-capture count, last capture time, newest run record by `(created_at, id)`) in one call under one lock. Its default composes the existing `undecomposed`, `capture_activity` and `list_page` reads, so other `CurationStore`/`Backend` implementations keep compiling; the engine and SQLite override it with no sorting, revisions or `CaptureRow`s. SQLite selects ids and times only. The engine store has no narrow read, so it makes one pass that still clones each record once before dropping the body; SQLite is the chosen backend (R4), so that gap is left documented.

### Not changed
- Nothing starts a run: no background model call, and the daily routine stays paused (D104, D16's reason).

### Tests
- Below the backlog threshold, inside the cooldown, recent activity cancelling, due after a quiet hour, settings from the environment and a named typo, the nudge line, run record validation, and against a store: empty, due with 50 settled captures, cooldown after a record, `server_status` carrying `refine`; on both backends, the settled-capture count equals the distinct capture ids `undecomposed` lists, across duplicates, unsettled, decomposed, recaptured, deleted and 1 MB captures; each backend's override equals the composed default, and the one-call observation's newest run and last capture match a category-filtered `list_page` and `capture_activity` (same-instant ids, sensitive, deleted and non-run rows); on SQLite the count still answers when `content` and `tags` cannot be decoded, which the full listing cannot.

## 2026-11-27 — Mutes: stop bringing something up unasked (Mill Board #1485, D118, D124)

### Added
- Mutes on an entity, a topic (and its subtree) or a tag, global or per project. A mute is a `preference` memory in category `mute` with `metadata.mute = {target: entity|topic|tag, value, on, project?}`; writes in that category are checked (preference kind, valid spec, entity or topic exists, a `topic:` name refused as an entity). No schema change, no new tool.
- CLI: `rusty-remind-me mute|unmute <entity|topic|tag> <VALUE> [--project NAME]` and `rusty-remind-me mutes`. Muting again re-enables the existing record; unmuting turns it off and keeps it.
- Muted memories leave the session and project briefs, the prompt hook (hits and dead-end warnings; muted memories and mute records are left out inside its search, before the hit limit, so they never take a real hit's place), reminders and persona lines in the session brief (left out before their caps; with no mutes the reminders read is the same single 50-row read, and with mutes `ReminderStore::in_window_where`, a new provided trait method, rejects muted and out-of-horizon reminders in one pass before the cap, judging the horizon by parsed time rather than stored text order) and the digest's recent memories (`muted_hidden` counts them; the Markdown says so). Mute records are never listed there and consolidation leaves them alone.
- An explicit `remind_me_search` still returns muted memories and marks each `"muted": true` (full and compact JSON) with a Markdown note. A project brief never mutes its own project entity.

### Tests
- Muted entity, tag and topic leave the brief; search still finds and marks; unmute restores and re-muting reuses the record; project scoping; digest count; validation; CLI parsing; muted matches not crowding an eligible prompt hit out; muted reminders (60 and 130) not crowding an eligible one out; a reminder stored at another offset judged by its time; `in_window_where` filtering before the limit on both backends; a muted persona line leaving the session brief.

## 2026-11-27 — Dialog store check on open (Mill Board #528, D132)

### Added
- `dialog_reconcile::check`: a read-only check of the dialog store against `memories`. It lists, by id, rows whose body blob is missing or the wrong size (`--full` also re-hashes each blob), rows with no live `memories` dialog row, and rows whose `memories` row has a different canonical hash (D77). It counts `memories` dialog rows the store does not hold yet as `not_migrated`, which is not a finding until the migration runs. Nothing is repaired, appended or deleted (D80).
- On open, the daemon and the stdio server run the quick check once on a background thread when a dialog store exists, and log one summary line with the counts and the time taken. They never wait for it. Counters `runs()` and `last_findings()` sit beside `dialog_shadow::failures()`.
- `rusty-remind-me dialogs check [--full]` prints the report as JSON and exits 1 when there are findings.
- `docs/handoff`: D132 (this slice's shape) and Q35 (whether the counts join `remind_me_server_status`, which is an MCP output change under D3, so it is left out).

### Tests
- No store means no report, no thread and no file created; a shadowed store is clean, with unshadowed rows only counted; each problem kind is listed by id; only `--full` sees a same-size corruption; the check changes no file; the background pass runs once and counts; CLI argument parsing.

## 2026-11-27 — Version checks so clients can't overwrite each other (Mill Board #1487, D119-D122, D125)

### Added
- `version` on reads: `remind_me_get` (each memory, with `memory_id` or `memory_ids`), the `remind_me_add` and `remind_me_update` replies, `remind_me_wiki_read` and the wiki write reply, `remind_me_project` `get`/`set`/`revert`, and their REST routes (`GET`/`PATCH /api/memories/{id}`, `GET /api/wiki/{slug}`, `POST /api/wiki`, `/api/projects`). It is `v1:` plus 16 hex characters of SHA-256 over what a write can change, computed on read and never stored: no schema or record change.
- Optional `if_version` on `remind_me_update`, `remind_me_wiki_write` (`"absent"` = create only) and `remind_me_project` `set`/`revert`, and on the same REST routes. On a mismatch nothing is written: MCP returns the ADR-0028 error `version_conflict` with `current_version` (and `updated_at` for a memory or page); REST answers 409 with the same body. A malformed value is refused as invalid input before any read. Without it, the last write wins as before.
- `StoreError::Conflict { current_version }`, `remind_me_core::version`.

### Changed
- A memory update now reads, checks and writes in one transaction (it read outside it before). Project `set`/`revert` check inside their existing transaction. A wiki page is written to a temporary file and renamed into place; an edit made in an editor between the check and the rename is the one race a file leaves.

### Tests
- Match writes, mismatch writes nothing (row, revision count, page, claim chain), absent precondition, malformed value, two writers holding one version on the Engine and SQLite backends (exactly one wins), and the same code and body over MCP and REST.

## 2026-11-27 — Per-client tool profile, format and brief budget; the `minimal` profile (Mill Board #1552 PR B, ADR-0028 step 3, D126-D131)

### Added
- `minimal` tool profile: search, get, add, auto_capture and brief only, for small local models. Before this, `minimal` was unrecognised and fell back to `full`. `minimal,<group>` adds a group; any part that turns on core (`core`, `standard`, `full`) wins. An alias works exactly when the tool it merged into is listed. A preset, not a group (ADR-0030 amended).
- `clients.json` entries take `profile`, `format` (`markdown` or `json`) and `brief_budget` (200 to 8000), checked at load; a bad value makes the registry unusable with the reason.
- For the resolved caller, the registry `profile` beats `REMIND_ME_TOOL_PROFILE`, `format` is the default `response_format` on every tool that takes one (an explicit value still wins), and `brief_budget` is `remind_me_brief`'s `token_budget` when the call sends none.
- The remote connector lists tools per caller (`tools_for`), so the list matches what that caller may call.
- A refused tool names the setting that turns it on: the client's `profile` in `clients.json` when the profile came from there, else `REMIND_ME_TOOL_PROFILE`. `remind_me_server_status`'s `tool_profile` gains `tools` (the count).

### Unchanged
- With no registry, or a client it does not list, profile and format resolve as before. No tool is renamed or removed; no schema change.
- Not yet: the ADR-0028 §3 CI test over descriptions and schemas (with #52/#54, D130).

### Tests
- `minimal` lists exactly five tools and refuses core ones with the remedy; `minimal,wiki`, `minimal,core`, `minimal,standard`; a registered profile beats the env and its refusal names the registry; an unlisted client keeps the env profile; a registered format becomes search's default and an explicit one wins; a registered brief budget is the default and an explicit one wins; registry field validation.

## 2026-11-27 — Dead ends that warn before they're repeated (Mill Board #1484, D115-D117, D123)

### Added
- `memory_type: dead_end`: an approach that was tried and failed. `metadata.tried` and `metadata.why_failed` are required (non-empty, at most 1,000 characters); `cost` is optional (positive minutes, or `low`/`medium`/`high`); `from` is optional and must name a live memory. Decay 0.03, type prior 1.1. Nothing existing is reclassified.
- `warnings` and `warnings_omitted` on `remind_me_search` (MCP only; the REST search page is unchanged): up to 3 dead ends the query repeats, outside the ranking and `limit`, within a quarter of the token budget. Matching is lexical (at least half of the dead end's words, and at least 2, appear in the query; stopwords and words under 3 characters ignored), in the request's project or with none, never sensitive unless asked. A warned dead end is left out of that response's hits. Markdown shows a "Dead ends" block above the hits; compact JSON cuts `tried`/`why_failed` to 200 characters.
- A `warnings` section first in the project and session briefs (the scope's dead ends plus projectless ones, newest first, up to 3; no longer repeated in activity) and in the prompt hook's brief (dead ends the prompt repeats in its project or with none, up to 2, inside the same 750-token budget; dead ends no longer take slots from the hook's ordinary hits; the hook script is unchanged). Warnings take the budget they need before the other sections share the rest, and a dead end that a stronger memory in its scope (its project or none) overrules is not shown.
- `remind_me_resolve` with `abandoned` or `reverted` adds `dead_end_hint` (JSON) or a closing line (Markdown) suggesting a dead end with `from` set. Nothing is created automatically.

### Not done
- No PreToolUse blocking hook (D117: worth adding if repeats persist despite warnings, or once dead ends record an exact command or path). Semantic matching is Q29.

### Tests
- Field validation and `from`; match, no match, other project, sensitive, cap and `limit` on search; the project brief's section and its absence from activity; the prompt hook's match, miss and cap; a long warning in a tight budget; another project's dead end or fact not silencing ours; many dead ends not crowding ordinary hits out of the prompt hook; resolve's hint; MCP Markdown and compact JSON.

## 2026-11-27 — Client registry: who is calling, by a stable id (Mill Board #1552 PR A, ADR-0028 step 2, D106-D109)

### Added
- `clients.json` beside the store (`REMIND_ME_CLIENTS_FILE` overrides): registered client ids (`[a-z0-9-]{1,40}`, `unknown` reserved) with handshake `aliases`, `oauth_clients` and REST `api_keys` names. A bad id, unknown field, blank value or a value claimed by two clients makes the file unusable, with the reason.
- With a valid registry, `client` resolves credential > `REMIND_ME_CLIENT` > registered handshake alias (the name before `/`, exactly) > `unknown`, so several bots on one MCP SDK are told apart. The raw handshake is kept in `metadata.client_app` on add, auto_capture and decompose; a value the caller set is never overwritten.
- REST: the verified API key's name (`default` for the flat key) is the call's credential.
- `remind_me_server_status` gains a `clients` block: `registry` (`off`, `unusable`, `ready`), `path`, `reason`, `registered`, `unknown_writes` (memory rows this process inserted as `unknown`) and `counting_since`.

### Unchanged
- With no `clients.json` (every install today) the old rule holds: handshake, then `REMIND_ME_CLIENT`, then `unknown`. Deploying changes no stamped value until the file is written.
- The capture-only credential's pinned name still stamps `client` in every registry state (D67).
- Not yet: the `client` filter on search (needs Nano's OK, D108) and OAuth client ids (D107). No schema change or migration.

### Tests
- Each resolution tier and registry state, the capture pin, invalid files; alias to id with `client_app` stored; env beats handshake; strangers counted as unknown; a registered API key name stamps its client over REST.

## 2026-11-27 — Pinnable persona card (Mill Board #1555, D101, D102)

### Added
- A person can write a persona line by hand: `remind_me_add` with category `persona` and `metadata.pinned: true`. Only a human writer (`written_by: human`) may, and only pinned; promoted lines still come from `remind_me_promote`. Moving one's own memory into `persona` with `remind_me_update` follows the same rule.
- `metadata.pinned` on any persona line, set or cleared with `remind_me_update`. A pinned line stands even when every source it was promoted from is superseded or deleted, is never offered for a refresh, and a `refreshes` naming it is refused (`PinnedRefresh`). It is still flagged `stale` when newer evidence arrives.
- `metadata.kind` on a persona line: `instruction`, `preference` or `trait`. The session brief prefixes the line with `INSTRUCTION:`, `PREFERENCE:` or `TRAIT:`.
- `remind_me_persona` statements carry `pinned` and `kind` when set, and the reply adds `total`.

### Changed
- Persona lists pinned lines first, then by vitality as before. The session brief keeps 10 persona lines; `remind_me_persona` lists at most 40 (`total` counts all). Before, it listed every line.
- Add and update refuse a non-boolean `pinned` or an unknown `kind` on a persona memory, naming the key. A sourceless persona line written by a model before this change is withheld (listed under `include_demoted`).

### Tests
- A pin survives supersession of all its sources; unpinning restores demotion; pinned first; the card caps at 40 with the true total; sourceless pins stand only when human-written; add refused for a model, unpinned or unknown kind; update refuses bad kind or pin and a model moving its memory into `persona`; a refresh never replaces a pin; brief line prefix.

## 2026-11-27 — Dialog store backup package (Mill Board #528, D78)

### Added
- Each backup also packages the dialog store, when the node has one, as `backups/<label>-<timestamp>.dialogs` (same label and timestamp as the engine backup): `dialogs.sqlite3` copied by `VACUUM INTO` and synced, the body blob of every row in that copy, and `manifest.jsonl` with each row's canonical hash (D77) and body hash. Built in `.dialogs.partial` and renamed. Only blobs the copy's rows name are copied, so orphan blobs from a crashed write are left out.
- `dialog_backup::verify` checks a package (every row matches the manifest, every blob its full sha256, counts equal) and `dialog_backup::restore` puts a verified package back as a new store directory, refusing an existing one, and checks the result again. No CLI or MCP surface yet; the restore drill before the migration uses these.
- `BackupOutcome.dialogs`: `written` (path and dialog count) or `failed` (error); left out of the output when there is no dialog store, so existing backups look the same. A failed package is logged and never fails the backup, because the engine copy is still the record in this phase (D82).
- `DialogStore::scan` (all rows, oldest first) with a conformance check; `DialogRecord::canonical_hash`; `SqliteDialogs::open_read_only` and `snapshot_into`; `db::dialogs::dir_beside` (moved from the shadow write).

### Changed
- Dialog packages are pruned to `BACKUP_RETENTION_COUNT` on their own count; `pruned` and `total_backups` still count engine backups only. Pruning is best effort: it lists packages without reading inside them, and a listing failure is logged and reported as `dialog_prune_warning` without failing the backup.

### Not in this change
- The cloud upload covers the engine backup only. Uploading the dialog package is a follow-up.
- Reconcile on open, the rebuild check (D77) and the migration of existing dialog rows (D3, dry run first).

### Tests
- Package round trip through restore with a shared body and an orphan blob; empty store; missing blob fails and leaves nothing; existing destination refused for create and restore; tampered blob fails verify and restore; dropped, altered and extra manifest lines fail verify; snapshot keeps the triggers; read-only handle refuses appends. Through `create_backup`: no store means no package and no output field; a written package shares the stem and verifies; a failed package is reported while the engine backup stands; packages prune to the retention count.

## 2026-11-26 — Entity overlap ranking signal measured and dropped (Mill Board #64, D92)

### Added
- `docs/research/64-entity-signal-spike.md`: the spike write-up. On the #59 fixture the signal passed D92, but only on a synthetic entity set written for the spike. On the #1563 real-query set, its best weight (0.5) lifted entity-query MRR by 0.002 and lowered recall@10 by 0.018, short of the 0.02 bar, so the verdict is drop. Aggregates only; the query set stays off-repo.

### Not merged
- The signal itself (`REMIND_ME_RRF_W_ENTITY`, `entity::resolve_query_entities`) and its runners stay on branch `claude/project-thread-q37cqo-64`. No code, config or ranking change ships.

## 2026-11-26 — Event time separate from record time (Mill Board #62, D86, D91)

### Added
- `metadata.occurred_at`: when a memory's event happened, as an RFC 3339 timestamp or `{from, to}` (both RFC 3339, `from < to`). "We shipped X on Oct 3" written on Oct 20 sorts and filters as Oct 3. It never replaces `created_at`.
- Add, update, decompose and auto_capture refuse a malformed value with the key named (`occurred_at`, `occurred_at.from`, `occurred_at.to`, or any other key in a span, such as `occurred_at.extra`). Update sets or clears it with the metadata it writes; an update that leaves metadata alone never checks the stored value. Existing rows are not rewritten or revalidated: a malformed stored value reads as absent.
- `time_field: occurred` on search: reads `metadata.occurred_at`, else `created_at`. A window admits an instant inside `[since, until)` and a span that overlaps it; a no-query window listing orders spans by their `to`. Both store backends share the scan, which parses metadata only for rows whose text names `occurred_at` (no index; a conformance check covers both).
- The add, decompose and auto_capture tool descriptions say to set it when the event's time differs from now, resolving relative dates to absolute ones.

### Changed
- The recency signal reads `occurred_at` (a span's `to`), else `created_at`, and compares parsed instants rather than strings. Vitality decay stays on `created_at`.
- With `REMIND_ME_DATE_PHRASES=on`, an inferred window reads `occurred` when the caller passed no `time_field`; an explicit `created` or `updated` is kept (D94). `RawTimeWindow.time_field` is now an `Option`, so an explicit `created` is told apart from absent; on the wire, absent still means `created`. The default `time_field` stays `created`, so existing since/until searches, digest, export and brief are unchanged.
- The #59 eval fixture gains six rows with `occurred` (days back, a `during` phrase, or a `span_days` span) and four `occurred` queries; `baseline.json` is re-blessed. On those queries, old code against new code on the same fixture and clock: plain modes MRR 0.875 to 0.833-0.875 (recency now picks the later event, and ranks a row about last month lower on a plain "last month" query), `+dates` modes recall@10 0.25 to 1.0 and MRR 0.125 to 0.80-0.875.

### Tests
- Valid and malformed values on each write path, naming the key; update sets, clears and refuses; a malformed stored value read as absent and not blocking an edit; a row written today about last month found by `occurred` and not by `created`; instant and span placement, span overlap at each edge, fallback to `created_at`; `time_field: occurred` parsing; recency ordering in rank and score fusion; inferred windows reading `occurred`; the conformance check on both backends.

## 2026-11-26 — Pinned questions: standing answers that know when they are out of date (Mill Board #61, D85, D90)

### Added
- `remind_me_saved_searches` gains three actions. `pin` makes a saved search a pinned question. `answer` records its answer: an existing wiki page's slug and the 1 to 100 live memory ids it was written from; the server stamps `answered_at` and keeps the query and filters it answered (and pins the search if needed). An optional `as_of` (RFC 3339) sets `answered_at` to when the evidence was read, capped at now, and is refused when the saved search changed after it (D96). `list_stale` returns `checked_at` and lists pinned questions whose answer is out of date, each with `reasons`, up to 5 `new_evidence` ids and the `evidence_gone` ids (deleted or superseded evidence, D95). Reasons: `unanswered`, `query_changed`, `answer_missing`, `evidence_gone`, `new_results` (the query now returns memories outside the evidence that were written or changed after the answer, read at 100 results with dormant memories included) and `related_evidence` (#60's stale check over the evidence). `query_changed` also covers a changed category, tags or include_sensitive, compared as search reads them (category literally, tags as a trimmed set). Saving, pinning and answering each read and write in one transaction, so a save racing an answer keeps both. Refresh is two-phase with no lock between calls: pass `list_stale`'s `checked_at` to `answer` as `as_of`, and evidence that lands in between shows on the next `list_stale`.
- The pin lives in the saved search's `filters` JSON as `pin`; no column. Re-saving a search keeps its pin.
- The session-start brief (`remind_me_brief`, session mode) gets a "Pinned questions to refresh" line with the count and up to 3 names, only when any are stale (D90); names longer than 24 characters are cut so the line fits a 2000-token SessionStart budget. Project briefs do not show it.

### Tests
- Unanswered pin is stale; fresh answer is not; a new result makes it stale and answering again clears it; an older memory entering the results does not flag; superseded evidence; missing answer page; re-save keeps the pin and a changed query is stale; answer input validation; the session brief line and its absence from a project brief.

## 2026-11-26 — Stale flags on wiki pages, persona and scenarios (Mill Board #60, D84, D88, D89)

### Added
- `staleness::stale_check`: an artifact is stale when a live, unsuperseded, non-dormant, non-sensitive memory created after its last write shares an entity with its sources and is not one of them. Project entities (kind `project`, or named like a source's project) and hub entities linked to more than 250 memories are skipped; tags and a shared project do not count (D88); when the sources have a project, evidence from another project or with none does not count, and a promoted source's own project does not set the scope. Returns `stale` (null when there are no sources) and up to 5 `new_evidence` ids, newest first. At most 500 candidate rows per check. Computed at read time; no schema change. #61 reuses it.
- `remind_me_wiki_read` returns `stale` and `new_evidence`, judged against the `mem_` ids the page cites; the markdown form opens with a stale note when stale.
- `remind_me_persona` gives each statement `stale` and `new_evidence`, judged against its scenarios and their facts since its content last changed (the newest revision that rewrote it, else `created_at`), so a statement revised in place is fresh, while a reminder, a tag edit or other bookkeeping that stamps `updated_at` does not hide older evidence; refresh candidates use the same watermark. The search bootstrap and the brief stay unflagged (they read `promotion::persona`, unchanged).
- `remind_me_promotion_candidates` lists stale scenarios (fact_to_scenario) and persona statements (scenario_to_persona) first as `refresh` candidates with `refresh_of` and `new_evidence`, taking at most half the page; a scenario's candidate carries its live facts plus the new evidence. Sensitive artifacts are never offered, and deleted or superseded sources are left out. `total_candidates` still counts new promotions only.
- `remind_me_promote` takes optional `refreshes`: the live promoted memory at the target rung that the promotion replaces, superseded in the same transaction. A refresh may reuse the replaced statement's exact sources. The source, refresh-target and duplicate-evidence checks now run inside that transaction too, so two concurrent refreshes of one artifact (or two promotions of the same evidence) leave one live result and the other is refused.
- `EntityStore::entities_of` (engine and SQLite, with a conformance check).

### Latency
- 25k memories, 50k links, release build: p50 21 ms, p95 30 ms per check, dominated by the engine's scan for the sources' links (links are indexed by entity only). `remind_me_persona` pays it once per statement.

### Tests
- Fresh; stale by entity; shared project only does not flag; project entity does not flag; other project does not flag; projectless evidence does not flag project sources; unrelated new memory does not flag; a new memory already a source does not flag; sensitive and superseded do not flag; hub skipped; evidence capped and newest first; candidate cap; no sources is unchecked; wiki page by cited ids; refresh candidate and supersede; persona refresh with the same sources; a bad `refreshes` refused; a sensitive artifact is not a refresh candidate; a withdrawn source is left out and the refresh still promotes; a statement on reverted decisions is not offered.

## 2026-11-26 — Backup and restore runbook (Mill Board #1622, D73)

### Added
- `docs/backup-restore.md`: what an engine backup holds and what it leaves out (the archive blob root, OAuth and API key files, the wiki, env files), how to restore the live store, and the scratch restore drill that passed on remindme on 2026-11-26 (72,765 records, 0 mismatches). It notes that `admin backup` keeps only the newest 10 backups. Docs only.

## 2026-11-26 — `--version` / `-V` on the CLI

### Added
- `rusty-remind-me --version` (or `-V`) prints `rusty-remind-me <crate version>` and exits, without opening or creating a store. Deploys no longer need `server_status` to confirm which build is installed.

## 2026-11-26 — 0.5.0: release

### Changed
- All five workspace crates and the plugin manifest are now 0.5.0. Merging this publishes the `v0.5.0` GitHub Release (release.yml). It collects the 66 pull requests merged since 0.4.2 (#361 to #428, the entries below); this change adds no code.
- Minor, not patch, because 0.4.2's surface changed: multi-node sync and the hub are removed (#372), the default MCP tool profile is `core` with admin tools moved to the CLI (ADR-0030 step 2), and `MemoryListInput::default()` lists 20 rows with `limit: 0` an error (#223).
- Upgrading from 0.4.2: the store moves to schema v33 (#367), which is one-way; keep a backup to roll back to a 0.4.2 binary.
- Highlights: the storage port (ADR-0035) with a SQLite backend and the R3 store benchmark; the append-only dialog store with opt-in shadow writes of captured dialogs (`REMIND_ME_DIALOG_SHADOW=1`, off by default; #528); dialog rows protected in place (#1616); decisions-log export, `decisions normalize --apply` with `--fold` project respelling and retype, and `decisions import --apply` (#1564, #1565); atomic updates and deletes (D62); duplicate warnings on save; search says how it ran; decisions and preferences never go dormant; the wiki compiles with a local model.
- Limits that still hold in 0.5.0: `decisions import --apply` and `decisions normalize --apply` are data migrations Nano runs against the live store only after a dry run (D3, D30; import also after the restore drill, D73); dialog shadow writes are off unless `REMIND_ME_DIALOG_SHADOW=1`, and nothing reads the dialog store yet; a retype's revision does not record the old `memory_type`.
- Every pull request merged since 0.4.2 is included; none is held back.
- Known issue, fix to follow in its own pull request (raised on #428): `decisions normalize --apply` sends its `Updated` events from inside the write transaction, so a configured event receiver can see an update before the row and its revision are committed, or for a write whose commit then fails. This predates #428 for add-ref; #428 extends it to respell and retype. Until the fix ships, don't treat those events as proof of a committed write, or run the apply with no receiver configured.

## 2026-11-26 — `decisions normalize --apply`: project folds and retype (Mill Board #1564, D71, D72, D83)

### Added
- `--fold FROM=TO` on `decisions normalize` (repeatable): a new `respell` bucket lists every live, non-sensitive, unsuperseded memory of any type whose project is exactly `FROM`, and `--apply` renames it to `TO` (D71: `--fold let_em_loose=let-em-loose`). Refused unless `FROM` and `TO` are two spellings of one name. The folds are validated as one set: a spelling folded twice, or a fold targeting a spelling another fold renames (inverse pair, chain, cycle), is refused, so a second apply renames nothing. Each respell row carries its planned fold; the write skips a row whose project has since moved to another fold's spelling. Without `--fold`, nothing is respelled.
- `decisions normalize --apply` now also applies the `retype` bucket (D72, D83): rows with `category: decision`, or whose content opens by defining a ref, that carry a rationale become `memory_type: decision`, with `metadata.decision_ref` when the ref is known. No project is assigned, no review is scheduled (D74), and a row without a rationale stays in "needs rationale" (D32).
- Order within one run: respell, retype, add ref; every row is re-read and re-planned in its own transaction, revision written last; claim rows skipped.
- `plan_normalize_with`, `apply_normalize_with`, `Fold` and `Folds` (the validated set) in `decisions_backfill`; the daemon ops `decisions_normalize_plan` and `decisions_normalize_apply` take an optional `folds` (serde default, so older clients work). `NormalizeApplied` gains `respelled` and `retyped`.

### Not yet
- Running it on the live store is Nano's (D3, D30): dry run with `--fold let_em_loose=let-em-loose` first. The revision log does not track `memory_type`, so a retype's revision records the metadata it replaced but not the old type (unchanged history format).

### Tests
- Fold parsing (blank side, same spelling, two different projects refused); fold sets (ambiguous, inverse, chained, cyclic refused) and a second apply that renames nothing; a respell skipped after an intervening project edit to another fold's spelling; respell matches the exact spelling, any type, and honours `--project`; one apply run respells, retypes and adds a ref to a row folded in the same run, leaves no-rationale and claim rows alone, schedules no review, records a revision, and a second run does nothing; CLI parsing of repeated `--fold` and its refusals.
## 2026-11-26 — Shadow-write captured dialogs to the dialog store (Mill Board #528, D82)

### Added
- `dialog_shadow`: with `REMIND_ME_DIALOG_SHADOW=1`, each dialog row a capture writes (the first and every continuation) is also appended to `<database file name>.dialogs/` beside the database, keyed by its memory id and carrying its `capture_id`, after redaction. Off by default; production behaviour is unchanged unless the flag is set. The `memories` row stays the record.
- A failed shadow write is logged and counted (`dialog_shadow::failures()`); the capture succeeds.

### Not yet
- Showing the failure count in `remind_me_server_status`, backfill of existing rows, reads, search over the store, backup, reconcile on open, the rebuild check and the migration are separate pull requests. No MCP tool name or signature changes.

### Tests
- Flag off touches no file; two databases in one directory keep separate stores; a first capture and its continuation land together with a token redacted; flag on appends the dialog under its memory id; a blocked store leaves the capture intact and counted; a record twice is one row.

## 2026-11-25 — Append-only dialog store: port and SQLite adapter (Mill Board #528, D75 to D81, ADR-0037)

### Added
- `db::dialogs::DialogStore`: an append-and-read-only port for verbatim dialogs, with a conformance suite (`dialog_conformance!`). The same id with identical content is a duplicate; the same id with different content is refused.
- `db::sqlite::SqliteDialogs`: the adapter, one `dialogs.sqlite3` file whose triggers abort any UPDATE or DELETE, a `dialogs_no_replace` trigger ignores an insert of an existing id (so REPLACE changes nothing, whatever a connection's settings), and the id is NOT NULL.
- `db::dialogs::DialogLog`: publishes the body with the new `BlobStore::put_durable` (synced file; an existing blob is verified and replaced if corrupt; the shard, root and root's parent flushed on every call; the root's parent must exist), then appends the row (512-byte head, sha256, byte count); a failed publication appends nothing. Reads a body back verified against its hash. `append` is one conflict-ignoring insert, so two connections racing on an id classify correctly.

### Not yet
- Nothing calls it: captures still write to `memories`, and no existing dialog is moved. The wiring, the backup package, the reconcile on open, the rebuild check and the migration (a data migration, D3, run by Nano after a dry run) are separate pull requests.

### Tests
- The four port checks on SQLite; UPDATE, DELETE and REPLACE refused by the file (REPLACE also from a second default-settings connection), and a NULL id refused; two connections on one file (same id same content, same id different content); a corrupt pre-existing blob replaced; a missing anchor refused; a retry over directories left by an earlier attempt; a failed publication appends no row; head cut on a character boundary; body stored once, idempotent on a rerun, read back verified; a missing or altered blob is an error.

## 2026-11-23 — `decisions import --apply`: import a repo decisions log (Mill Board #1564, D69 to D74)

### Added
- `rusty-remind-me decisions import <DECISIONS.md> --project <P> --apply` adds the plan's new entries as decisions of the project, re-planned at that moment, and prints what it wrote. Each entry's text is its statement; `metadata` holds `decision_ref`, `rationale`, `date`, `tag`, `confirms` and `imported: {source, line}`. Each entry gets `source` `decisions-import`. Each entry is one transaction: the recheck that its ref is absent, the choice of its link targets, the insert and the retiring of the decisions it supersedes (stated outright, same project); embedding and topic follow the commit. Entries go in supersession order, so an entry that supersedes a later one in the file waits for it; links forming a cycle refuse the import before any write, and an entry whose target is another entry of the file that was not written is held back. A link whose target is not exactly one live decision whose refs agree (project qualifier included) is listed as unlinked, never guessed. Changed, needs-rationale, conflicting and ambiguous rows are left for a person, including a row with a plain link beside an ambiguous one; a stored decision is never overwritten. A second run adds nothing, superseded imports included. Imported decisions get no review date (D74). This is a data migration (D3, D30): Nano runs it, after approving a dry run against the live store and after the restore drill (#1622, D73).
- `--ref-prefix P` reads every ref and every ref a link names as `P <ref>`, for two logs of one project that both number from D1 (`gui-design D93`, D69). Under a prefix, a row's text that opens by defining its own bare ref (`D93: ...`) is stored without that opening, so its content never names a ref other than the prefixed one and a later link can retire it. `--generate-refs P` gives a table with a `Date` column and no ref column the refs `P-<date>-<n>`, numbered per date in file order with struck rows counted (`mux-2026-10-21-1`, D70). `--rename-duplicates` imports a repeated ref as `<ref>b`, `<ref>c`, ... and lists each under "Renamed repeats" instead of making every copy a conflict. All three apply to dry runs too.
- The daemon op `decisions_import_apply`; `decisions_import_plan` takes the same optional `refs`.

### Changed
- The decisions-log export (#1565) dates a row by `valid_from`, else `metadata.date` when it is a `YYYY-MM-DD` day, else `created_at`, and orders rows by that date. An imported entry keeps its source log's Date rather than the import day; `valid_from` is not set by the import. A Date cell that is not a real `YYYY-MM-DD` day makes its row unparsed instead of being stored. A row superseding a row the parse rejected after reading its ref (bad Date, no decision text) is held back, not imported unlinked. Such rows also count in `--rename-duplicates` lettering and the repeated-ref check, in file order.
- `--rename-duplicates` strips a renamed row's unqualified opening definition of its old ref (`D1: ...` stored as `D1b` without the `D1:`), with or without a prefix, so a link to `D1b` can retire it and a rerun leaves it unchanged. A link may name a renamed ref (`D` plus 1 to 4 digits and one letter b to z), prefixed or not. A ref with more than 26 copies, rejected rows included, renames none of them: every copy is a conflict noted as repeating more than 26 times.
- A link whose target is an entry of the file retires it only when the plan read that entry as unchanged against one stored decision (or this run wrote it) and, inside the row's transaction, exactly one live decision still carries the ref with the file's text and rationale. Otherwise the row is held back with a reason naming the target, so a ref the file now gives another decision (repeats reordered under `--rename-duplicates`) never retires the stored one.

### Tests
- Generated refs per date with a struck row keeping its number and an undated row left unparsed; prefixed refs and link targets with a renamed repeat, and the conflict without the flag; an apply that adds, links, confirms and leaves no review date, then a second run that adds nothing; a stored decision with other text is reported as changed and left alone, and a link to an unknown ref stays unlinked; reversed and mixed table/section order, a cycle, a held-back entry, a target whose refs disagree, a row with a plain and an ambiguous link, a failed write rolled back, a ref written between planning and writing; an imported Date exported as written and in date order, an undated import exported by its created day, a malformed Date reported unparsed, an entry superseding such a row held back until it imports, and a rejected generated row numbered in its date's sequence so mending it later imports it without renumbering the rows after it; a rejected repeat taking its `--rename-duplicates` letter in file order, and making the ref a conflict without the flag; a prefixed row opening `D1: ...` superseded by a later row in one import and in two, unchanged on a rerun, and the opening kept without a prefix or when it names another ref; an unprefixed `D1: ...` row unchanged on a rerun and changed once its text after the opening changes; a renamed repeat superseded (prefixed and not, unchanged on a rerun) and confirmed by a link naming `D1b`, a renamed row opening `D7:` keeping its text, 26 copies imported as D1 to D1z, and 27 copies or 26 plus a rejected one all conflicts while other refs import; with D1 "A" and D1b "B" stored, swapping the two rows holds back a new `Supersedes D1b` row and leaves both live and unchanged, while without the swap it retires the stored D1b and a rerun adds nothing.

## 2026-11-23 — Store benchmark: crash check (G6) and relevance (G2) (Millwright R3, Mill Board #1618, D55 PR C)

### Added
- `store_bench crash <backend> d1:<backup> <dir>` (G6, with G4's memory; D56, D57). It loads D1 once into a private store, then kills a writer child with SIGKILL 200 times on it, accumulating: 100 kills in a stream of adds, updates and deletes, and 100 in a stream of pages sized like D3's. The child prints a `begin` line before each write and an `ack` line after its transaction commits, both flushed. It warms its write context before opening the store, so no `git` child inherits the store's lock. After each kill the parent reopens the store through the normal open and checks:
  - every acked write against what it intended, not what the store then held: an add or update names in its `begin` line the hash of the exact row it intends, built from its input; an add must leave that row and no revisions, an update that row plus the old revisions and one holding the old row, and a delete no live row, no revisions and, for a tombstone, the canonical one production's synced delete leaves: `(deleted)` as content, no tags, and no subject, predicate or object;
  - every acked memory against its model (state, tracked-column hash, text emptiness, revisions);
  - that the in-flight write left either the state it read before or exactly what an acked write of it would leave;
  - that no live memory is missing from the model;
  - a keyword search for each live nonce;
  - each acked page's blob (orphan blobs are counted);
  - the backend's own integrity check on the closed store: SQLite `PRAGMA integrity_check` plus FTS5 `integrity-check`, Attest's log verify, and for the engine a clean open plus a full read.

  The report gives each round's in-flight write, the child's peak memory before the kill, the reopen's peak, every failure, and `passed`. Per stream, `kills` counts where the kills fell: between writes, inside a write before its commit, or after the commit and before its ack, so a reader can judge how many hit a write. A stream with no kill inside a write gives no evidence for the in-flight check (D57): the report lists it under `insufficient`, keeps its counts, and the run does not pass.
- `store_bench relevance <backend> golden <dir>` (G2, D58): the #59 golden set on the candidate against the engine in the same run. `keyword` and `hashed` across the four strategies are gated at recall@10 and MRR within 0.02. The `+dates` modes are reported only. Engine drift from the blessed baseline over 0.02 makes the run invalid. `relevance <backend> d1:<backup> <dir> <queries> <vectors>` adds the #1563 set on D1 (D59) in keyword and vector modes. Relevant ids D1 lacks are left out of the denominator, and queries left with none are dropped and listed by ordinal. A score needs all 50 source queries before those exclusions (D55): the report gives `scoring_input` and `source_queries_required`, and a shorter set, such as a synthetic fixture, is scored but never passes. Each query needs exactly one vector; a duplicate ordinal or one the set lacks is refused. No query text appears in the report. A search that degrades (a stage skipped or failed, so it ranks a fallback's results) is counted per cell in `degraded_searches` and makes the run invalid, in both sets, rather than being scored as a full search. The vectors are bound to the backup: their header carries its fingerprint (`backup_sha256`, the SHA-256 of its directory tree), and a run refuses vectors made for any other backup before scoring. Errors reading the queries or vectors name a line or query ordinal and a fixed class, never a path, a parser's message or the files' content.
- Example `embed_queries <backup> <queries> <vectors>` (D59): embeds the #1563 queries once, as queries, with the configured embedder. It only reads the backup, to fingerprint it. The file's header names the backend, model, dimension, role, the backup's directory name and its fingerprint, and relevance refuses vectors whose header does not match the loaded backup and D1's identity. The output is created new and 0600. Its errors name no path, query text or provider message.
- `Candidate` takes a `verify` (the integrity check above). The #59 eval's fixture, ranker and scores move to `tests/retrieval_eval/shared.rs`, shared by the test and the relevance mode.
- The "not a scoring run" label is gone: every R3 workload is in.

### Found
- The crash mode found that the engine could fail G6: its transaction covered memory rows but not `memory_revisions`, so a kill inside an update could leave the revision without its row change (Q22). Nano decided to fix the engine before the scoring run (D62), and #418 did, so the crash test now asserts a pass for every candidate.

### Tests
- Real kills on a small D1, ten rounds of each stream on the engine and SQLite; both pass every check. The check finds a revision left without its row change, an edit made behind the model's back, an orphan blob, an add that landed another row than it intended though its nonce is there, and a tombstone not in the canonical form; a synced delete through the crash stream's own write path leaves the canonical tombstone and passes the check. Every kill is counted where it fell, and a stream with no in-flight kill is reported insufficient and fails the run. A short query set is reported incomplete and does not pass; a duplicate or out-of-range vector ordinal is refused. A backup's fingerprint is stable and changes with any byte or name; vectors for another backup are refused; a vector search whose embedder fails is counted as degraded; a malformed private line, a missing file and a provider error are reported without their text or path. A cut or foreign output line is not a protocol line. An update must add exactly the old row as a revision. The golden set scores a candidate against the engine. The #1563 set drops queries D1 cannot hold and reports no query text. `embed_queries` numbers the set from 1, embeds as queries, refuses a wrong-size vector without naming its text, and refuses an existing output.

## 2026-11-23 — A resent capture repairs a source lost to an archive outage; resolve and review land whole (Mill Board #1621, #1595)

### Fixed
- When the raw-transcript archive could not be written during a capture, sending the same transcript again once the archive is back now gives the rows it holds their source (#1621). Before, a copy the record already held changed nothing, so those rows had no source for good. Only a row with no source is repaired, only from a copy that holds that row's messages exactly (by id where the row lists them, else by text at the row's place), and no dialog row is added or changed. The first row takes the copy as the session's archive only when that archive is missing or the copy extends it byte for byte; a continuation takes exactly its own lines under its own archive, as when it was written. A shorter copy that does not hold a row leaves it without a source.
- `remind_me_resolve` and `remind_me_review` write their revision, their edit and any demotion in one transaction, joining the caller's when one is open (#1595). A failure part way used to leave a revision recording a change that never happened. `decisions normalize --apply` and every update and delete already ran in one (#406, #418).

### Docs
- The #408 entry lists all three unplaced labels: `unplaced_ambiguous`, `unplaced_no_overlap` and `unplaced_id_conflict`.

### Tests
- An archive unavailable on the first capture and back for the resend: the first row reads back its exact bytes, one archive is kept, a second resend adds nothing. The same for a continuation recorded during an outage. A shorter resend repairs nothing it does not hold.
- A resolve and a review whose edit fails after the revision leave neither; inside a caller's failed transaction a resolve is undone with it; a review then a resolve each add one revision.

## 2026-11-23 — Updates and deletes are atomic; an engine transaction covers revisions and the wiki (Q21, Q22, D62)

### Fixed
- An update now writes its revision and its edit in one transaction, and a delete removes the row, its chunks, links, feedback, associations and revisions in one (Q21). If the caller already has a transaction open, they join it, so `bulk_delete`, undo-import and any other caller inside a larger write keep working. Before this fix, a crash between the steps could leave a revision holding the current value, or a deleted memory's revisions still holding its text.
- In an engine transaction, writes to the tables outside the memories core now land with the transaction or not at all, as core writes already did. Those tables are revisions, wiki pages, links and meta, saved searches, import archives, the sync log and analytics. Each such write first puts the record it replaces in the undo log, synced, and joins the transaction's redo batch. A crash before the commit, or a rolled-back transaction, now puts those writes back. A crash after the commit keeps them. Before this fix, a process killed inside an update could keep the new revision and lose the change to the memory. R3's crash check found this (Q22).
- A write to one of those tables that fails inside a transaction now stops the transaction from committing, even if its caller handles the error: committing it would journal a write the tables never took. The transaction can then only be rolled back.
- A revision whose project was known to be empty keeps that through the undo and redo logs and a change sink. Plain JSON wrote it like an unknown project, so a rolled-back or replayed revision lost the difference, and reverting to it left the project alone. The JSON form for it is now `{"known": null}`; a project name and an unknown project are written as before, and the revisions table's own format is unchanged.

### Downgrading
- The undo log and the redo journal can now hold writes to those tables, and a build from before this change cannot open a store where either still does. The undo log can hold them after a crash inside a transaction. The redo journal can hold them alone after a crash, or a failed checkpoint, between a commit and its checkpoints, and a transaction error that leaves the store needing reopening leaves them there too, even if the process then stops in an orderly way. Before downgrading, open the store with this build, make sure it opens without error (opening rolls back the undo log, replays the redo journal and empties both), then stop it with no crash or failed transaction after that open.

### Tests
- `atomically` rolls back on its own error and, inside a transaction, joins it without a nesting error, so the outer outcome decides. An update and a delete inside a rolled-back transaction leave the row and its revisions as they were, and on their own they still land.
- A crash inside a transaction, a rolled-back transaction, a committed one, and a crash after the commit, each with a revision added, a revision deleted and a wiki page written, leave every table as the transaction's outcome says. The wiki's search follows.
- A noted write that never lands, or a failed operation, inside a transaction makes the commit fail and roll back. A deleted revision whose project was known to be empty comes back that way after a rollback and after a crash. Revision JSON round-trips all three project states and still reads the older form, and the revisions table keeps every state across a reopen.

## 2026-11-23 — Store benchmark: D3 bulk ingest with searches alongside (Millwright R3, Mill Board #1618, D55 PR B)

### Added
- `store_bench` takes `d3:<backup>`: D1, then 50,000 raw pages of 10 to 30 KB bulk-ingested (workload 5), each body to the blob store and its row a head and a link (D50). The four readers search idle first, then beside the ingest on the same inputs, cycling through their queries from the first page to the last, so no part of the timed ingest runs without search load (D54's validity rule applies; the report gives the readers' least coverage of the ingest). A write that fails partway stops the readers too, and the run fails with that write's error. The report has the total ingest time (the 30-minute target), both reader runs and their hybrid p95 ratio (the 2x target), and the disk after ingest.
- A D3 run ingests its pages right after the D1 cold open, before any other workload, then takes a second cold open on the store as the ingest left it (`cold_open_after_ingest`): its time is G7 on D3, its child idle memory G3, and that idle over the first cold open's is G5 (`g5_idle_ratio`, null in an in-process run). D1's dialogs already carry their full bodies in the blob store, so D3 adds only the pages. Real datasets need Unix, as D1 and D2 do.

### Tests
- D3 ingests 1,500 pages beside the readers after an idle run, every page under search load with the readers covering the ingest to its last page; its bodies land in the blob store, both cold opens run, and the restore matches.

## 2026-11-22 — Store benchmark: D1 and D2 datasets, cold open and idle memory (Millwright R3, Mill Board #1618, D55 PR A)

### Added
- `store_bench` takes a dataset: `<n>` synthetic memories as before, `d1:<backup>` or `d2:<backup>`.
  - **D1:** a private copy of a `manual-*.engine` backup is opened as any node opens its store, and every memory (tombstones included), chunk vector, entity (with its `node_id`), memory-entity link, relation, reference and the embedding identity are written into the candidate through its ports. Dialog bodies go to the blob store with a head and a link (D50, D51). The backup itself is never opened. The copy refuses anything but plain files and directories before writing, is private to the user, and is removed on every exit. A backup and a run root that overlap are refused, with symlinks in the root resolved (through its nearest existing ancestor) before the check.
  - **Parity:** before any timing, the candidate is compared row by row with the opened copy (after normal startup's housekeeping, not the untouched backup; the report says so) (each memory as the loader writes it, each stored graph and chunk row, each reference, the embedding identity); any difference fails the run.
  - **D2:** D1 grown to 75,000 memories with synthetic ones, their seeded vectors written straight to their chunks; refused when the store's vectors are not 1024-dim.
  - Queries on D1 and D2 are document-derived and serve timing only, not G2: a sampled memory's leading words with its stored vector, each text used once. Timed adds and the loaded writer keep the inherited embedding identity, which the run checks is unchanged after the workloads and a reopen.
- **Cold open (G7) and idle memory (G5 baseline):** right after the dataset is loaded, before any workload changes the store, a child process opens it and answers one hybrid search, timed from spawn to its first line. The query reaches the child on stdin. With the store still open the child idles 2 s and reports its resident and peak memory; the parent's workload peak is reported separately. Each read of the child is bounded, and a child that overruns or fails is killed and reaped. `R3_DROP_CACHES=1` drops the page cache first (refused under CI), and the report labels the open cold only then; otherwise it is a warm open, not G7 cold-cache evidence. The report carries the run's cgroup `memory.max` and `cpu.max`; `R3_REQUIRE_CGROUP=1` fails a run without remindme's limits.
- Each run lives in its own private directory, created 0700 and checked; real datasets are refused where that cannot be verified (off Unix: no ACL check, so fail closed). The directory also holds the D1 copy, the package and the restore; the run directory carries a marker; the `cold` child refuses any other directory, and the `cold` and `restore` children refuse a configured model or cloud upload as the parent does.
- Updates and deletes sample only rows the store lets them change, by the same append-only check the edits make: dialogs and claims stay loaded but out of the samples, and the report's `edit_pool` counts both.
- `open` mode is synthetic only. The report's `n` is now `dataset` and `memories`.

### Tests
- D1 loads every row kind into the engine and SQLite with parity matched, real adds timed, the embedding identity unchanged, a matched isolated restore and a cold open; the backup is left alone. D2 grows to its total. A missing backup, and a root overlapping the backup, are refused before anything is written. Parity catches a row changed after the load. A shared query text is used once. A query dimension error names the query by ordinal, never by its text. Off Unix, a real dataset is refused before anything is written. A copy refuses a symlink before writing and is private. Only remindme's cgroup limits match. The cold child's store stays open (its lock held) until after the idle sample. Only a dropped cache is labelled cold. The cold child opens only a run directory. The package and restore sit inside the run's private directory. A run root symlinked into the backup is refused. A store holding a project claim finishes, with the claim out of the edit samples. Tests that open a store run one at a time: a write spawns `git` to stamp its context, and a child spawned while another test holds a store lock inherits that lock until it execs, so a parallel reopen was refused.

## 2026-11-22 — Store benchmark: same body layout, isolated G8 restore, overlap and G1 checks (Millwright R3, Mill Board #1618)

### Added
- `blobs::BlobStore` (audit seam 3, D50): content-addressed blobs at `<root>/<key[0..2]>/<key>`, written idempotently by rename from a staging file each writer creates for itself (a writer that loses a publish race for the same key succeeds), with `put`, `put_keyed`, `get` and `verify`. It's hidden from the docs. `archive.rs` writes through it with the same root, 16-hex keys and layout, so nothing on disk changes. Production backups are unchanged (Q20).
- `store_bench` closes the gaps #413 listed before any scoring:
  - **Body layout (D50, D51):** every dialog and wiki page body goes whole to a blob store under the run. Each row keeps a 512-byte head and a link (`metadata.source_artifact`, or a `blob:` page summary). The harness does this, so the layout is the same on every candidate. It also adds 10 to 30 KB pages, one per ten memories.
  - **Disk (D53):** reported for the store, the candidate's temporary files (`store.temp`, Attest's engine tables) and the blobs, with their total, after fill and at the end.
  - **Writer overlap (D54):** the same four readers run idle and beside the writer. One monotonic clock times each successful write's completion and each reader's span, from its first timed query to its last. A run where the writer covers less than 95% of any span, or completes no write inside one, fails as invalid. The memory row counts just outside each span are reported as diagnostics. If the writer's first write fails, the run fails with that error instead of hanging.
  - **G8 (D52):** the package holds the candidate's own backup, a copy of the blobs and a manifest. The source run is moved away, and a child process restores the package into a fresh directory and reads back, by content hash keyed by identity, every memory, page, reference and linked body, plus every entity, memory-entity link, relation and chunk vector as stored (`node_id` and the stored `chunk_ix` included). Any difference, even at the same row count, or a missing or altered body, fails the run. Other tables (feedback, promotions, sessions, outbox and the rest) are outside the manifest.
  - **G1 beyond the port suites:** an update or delete of a dialog is refused and leaves the row unchanged. Readers counting rows while a writer commits must only ever see whole transactions; this is reported as scoped smoke (counts, not each transaction or a content snapshot).
  - The run refuses a configured cloud backup upload.
- `testing::stored_rows` and `testing::stored_columns` (hidden, like the rest of `testing`) read the graph and chunk tables as stored, with the columns the ports leave out. `TestRows` gains `stored_rows`, on the engine and SQLite. The public row structs are unchanged.
- `attest_store::open_at` keeps the engine tables in a directory the caller names, rebuilt from the log at every open; it clears only scratch whose `ATTEST_R3_SCRATCH` mark names the same log, and refuses an unmarked directory or another run's. It creates the scratch exclusively, so of two logs racing for one absent path only one gets it. `attest_store::package` copies the log alone, without the lock.

### Security
- `url` 2.5.8 to 2.5.9 (and `form_urlencoded` 1.2.3) in the lockfile, for RUSTSEC-2026-0592 (unbounded `blob:` recursion in `Url::origin()`), which `cargo-deny` began failing on `main` as well.

### Tests
- Blob keys, sharding, idempotence, tamper detection, refused path keys and 16 concurrent puts of one key. A failed first write ends the loaded-reader run within a bounded wait. A write completing after a reader's last query is rejected and one inside its span accepted. Head cut on a char boundary, body links, manifest comparison (including a body altered on both sides, and a relation changed at the same count, from a real store; a changed `node_id` and one embedding at another chunk index). Stored rows carry `node_id` and `chunk_ix` on both backends. Attest `open_at` rebuild, second-opener refusal and refusal to clear an unmarked directory or another log's marked scratch, two logs racing for one scratch path, a dialog without its body link failing G8, a package restored from the log alone, and a forced collision on the conformance fixtures' directory.
- Smoke runs at 1,000 and 2,000 memories on all three candidates pass every check, with restore isolated in a child process. These are not scores.

## 2026-11-22 — Port conformance suites exported; Attest runs them (Millwright R3, Mill Board #1618)

### Added
- The 19 port conformance suites are exported for crates outside the workspace (D46): each `db::<group>::conformance` module is `pub`, and each `*_conformance!` macro is `#[macro_export]` at the crate root (`remind_me_core::memory_conformance!` and so on), all hidden from the docs. They are always compiled and need no dev-dependency. The in-crate runs on the engine and SQLite are unchanged.
- `bench/attest_store/tests/conformance.rs`: every suite on the Attest candidate, each test on a fresh Attest log, so Attest G1 can be assessed (D45). All 69 pass locally; the bench crate stays outside CI.

### Docs
- Pack defaults D50 to D54 (R3 body layout in the blob store, 512-byte head, isolated G8 restore package, disk accounting, writer-overlap validity) and open question Q20.

## 2026-11-22 — Attest candidate for the store benchmark (Millwright R3, Mill Board #1618)

### Added
- `bench/attest_store`: R3's Attest candidate (D45, D47), a bench-only crate outside the workspace with its own lockfile, so Attest and its rusty_mill tag never enter remind-me's dependency graph or CI. Attest's append-only log is the durable store; the engine's tables and indexes live in a temporary directory, rebuilt from the log at open. Every durable write reaches the log as one Attest transaction before it is acknowledged. Its `store_bench` example runs the shared harness on `attest`, `engine` and `sqlite`. Smoke runs only, as for #412. Known gaps before scoring: the temporary engine's files are not counted in `disk_mb`, a backup copies the temporary tables rather than the log (so `restore` is not G8 evidence), and Attest G1 needs the conformance export (D46).
- `EngineTables::set_change_sink` and `apply_captured` (D48): new `pub` items under `engine::capture`, hidden from the docs. A sink receives durable writes as table, key and record JSON, and captured writes replay onto fresh tables. With a sink set, the sink sees whole operations only. A transaction's writes, core or not, go over as one unit when it commits; an abandoned transaction hands over nothing and puts back the other tables' records too. A multi-row write outside a transaction goes over as one unit, and puts its records back if it fails. Sequence ids are reserved in blocks of 64: the block's high-water mark reaches the sink, as a unit with no rows, before any id in it is issued, so a replay never reissues an id, even one whose record was deleted or never committed; a failed reservation issues nothing. A failed sink, or records that cannot be put back, leave the tables refusing writes and commits until reopened. With no sink set, nothing is serialised and the engine behaves as before; production sets none.

### Tests
- Captured writes replay onto fresh tables. A committed mixed transaction is one unit and rebuilds with its row and revision together; an abandoned one hands over nothing and puts records back; a multi-row write is one unit; a failed hand-over fails closed and the tables rebuilt from the sink hold every earlier unit and none of the failed one; tables that need reopening refuse writes and commits; a rebuild never reissues a deleted top id or one issued in an abandoned page or an indeterminate commit; a failed reservation issues no id; ids are reserved in blocks. In `bench/attest_store`: writes and a delete survive a reopen built from the log alone, the full-text index comes back, an aborted mixed edit leaves nothing in the log, a reopen never reissues a deleted revision id, and a second opener is refused by Attest's lock.

## 2026-11-21 — Store benchmark harness on any backend (Millwright R3, Mill Board #1618)

### Added
- `examples/store_bench` runs R3's workloads on the engine or SQLite through `Database::open_backend`: writes, keyword, semantic and hybrid search over seeded 1024-dim vectors, the vitality pass, one- and two-hop entity walks, hybrid search beside a live writer, updates, deletes, and a backup restored and compared. The workloads live in `harness.rs` behind `harness::run`/`measure`, so a bench-only candidate (Attest, D45) runs the same code. Smoke runs only: warm reopen and the restore check are not G7 or G8 evidence. Each run gets a new directory of its own and deletes nothing; it is offline and refuses to start when an embedder, query expansion or reranking is configured; query vectors are made before timing; a degraded search, a no-op delete or a restore mismatch fails the run.
### Changed
- `retrieval::SearchTiming` has a `failed` list (D49): a semantic stage that errors (the embedder or the vector scan) is reported there and counted by `degraded()`, instead of passing for a clean search. Search still falls back to keyword results, and the MCP search output shows a neutral "semantic stage failed, results may be incomplete" notice, separate from the deadline notice. The log line names the stage only, never the underlying error, which can carry a provider's raw response. The field is left out of the serialized form when empty.

### Tests
- A failed semantic stage is reported with the keyword results kept; the MCP notice for a failed stage does not mention a deadline; the benchmark's minimum size (n = 1, no editable rows) completes with skipped edits, and n = 0 is refused before any directory is made. The example's tests run with `cargo test`.

## 2026-11-21 — SQLite backend for the store benchmark (Millwright R3, Mill Board #1618)

### Added
- `db::sqlite::SqliteTables`: every storage port and `Backend` over one SQLite file (`remind_me.sqlite3` in a directory), for R3's benchmark. Real columns for memories and the hot groups, a contentless FTS5 index and a tag table kept in step in the same write, the outbox in that write while `sync_enabled` is on, vectors as BLOBs scored in process, WAL with `BEGIN IMMEDIATE` transactions, exclusive file locking so one process owns the store, `VACUUM INTO` backups. It reuses the engine's row logic (`MemoryRow`, edits, curation rules) rather than repeating it. Production still opens the engine. Adapter scaffolding, not benchmark parity: page and dialog bodies are inline, not in the blob store the R3 baseline sets (D40/D41/D43); every candidate gets the same body layout, and G8 an isolated restore of a self-contained package, before anything is scored.
- `testing::TestRows`: the raw-row helpers in `crate::testing` go through this port, implemented by the engine and SQLite, reached through the defaulted `Backend::test_rows` (D42).
### Changed
- Engine row helpers the adapter shares are `pub(crate)`; a few curation helpers take any row source. No behaviour, schema, data or MCP/API change.

### Tests
- Every port's conformance suite runs on SQLite (72 tests), plus five SQLite tests for transactions, backup, compaction and the store lock; the raw-row test runs on both backends. With the default backend pointed at SQLite, 2,710 of 2,725 workspace tests pass; the 15 others test the engine itself.

## 2026-11-21 — Storage port: the store holds a backend (ADR-0035 step 6, Millwright R2)

### Changed
- `db::backend::Backend` is the supertrait of every storage port plus the whole-store operations (transaction begin, commit and rollback; rebuilding derived indexes; compaction; backup). The engine implements it. `Store` now holds a `BackendLock` over a `Box<dyn Backend>` instead of the engine lock, `Store::transaction` runs through the backend, and repositories reach their port through `Store::backend()`.
- `Database::open_backend` opens a database on any `Backend`, with the same start-up work as `open`; R3's store benchmark uses it to run the suites on other stores.
- Rebuilding indexes, backups and compaction go through the backend; the vitality floor check is `KeywordFilter::vital_enough`. `crate::testing`'s raw-row helpers refuse with an error on a backend that is not the engine.
### Fixed
- A nested transaction on the same thread is refused with `StoreError::Invalid` and no longer releases the outer transaction's gate, which could let another thread read or write while the outer one was still open. A failed commit that leaves the transaction open is rolled back before other threads get in. A commit or rollback that does not settle (on the engine: any redo-journal error, whose outcome is indeterminate, or a failed rollback or checkpoint) now fails the store closed: every read and write on every thread returns an error until the database is reopened, and reopening recovers the page whole or not at all from the undo log and redo journal. Previously readers could see such a page, and writes after a failed rollback were refused but reads were not.
- Otherwise no behaviour, schema, data or MCP/API change.

### Tests
- The transaction-gate tests move to `db::backend`; a new test opens a database on a handed-in backend and checks rollback, commit, index rebuild and compaction through it.
- Two concurrency tests: a nested begin is refused while the outer transaction keeps the gate, and readers on other threads, through the store wrapper, see a committed batch whole and none of a rolled-back one, with a nested attempt part-way through. Both fail on the old gate. Three journal-fault tests on a disposable database (a sync failure after a whole redo frame, a torn frame, a failed undo checkpoint during rollback) check that the store refuses every caller and that reopening recovers the page whole, or none of it. The engine's `test-support` feature is enabled for this crate's tests only.

## 2026-11-21 — Storage port: references, related, sessions, vectors and wiki (ADR-0035, Millwright R2, Mill Board #1617)

### Changed
- The last five storage ports, each implemented by the engine with that group's free functions folded into the `impl`: `db::references::ReferenceStore` (`memory_references`), `db::related::RelatedStore` (`memory_associations` and the expansion reads through entities, document position and co-retrieval), `db::sessions::SessionStore` (`sessions`), `db::vectors::VectorStore` (`vec_chunks` and `embedding_meta`) and `db::wiki::WikiStore` (the wiki pages, links, meta and full-text index). `References`, `Related`, `Sessions`, `Vectors` and `WikiIndex` lock per call and go through them. No behaviour, schema or caller changes.
- Every table group now has a port. The wiki reads that could not fail on the engine return `Result` through the port, as ADR-0035 item 2 asks.
- ADR-0035 lists what remains before a second backend can run the whole suite: the store holding a backend, the transaction moving into it, and four reaches that still go past the ports.

### Tests
- `reference_conformance!`, `related_conformance!`, `session_conformance!`, `vector_conformance!` and `wiki_conformance!` run on temporary engine tables; the related and vector suites seed through `MemoryStore` and `EntityStore`. Each facade keeps one test that it reaches the store through the port.

## 2026-11-21 — Dialog rows protected in place (Mill Board #1616)

### Changed
- A dialog row (category `dialog`, the verbatim record) can no longer be edited or deleted through the generic write paths: `remind_me_update` and `PUT /api/memories/:id`, `remind_me_delete` and `DELETE`, `POST /api/memories/bulk/delete` and `bulk/tag` (a dialog anywhere in the batch refuses the batch before anything is written), `remind_me_annotate` (that item reports the refusal), and `supersedes` on `remind_me_add`. Each refusal is `memory <id> is a dialog (the verbatim record) and cannot be edited or deleted`. Updating a non-dialog memory into the `dialog` category still works, and protects it from then on.
- `remind_me_undo_import` refuses an import that holds dialog rows, dry run included, and removes nothing.
- `remind_me_reclassify` leaves dialogs as they are and lists them in a new `refused` field; `remind_me_reclassify_batch` no longer offers them.
- `remind_me_consolidate` never takes a dialog as a merge candidate (it could before), a contradicting fact from a capture or annotation never supersedes a dialog that carries a triple, and a changed-file re-import no longer supersedes the old import's dialog rows (pack D13).
- Dialogs never go dormant, and `remind_me_vitality_report` leaves them out of its counts. Default search already left them out unless `include_raw` (ADR-0029); a test now pins it.
- A session transcript's recapture no longer rewrites its dialog row: the first dialog row is read-only, the turns added since go into a new continuation dialog row (`metadata.type` `dialog_continuation`, same capture id, `continues`, `from_message`, `messages`), and only the summary is refreshed, all in one transaction (Nano, pack Q14). New turns are placed by message id when every message carries one and every dialog row lists its ids (`metadata.message_ids`); otherwise by an overlap of whole messages (never substrings, so a new turn that is only the start of an earlier one stays new) only when exactly one run of the transcript's first messages ends the record and that run occurs nowhere else in it; matching is linear in the record's length. A row whose messages cannot be told apart from its recorded count, or the fragment a truncated row opens with, matches nothing. A copy the record already holds, such as an older shorter one sent late, adds nothing and leaves the summary alone. When placement cannot be shown, the transcript is kept whole with `metadata.placement` `unplaced_ambiguous`, `unplaced_no_overlap` or `unplaced_id_conflict` (placed rows say `id` or `overlap`), so no turn is skipped and no possible duplicate goes unmarked. A continuation row is not cut to the 200,000-character dialog cap. The recorded message count is the sum of the dialog rows' own counts, not the summary's. Re-sending a transcript with no new turns adds nothing. Each continuation records its `sequence` (the first row is 0) and rows are read back in that order, never by timestamp; a continuation keeps the first row's `sensitive` flag. The session's raw transcript archive (`session:<id>`) holds the transcript the first row came from and is replaced only by a placed recapture whose transcript extends it byte for byte; a held copy changes nothing. Each continuation's source is kept under its own row (`row:<memory id>`, a namespace apart from sessions): exactly the lines of the messages it holds, never held lines between them, or no source at all when a line it needs also holds a message it does not. The first row no longer points at the whole latest file. Recorded rows are split using every role the record holds (each row lists its `roles`), not only the incoming transcript's. A row's message boundaries are trusted only when it lists its roles or its recorded count confirms the split; a legacy row with neither compares as nothing, so a tail sent against it is kept unplaced, and a submission an unplaced row already holds exactly (a retry) adds no copy: compared position by position: two known ids that differ at any position make it new turns however equal the text, ids alone decide when every position has two, and otherwise the whole submission must equal the whole row. Dialog rows list an id per message (`message_ids`, `null` where a message had none; none for a truncated first row). Text placement never matches equal text across a known differing id: such a transcript is kept as `unplaced_id_conflict`. Continuation rows are stamped with the node, client and writer as the first capture is, keeping the first row's session fields. Unplaced rows sit outside the placed sequence: text placement compares against placed rows only, `from_message` counts placed messages, and the watcher's `IfLonger` gate counts placed messages only, so an unplaced copy cannot make a capture look longer than a newer reading. Skeleton writes and node reads use the whole dialog, the first row then its continuations in order, so a node can cover appended turns.
- `remind_me_revert` refuses a dialog row inside the restore write and writes its revision only after the restore succeeds, so a refused revert leaves no revision.
- Superseding (contradicting facts, `supersedes`, re-import) and consolidation merges check the dialog category inside the write that commits them, not in a read before it.
- No schema change, no data migration; no existing row is touched by this change.

## 2026-11-19 — Decisions normalise apply

### Added
- `rusty-remind-me decisions normalize --apply [--project <p>] [--json]`: writes `metadata.decision_ref` on every memory the plan lists under "add ref" (refs held under the legacy `decision_id` or `decision` keys, or opening the content), merged into existing metadata; legacy keys are kept. Re-plans at apply time and is idempotent. Each row is one transaction that re-reads and re-checks the memory, merges into its current metadata and records a revision as its last write, so a failure rolls back the row with no revision left; rows changed since planning are skipped, failures are reported, and neither stops the rest. Dry run stays the default. Retype, needs-rationale and conflict rows are not written.
- `remind_me_core::decisions_backfill::apply_normalize` and daemon op `DecisionsNormalizeApply`, the first decisions op that writes; it uses the daemon token like every other write op.

## 2026-11-18 — Decisions normalise and import dry runs (Mill Board #1564)

### Added
- `rusty-remind-me decisions normalize [--project <p>] [--json]` and `rusty-remind-me decisions import <DECISIONS.md> --project <p> [--json]`: dry-run plans only, nothing is written (Nano chose a dry-run report first, pack D30). Normalise proposes `memory_type: decision` for legacy `category: decision` rows and for memories whose content opens by defining a ref, and `metadata.decision_ref` for decisions whose ref sits under `decision_id` or `decision`. Rows with no rationale, a project that disagrees with the content, or only a mention are reported, not proposed.
- The import parser reads markdown tables by header name (D-number or slug keys, rows continuing after a blank line) and `## D<n>. Title` sections. It reports rows with no ref, refs used twice, and struck-through rows. Only `supersedes D<n>` proposes a supersedes link. `confirms D<n>` is listed separately, and any other wording about superseding is reported as unclear (pack D31 to D35).

## 2026-11-18 — Hierarchical routing spike harness (Mill Board #1563)

### Added
- `rusty-remind-me routing eval <queries.jsonl> [--run RUN] [--beam 1,2,4,8] [--log FILE]`: measures routed search (descend a tree of cluster centroids, then rank the chosen leaves' members) against flat semantic search over the same per-memory vectors. Reports recall@5/@10, tokens@5/@10, the tokens routed search needs to reach flat recall@10, vectors scored, p50/p95 latency, and the D23 go verdict per beam width.
- Routes by a saved seed run (`topics seed`) with `--run`, or clusters in memory with the seed defaults and saves nothing. `--log` writes one JSON line per routed query per beam (path, scores, leaves, top hits) as router training data.
- `remind_me_core::routing`: the pure tree, descent, ranking and metrics, and `eval_on`, which reads the store under one short handle and embeds the queries with none held.
- Offline only: no store write, schema change or MCP change, and live search is untouched (Nano, 2026-11-18, D29). Write-up: `docs/research/1563-routing-spike.md`.

## 2026-11-18 — Decisions-log export (Mill Board #1565)

### Added
- `rusty-remind-me export --template decisions --project <p> [--include-superseded] [--out <path>]`: renders one project's `memory_type: decision` memories as a markdown table (number, date, decision, rationale, status, superseded by, source) and prints it, or writes it to `--out`. Read-only; nothing flows back from the file.
- Output is byte-identical for the same memories: rows ordered by `valid_from` (else `created_at`), then `created_at`, then id; the header date is the newest `updated_at` among the rows, not the run time. Sensitive and deleted memories never appear; superseded ones only with `--include-superseded`.
- Fields come from existing columns and metadata (pack D19): `metadata.decision_ref` for the number (never generated), `metadata.title` or the content's first line for the title, `outcome` for the status. No schema change, no new dependency.
- MCP: `remind_me_export_memories` (admin group) takes `template: "decisions"` and `project`, returning the log inline or writing it under the export roots; superseded decisions only with `include_deleted`. An unknown template or a missing project is refused rather than falling back to a full export. No new tool (Nano, 2026-11-18, pack D22).

### Changed
- `remind_me_export_memories` refuses malformed arguments (`Export error: invalid arguments: ...`) instead of falling back to a default full export of every memory.
- An explicit `template: null`, or a `project` without a template, is refused rather than run as an unscoped full export.

## 2026-11-16 — Project expert pack and domain pack

### Added
- `docs/handoff/`: the project's expert pack, harvested from the repo docs, the ADRs, remind-me and the Millwright decision log. SPEC.md indexes the docs per subsystem, DECISIONS.md takes decisions that have no ADR (Nano's quoted statements and the expert's defaults), QA.md and OPEN_QUESTIONS.md as usual.
- `docs/handoff/DOMAIN.md`: a digest of at most 60 lines for every session: intent, scope, hard lines, shape, and traps re-checked against current main.
- `docs/handoff/sources/rust-adherence.md`: the Rust adherence audit taken at `9aff941`, copied in as a not-binding source.
- `.claude/agents/rusty-remind-me-expert.md` and a "Project experts" table in CLAUDE.md, so design questions go to the expert before Nano.

## 2026-11-17 — Unblock cargo-deny after the chrono advisories

### Changed
- `deny.toml` ignores RUSTSEC-2026-0543 (chrono unmaintained) and RUSTSEC-2026-0555 (chrono-tz unmaintained), each with its reason. Neither has a safe upgrade or a known defect, and replacing chrono is a migration, not a bump. The owner chose to ignore them on 2026-11-17. Without this, the advisories check fails on `main` and every PR.

## 2026-11-16 — Tell stated facts from inferences (Mill Board #1553)

### Added
- `metadata.basis`: `stated` (someone said it), `inferred` (a model concluded it) or `pattern` (seen across sources), with `metadata.premises` (memory ids, at least 1 for inferred and 2 for pattern). Checked at the boundary on every add, update, decompose (in core, whatever the caller) and reclassify, whatever the memory type; unknown values, missing premises, and premises on a stated memory are refused with the field named. No schema change.
- `remind_me_promote` records `basis` (`pattern` from two or more distinct sources, else `inferred`) and its sources as `premises`. `remind_me_decompose`'s description and fact schema tell writers how to set it.
- docs/design/stated-vs-inferred.md: the values, who sets them, and how they map onto #1442's trust tiers.

### Changed
- `contradictions::preferred` ranks basis first (stated, then unset or pattern, then inferred), before confidence. The contradiction queue's `recommended_keep` follows it.
- The session brief drops any memory that loses a conflict to another in scope, in every section including prompt hits, so it never shows both sides of one claim.
- A new `inferred` triple no longer supersedes a contradicting `stated` one; both stay live. Every other write supersedes as before.

### Tests
- `basis_test`: each basis stored, refusals, a decomposed fact's basis checked, promotion premises, an inference not retiring a statement, a statement still retiring one, stated beating higher confidence. Unit tests for `validate_basis`, the rank order and the brief's conflict filter.

## 2026-11-16 — Search says how it ran (#230, Mill Board #1186)

### Added
- Each search hit carries `search_method`: `keyword`, `semantic` or `hybrid`, from which ranked list found it (set in `rank_rrf` from list membership, not from `vec_score`, which is set for every hit whenever semantic search ran). `None` for a window listing with no query.
- Search responses carry `dormant_excluded`: matches left out for being dormant, from both halves (the keyword side with one extra bounded full-text query at the same depth; the semantic side counted inside the scan). A memory below the caller's own `min_vitality` is not counted. `0` with `include_dormant`.
- Markdown: a badge per hit (`🔤` keyword, `🔮` semantic, `⚡` hybrid) in both details, and a `_Tiers: N keyword, N semantic, N hybrid | N dormant excluded_` footer, also shown when nothing matched. Compact JSON hits gain `search_method`. `semantic_distance` and the verbose rank line stay out of scope.

### Tests
- `search_method_test`: keyword-only search, each method with an embedder, dormant counts from both halves, the caller's floor not counted as dormant. Render tests over real searches: keyword-only and hybrid footers differ, badges agree with the footer, JSON matches markdown, a dormant count with no hits.

## 2026-11-16 — Duplicate warning on every save (Mill Board #1486)

### Added
- `remind_me_add` and `remind_me_decompose` return likely near-duplicates of what they just wrote: `duplicate_candidates` on an add (a markdown warning in that format), and `duplicate_candidates` keyed by fact id on a decompose. Each carries the existing memory's snippet, a score and a reason: `exact` (same text, ignoring case and spacing), `keyword` (word overlap at least 0.6) or `semantic` (cosine at least 0.9). At most 3 per write, from the same project only, never sensitive or raw dialogs.
- The check never blocks or merges. A failure is logged with the memory id and reported as `duplicate_check_error`; the write stands.
- Cost: one full-text query over at most 32 of the new text's words (10 hits), and, when the new memory already has a vector, one nearest-neighbour lookup with that stored vector. Nothing extra is embedded. Decomposed facts are not embedded at write time, so they get the keyword side only.

### Changed
- `vectors::nearest_admitted` holds the vector-in half of `semantic_search_admitted`, so a caller with a stored vector can search without embedding again. `vectors::first_chunk_vector` reads one.

### Tests
- `duplicate_check_test`: exact duplicate, reworded restatement, paraphrase by embedding, unrelated, other project, sensitive, unknown memory, a failed check, and decompose reporting by fact.

## 2026-11-16 — Storage port: promotions, sync state, outbox and imports (ADR-0035, Millwright R2)

### Changed
- Four more storage ports, each implemented by the engine: `db::promotions::PromotionStore` (the promotions table and the promotion reads), `db::sync_state::SyncStateStore` (sync log, flags and send markers), `db::outbox::OutboxStore` (reading, clearing, backfilling and pruning the outbox) and `db::imports::ImportStore` (chat, dbs and mempalace import bookkeeping). `Promotions`, `SyncState`, `Outbox` and `ImportLedger` lock per call and go through them. No behaviour, schema or caller changes.
- The promotion, outbox and import adapters fold their free functions into the `impl`, keeping free only the helpers other adapters share. The sync state adapter takes over the cursor and stamp updates the facade used to write, and reaches flags and sends through the outbox module that holds their tables.
- Sync state was planned for a later PR; it moved forward because the outbox suite marks sends through it.

### Tests
- `promotion_conformance!`, `sync_state_conformance!`, `outbox_conformance!` and `import_conformance!` run on temporary engine tables, seeding through the memory, entity, stats and sync state ports. The promotion reads over the curation corpus move here from the curation facade test. New check: a row the remote has taken goes at a prune.
- Two tests read engine tables directly and stay on the facades: send markers replaced in place, and pruning backdated rows.

## 2026-11-16 — Storage port: archives, entities and curation (ADR-0035, Millwright R2)

### Changed
- Three more storage ports, each implemented by the engine: `db::archives::ArchiveStore` (import archives and their spans), `db::entities::EntityStore` (entities, relations and mention links, plus `linked_ids`, which `Memories::linked_ids` now reaches through it) and `db::curation::CurationStore` (the curation and maintenance reads). `Archives`, `Entities` and `Curation` lock per call and go through them. No behaviour, schema or caller changes.
- The archive and curation adapters fold their free functions into the `impl`. The graph adapter delegates, because the curation, promotion, related and outbox adapters share its functions, as the memories core does.
- `relations_touching` with no ids returns nothing at the port as well as in the facade.

### Tests
- `archive_conformance!`, `entity_conformance!` and `curation_conformance!` run on temporary engine tables, seeding memories and entity links through `MemoryStore` and `EntityStore`. New check: `blob_of` and archive order.
- The outbox entries graph writes queue are checked by running the entity conformance scenario on a store with sync on. The promotion reads over the curation corpus stay a facade test until promotions has its port.

## 2026-11-16 — Storage port: the memories core, part 2 (ADR-0035, Millwright R2)

### Tests
- `db::memories::conformance` and `memory_conformance!` hold the `MemoryStore` behaviour every backend must show: a taken id, a synced overwrite, access inputs, and every v32 column through insert and edit. The engine runs it on temporary tables.
- The reminder, history, feedback and stats suites now seed and tombstone memories through `MemoryStore`, so their macros take only a constructor. The per-backend `add`/`delete` fixtures are gone, as ADR-0035 item 4 said they would be once memories had a port.
- Tests that cross groups (outbox, entity links) or set a column directly stay as `Memories` facade tests. No code outside tests changes.

## 2026-11-16 — `remind_me_server_status` names the live store (#357)

### Changed
- `database_path` is now the engine directory (`memory.engine`), the store actually being served, so it and `database_exists` describe the same thing. It used to name the configured legacy `memory.db`, which on a migrated host is a stale SQLite file.
- New `legacy_db_present` (omitted when false): a legacy `memory.db` still sits beside the engine directory. It is never opened again and can be archived. The MCP status text shows it as a line under the database path.

### Tests
- The on-disk status test expects the engine directory; a new test covers a stale legacy file beside it.

## 2026-11-16 — Storage port: the memories core, part 1 (ADR-0035, Millwright R2)

### Changed
- `db::memories::MemoryStore` is the port for the `memories` table: all 37 reads and writes `Memories` makes through it, implemented by the engine. The engine's memory functions stay free, because the other adapters over the memories core call them too, and the impl delegates to them. `Memories` locks per call and goes through the port. No behaviour, schema or caller changes.
- `Memories::linked_ids` reads the entity link table, so it stays a direct engine read until the entities group has its port. `live_category` is derived from `get_live`.
- `keyword_hits` with no phrases returns nothing at the port as well as in the facade.

### Tests
- No test changes in this part: the existing `Memories` tests exercise the port through the facade. Part 2 turns them into a conformance suite.

## 2026-11-16 — Storage port: history, feedback and stats (ADR-0035, Millwright R2)

### Changed
- Four more storage ports, each implemented by the engine with that group's free functions folded into the `impl`: `db::history::HistoryStore` (revisions plus the tracked memory columns a revert writes back), `db::feedback::FeedbackStore` (the feedback log plus the importance columns), `db::stats::StatsStore` (store-wide counts and the store's size) and `db::stats::SnapshotStore` (the `analytics_snapshots` table). `Revisions`, `Feedback` and `StoreStats` lock per call and go through them. No behaviour, schema or caller changes.
- Limits on the ports are `usize`. `Feedback::review_batch` and `StoreStats::recent` still take an `i64`, and a negative one still returns nothing.

### Tests
- Each group's repository tests become a conformance suite (`history_conformance!`, `feedback_conformance!`, `stats_conformance!`, `snapshot_conformance!`) run on temporary engine tables, given the backend's own fixtures for adding and tombstoning a memory. New checks: `delete_for` keeps other memories' revisions, tombstone cleanup is counted once, `restore` with a `None` project keeps the project and stores tags as given, a zero review limit returns nothing, counts by project leave no-project memories out, and a day with two snapshots finds the first. Each repository has a test covering its facade, including a negative limit.

## 2026-11-16 — Storage port: saved searches and reminders (ADR-0035, Millwright R2)

### Changed
- `db::saved_searches::SavedSearchStore` is the first storage port: the one interface a backend implements for the saved-search tables. The engine implements it (`impl SavedSearchStore for EngineTables`), replacing that group's free functions, and `SavedSearches` locks per call and goes through it. No behaviour, schema or caller changes.
- `db::reminders::ReminderStore` is the second port, implemented by the engine in `db::engine::reminders`. `set_remind_at` and the liveness check move behind it from the memories module's direct calls. `in_window` takes a `usize` limit; `Reminders::in_window` still takes an `i64`, and a negative one still returns nothing.
- `docs/adr/0035-storage-port-one-trait-per-table-group.md`: one port per table group, the engine as an adapter, a shared conformance suite per port, one group per commit (a few per PR), and the store holding a backend as the last step, so the R3 benchmark can run the suite on another store. It records that R2's golden set already exists (`retrieval_eval_test`, 82 queries).

### Tests
- The saved-search repository tests become a conformance suite over `&mut dyn SavedSearchStore` (`saved_search_conformance!`), run on temporary engine tables, plus a new check that every field round-trips. A repository test covers the facade.
- The reminder test becomes `reminder_conformance!`: the delivery-and-rescheduling scenario (plus a zero limit) and a liveness check, given the backend's own fixtures for adding and deleting a memory. A repository test covers the facade, including a negative limit.

## 2026-11-15 — The default tool profile is `core`; admin tools move to the CLI (ADR-0030 step 2)

### Changed
- A client that sets no `REMIND_ME_TOOL_PROFILE` now sees the `core` group (11 tools: search, brief, get, add, update, delete, auto_capture, resolve, entity, digest, server_status), not all 46. **To get the old surface back, set `REMIND_ME_TOOL_PROFILE=full`** (or a list such as `core,pipeline,wiki`). A blank value is the default; a misspelt one still falls back to `full`.
- Clients lose by default: the `pipeline` group (queue, decompose, annotate, normalize_apply, reclassify, promote, consolidate, feedback, entity_upsert, entity_traverse, persona, provenance, skeleton_read, skeleton_write, revert, project), `wiki` (wiki_read/write/delete/compile), `import` (import, undo_import, capture_transcript), `admin`, and `extras` (reminders, saved_searches, session_timeline). The old merged tool names stay callable until 0.6.0, but only where their replacement's group is on.
- `rusty-remind-me admin <verb> [JSON-ARGS]` runs backup, reindex, archive-prune, export-memories, revoke-clients and api-key with every tool visible, whatever profile is set, and exits non-zero when the tool reports an error.
- `remind_me_self_update` is no longer an MCP tool in any profile. Use `rusty-remind-me admin self-update [--force]`.

### Tests
- `tool_profiles_test`: the default is `core`, blank is the default, `full` stays selectable, `self_update` is in no group. `admin_cli_test`: each admin verb runs against a temp store under `REMIND_ME_TOOL_PROFILE=core`, verbs take JSON arguments, a tool error exits non-zero, unknown verbs and bad JSON print usage. The MCP registration test asserts `self_update` is not listed.

## 2026-11-15 — Consolidation evidence count is the system's own (#354)

### Fixed
- A merge no longer overwrites a client's `metadata.evidence`. The count now lives under the reserved key `remind_me:evidence`, which the system owns: `remind_me_add` drops it from client metadata and `remind_me_update` keeps the stored value whatever a client sends. A canonical merged before this fix keeps its old `evidence` count until its next merge moves it to the new key; the old key is never written again.
- The evidence boost on `base_weight` no longer compounds after a `remind_me_update` replaces metadata, because an update can no longer reset the count.
- The evidence sum saturates instead of overflowing.
- Each merge's writes run in one transaction, so a merge that fails part way leaves nothing behind and its retry counts the evidence once.
- A decision resolved as `reverted` or `abandoned` adds no evidence to a merge, the same rule promotions use.
- The multi-node "lossy across nodes" case in #354 no longer applies: ADR-0032 removed multi-node sync.

### Tests
- `consolidation` unit tests: the owned key wins over the legacy one, `keep_evidence` drops a client count and keeps the stored one, the sum saturates at `u64::MAX`, discredited decisions count zero, and an injected failure between the weight write and `set_merged` rolls back so the retry counts once (fails without the transaction).
- `consolidate_test`: a client's own `evidence` entry survives a merge, the issue's update-then-merge repro now gives f(3) instead of compounding, a client cannot seed or forge the count, and a reverted decision is merged without adding evidence.

## 2026-11-15 — `MemoryListInput::default()` lists 20 rows; `limit: 0` is an error (#223)

### Fixed
- `MemoryListInput::default()` now has `limit: 20`, the same as an omitted `limit` over MCP. The derived `Default` gave 0, which `list_memories` clamped to 1, so a Rust caller using `..Default::default()` silently got one row.
- `ExportInput::default()` now includes the entity graph, as an omitted `include_graph` already did; the derived `Default` left it out.

### Changed
- `list_memories` refuses `limit: 0` with "limit must be between 1 and 100" instead of returning one row. `remind_me_list` reports it as an error and `GET /api/memories?limit=0` answers 400. A limit above 100 is still clamped. The CLI already refused 0.

### Tests
- `list_default_test`: both defaults match the wire defaults, a default list returns every seeded row, an explicit 0 is refused, and over-100 still clamps. Four of the five fail on the previous code. `list_limit_test` (MCP) and `memories_test` (HTTP) cover the error at each boundary.

## 2026-11-15 — Memories imported from DBS link to their source artifact (#762)

### Added
- Each memory `dbs-import` writes now carries `metadata.source_artifact`: `store` (`dbs:<source>`), `id` (the item's id at that source) and `hash` (DBS's content hash for the imported version). This is the provenance contract from the #762 audit (`docs/design/dbs-modularity-audit.md`). Distilled memories will use the same key to point at clipped pages and verbatim dialogs once the artifact store exists. The existing `dbs_*` metadata keys are unchanged. Memories imported before this change are not rewritten.
- `remind_me_core::source_artifact::SourceArtifact` reads and writes the link.

### Tests
- `source_artifact` unit tests: round trip through metadata, and a missing or malformed link reads as none. `dbs_import_test` checks that an imported item carries its link.

## 2026-11-15 — Digest doc comments stop promising sync state

### Docs
- `DigestData` (`remind_me_core::models`) and `api_digest` (`remind_me_api::routes`) doc comments said the digest carries sync state and optional reminder sections. It carries recent memories, vitality, reminders and decisions due for review. Comments only; no behaviour change.

## 2026-11-15 — Tests for the openai embedder's resolution and cache key (#352)

### Tests
- `openai_resolve_test` (new): with `REMIND_ME_EMBEDDING_BACKEND=openai`, a set model resolves to an `openai` identity with that model and dimension; an unset, empty or blank model resolves to nothing, and `configured_embedder`, `embedding_status` and `server_status` each name `REMIND_ME_OPENAI_EMBED_MODEL` without blaming the daemon or ONNX; a dead port and an unparseable URL resolve but are not available, and the status says the backend is not answering.
- `embedder_availability_cache_test`: changing any of the eight variables the availability cache is keyed on makes the next call probe again, and an unchanged configuration is served from the cache. Dropping `REMIND_ME_ONNX_TOKENIZER_PATH` from the key fails the test.

### Docs
- README: the feature list names the OpenAI-compatible backend alongside Ollama and ONNX. The embedder table already had its row.

## 2026-11-15 — Docs catch up with the hub removal; the openai backend gets its ADR (#209)

### Docs
- `CONTRIBUTING.md`: check, test and clippy commands use `--workspace` instead of six `-p` flags that still named the removed `remind_me_hub`, which made each command fail; the workspace is five crates.
- `README.md`: the five crates share one version (was six); the daemon's background loops list the outbox prune instead of sync; `/api/digest` returns decisions due for review, not sync state.
- `docs/parity-loop-decisions.md` and `docs/CUTOVER.md`: marked historical for their sync, peer and hub entries (ADR-0032).
- `docs/adr/0034-openai-compatible-embeddings-backend.md`: records the `openai` embedding backend shipped in #346: no new dependency, local `http://` only with no API key, `EmbedRole` through the shared model-family prefixes. Closes #209.

## 2026-11-12 — Decisions and preferences never go dormant (Millwright R1)

### Changed
- Default search no longer hides decisions and preferences once they decay below the dormancy floor. A memory counts as one when its `memory_type` or `category` is `decision` or `preference`. They still decay for ranking, so a fresh fact can outrank an old decision, but age alone never drops one from the results. A decision resolved as `reverted` or `abandoned` ages out as before.
- An explicit `min_vitality` still applies to every memory, decisions included; `include_dormant: true` is unchanged.

### Tests
- `search_dormancy_test`: five-year-old decisions (by `memory_type`) and preferences (by `memory_type` and by `category`) stay in default search through the keyword and semantic halves while a fact of the same age drops out; a reverted decision ages out; `min_vitality` still filters a decision. The three exemption tests fail without the change.

## 2026-11-06 — Run the local-model wiki compile from the dashboard

### Added
- The Compile the Wiki dialog has a "Run with local model" control: choose 1 to 20 batches and the server's configured model (`REMIND_ME_WIKI_LLM_URL`, `_MODEL`) writes the pages and marks each batch, as `wiki-compile --auto` does. The dialog shows the run while it goes and what it compiled when it ends, then reloads the brief and the page list. Closing the dialog does not stop a run.
- `POST /api/wiki/compile/auto` (`{"max_batches": 1..20}`, default 1) starts a run on its own thread and answers 202 at once, or 409 while one runs. `GET` on the same path reports the current or last run: `running`, `max_batches`, `started_ms`, `finished_ms`, and its `report` or `error`. A run that panics is reported as an error rather than left running.

### Tests
- `wiki_auto_compile_test`: a start answers at once, refuses a second, lets other routes answer meanwhile and reports when done; a run that cannot start reports why and frees the slot; a panicking run does not stay running; `max_batches` bounds; the key and method checks. `dashboard_test`: the page starts runs on a real route.

## 2026-11-06 — Stricter guards on automatic wiki rewrites

### Changed
- An automatic compile refuses a rewrite that keeps less than 95% of a page (was 60%), or that drops one of its headings or `backticked` details (citations, paths, ports, commands), as well as one of its `[[links]]`. `--allow-shrink` / `allow_shrink` still waives these. The first live run on 2026-11-06 kept 90% of a page and lost three facts, which these rules catch.
- A refused draft goes back to the model once, with the reason, before the run stops. The prompt also tells the model to add to a page rather than condense it.

### Tests
- `wiki_compile`: heading and backticked-detail checks, the 95% boundary, and how spans and headings are read. `wiki_compile_test`: a refused draft is retried with its reason and then saved; a citation a later chunk drops is now refused at draft time. `wiki_llm`: the retry's reason reaches the prompt.

## 2026-11-06 — The dashboard's wiki view follows the store (card #761)

### Fixed
- The Compile the Wiki dialog no longer keeps showing a batch that was marked integrated elsewhere (a Claude session, another tab). It reloads the pending brief when the tab regains focus and has a Refresh button. After a mark it shows the next pending brief. A mark the server declines now says "already integrated elsewhere" instead of "Nothing pending". The brief names the watermark it starts from.
- The wiki page list and the "not yet compiled" count reload when the tab regains focus, so pages written from a Claude session appear without a page reload.

### Tests
- `dashboard_test`: the served page carries the focus reload, the Refresh button, the brief's starting watermark and the declined-mark message.

## 2026-11-05 — The wiki can compile itself with a local model (card #747)

### Added
- `rusty-remind-me wiki-compile --auto [--max-batches N] [--allow-shrink]`, and `remind_me_wiki_compile` with `auto=true` have a local model write the wiki pages for pending memories and mark each batch integrated once all its pages are saved. Off until `REMIND_ME_WIKI_LLM_URL` and `REMIND_ME_WIKI_LLM_MODEL` name an OpenAI-compatible server; `REMIND_ME_WIKI_LLM_TIMEOUT_SECS`, `REMIND_ME_WIKI_LLM_MAX_TOKENS` and `REMIND_ME_WIKI_MATCH` tune it. The configured embedder routes each memory to the page it belongs to. A rewrite that shrinks a page below 60% or drops a `[[link]]`, a renamed page, or a memory no saved page cites stops the run and leaves the batch pending. One run at a time per wiki. The database lock is not held while the model writes, so other tools keep working; a page edited meanwhile stops the batch. A model server that trickles its reply or reads the request slowly cannot outlast `REMIND_ME_WIKI_LLM_TIMEOUT_SECS`, which is now a deadline for the whole call, name resolution, connect and upload included. One run at a time per wiki directory, however the path is spelled. ADR-0033.

### Changed
- `Wiki::pending_batch` returns the batch a brief would show, with its `through`, for callers that write the pages themselves.

### Tests
- `wiki_compile_test`: pages written and marked with and without an embedder; a model error, a shrinking rewrite and a missing citation each leave the batch pending and the lock free; a new page that names an existing one is guarded as a rewrite; a second run on the same wiki stops before the model is called; a citation a later chunk drops keeps the batch pending; another caller writes to the store while the model runs; a page edited meanwhile stops the batch. `wiki_llm`: settings, reply parsing (including a page about `</think>`), a loopback round trip and a trickling server stopped by the deadline. `embedder`: a slow-reading server stopped by the deadline during upload, and a stalled resolver stopped by it before connecting. `wiki_compile`: a citation removed after the pages were written stops the marking. `wiki_compile`: symlinked, `..` and not-yet-created spellings of one root exclude each other. CLI argument parsing.

## 2026-11-05 — Multi-node sync and the hub are removed, phase 1 (card #746)

### Removed
- The hub: the `remind_me_hub` crate with its `rusty-remind-me-hub` and `rusty-remind-me-hub-copy` binaries, its setup scripts and deployments, its CI jobs and its release assets. Releases ship `rusty-remind-me` alone, and `remind_me_self_update` rebuilds only that.
- The sync transport in `remind_me_core`: push, pull, peer discovery, the peer server, the background sync worker, reconcile, sync status and repair, and the peer feed (`db::sync_feed`). The `sidecars` module went with the worker that supervised it (the hub tunnel and the UI sidecar).
- MCP tools `remind_me_sync_status` and `remind_me_sync_repair`, and the aliases `remind_me_sync_reconcile` and `remind_me_sync_reconcile_peer`. The admin group lists seven tools.
- The `sync` and `sync_peer` entries in `remind_me_server_status`, the digest's sync section (`DigestData.sync`), `sync_enabled` and `hub` in `GET /api/versions`, the hub version in the dashboard header, and the `remind_me_sync_outbox_pending` metric.
- `configure --hub-url`, `--peer-port`, `--sync-interval`; those flags and `--secret` now fail saying sync is gone. `--node-id` stays and writes only `REMIND_ME_NODE_ID`. `REMIND_ME_HUB_URL`, `REMIND_ME_SYNC_SECRET`, `REMIND_ME_SYNC_INTERVAL`, `REMIND_ME_PEER_BIND`, `REMIND_ME_PEER_PORT`, `REMIND_ME_STATIC_PEERS`, `REMIND_ME_TAILSCALE_SOCKET`, `REMIND_ME_TUNNEL`, `REMIND_ME_SIDECAR_UI` and `REMIND_ME_MCP_UI_PORT` are no longer read.

### Changed
- Nothing turns sync on any more. A store that synced keeps its bookkeeping, so its data does not change: its writes still queue outbox rows (pruned by the retention window) and its deletes still leave tombstones, until `REMIND_ME_SYNC_DISABLE=1` turns that off and empties the outbox. A fresh store, or one already off, is set off at open. Retiring the outbox and the rest of the sync storage is phase 2. See ADR-0032.

### Tests
- `sync_gate_test`: a store that synced keeps syncing across opens, `REMIND_ME_SYNC_DISABLE` turns it off for good, and the old hub settings never turn a store syncing. Outbox, tombstone and undo-import tests mark their store syncing through `testing::mark_store_syncing` instead of the removed settings. Tests of the removed transport went with it.

## 2026-11-05 — A refused daemon client's final error names the setting, not only the lock (card #755)

### Fixed
- A client whose settings differed from the store daemon's printed one "not using the store daemon: ..." line, then failed to open the store itself because the daemon held the engine lock. The error that ended the run named only the lock, so in a journal the root cause sat a line above and was easy to miss (seen on the remindme host while diagnosing #742). That final error now ends with why this process opened the store itself, naming the differing setting. Nothing else about the fallback changes.

### Changed
- `daemon::Fallback` carries the reason a client is not using the daemon and opens the store with it: `mcp_proxy` returns it as its error, and `serve_api_via_daemon` returns it when it did not relay.

### Tests
- `daemon_cli_test`: the last line of a mismatched client's stderr names the differing setting. Failed on the base.

## 2026-11-05 — The wiki compile no longer marks cut-off sources as integrated (card #743)

### Fixed
- `remind_me_wiki_compile` cut every source in its brief to 2,000 characters, but `mark_integrated=true` moved the watermark past those sources as if their whole text had been used. The rest of a long source never reached a later brief and dropped out of the wiki. No source is cut now. A brief carries up to 40,000 characters of source text and ends before the first source that would go past that; that source heads the next brief. A single source longer than the whole budget comes through alone, uncut. Marking a batch integrated cuts at the same place, so the watermark never passes a source the brief left out. The brief says how many sources are waiting for the next one.
- The compile watermark now records the last integrated memory's id as well as its `created_at`, as the JSON array `["<created_at>","<id>"]`, so a timestamp containing a space still decodes. Memories that share a timestamp, as every chunk of one import does, can be split across briefs without the watermark passing the ones left out. A watermark stored before this change holds the timestamp alone and still covers every memory at that instant.
- A brief now returns `through`, its last source in the same format, and `mark_integrated` accepts it (MCP argument and `POST /api/wiki/compile` field), and the dashboard's Mark integrated button sends it. Marking with it advances the watermark to exactly that source, so an edit or delete between the brief and the mark cannot integrate a source the brief never showed. Without `through` marking recomputes the batch as before. A `through` that is malformed, not a string, or past every boundary a brief has issued (kept as `last_compile_issued`) is refused without changing anything (400 over HTTP, an error result over MCP); one already passed is a no-op; one whose source was deleted since is still accepted.

### Tests
- `wiki_fs_test`: a source longer than the budget is surfaced whole and then marked; a source that does not fit ends the batch, is not passed by the watermark, and heads the next brief whole. Both failed on the base.
- `wiki_fs_test`: a source deferred at the same `created_at` as the batch is surfaced in the next brief and counted as pending (failed before the id was added); a timestamp-only watermark still covers its whole instant; an edit between brief and mark cannot integrate an unseen source when marking through the brief's boundary; a boundary already passed is a no-op; a malformed one is refused. `wiki_write_test`: marking through a brief's boundary leaves a later memory pending; a non-string or id-less `through` is 400.

## 2026-11-05 — A dashboard unit's API key no longer has to match the store daemon's (card #742)

### Fixed
- `REMIND_ME_API_KEY` counted in the settings a client must share with the store daemon. A dashboard unit with a key the daemon lacked was refused, fell back to opening the store itself, hit the engine lock and exited, so under `Restart=on-failure` it crash-looped (seen on the remindme host on 2026-11-05). The key is still sent with the settings, but it no longer counts as a difference. The daemon now checks each dashboard connection against the key of the unit that relayed it instead of its own. A unit with a key is never served open by a daemon without one, and a unit without a key is not locked out by the daemon's. MCP and CLI clients never use the key, so they no longer fall back over it either.

### Changed
- `ApiServer` keeps the key as a SHA-256 digest, the same form the daemon's settings carry, and compares the presented bearer token's digest in constant time. `ApiServer::serve_one_for` serves one request under a given key digest. `Service::http` receives the client's settings.

### Tests
- `daemon::settings`: the API key is carried but never a difference, and an empty key reads as none. `auth_test`: a daemon connection is held to the dashboard unit's key (a missing or wrong key gives 401, the right key is read-write), and a unit without a key keeps its own posture under a daemon that has one. The settings test failed on the base.

## 2026-11-04 — The v31 memories upgrade no longer loses logged rows on a failure

### Fixed
- Opening a store whose `memories` table predates schema v32 rewrote it under the current layout, but removed the table's insert log before the rewritten blob was on disk. A crash or write error in between lost memories that only the log held, lost newer logged versions, and brought back memories a logged tombstone had deleted. The upgrade now reads everything first, publishes the new blob durably (temp file, `fsync`, rename), and only then removes the old log. The next open resumes from any intermediate state, including a published `@2` blob beside a `@1` log. Raised in review of #367, which fixes the same pattern in its own v33 upgrade.

### Changed
- The crash-safe upgrade lives in `db::engine::legacy_upgrade`, generic over the legacy and current record types, so the next layout change reuses it. The v33 `revisions_v1` upgrade from #367 now uses it too, in place of its own copy.

### Tests
- `memories_v31`: a failed publication leaves the v31 blob and log intact and a retry upgrades them; an upgrade stopped after publication resumes from the mixed layout; a torn temp blob is ignored; a row deleted and logged again survives. Each case checks a log-only row, a newer logged version and a logged tombstone. The failed-publication case fails on the base: the log-only row is lost and the deleted row returns.

## 2026-11-04 — Schema v33: a project edit can be reverted (card #702)

### Fixed
- Since #359, `remind_me_update` can set a memory's `project`, but the edit made no revision, so `remind_me_revert` could not undo it. That included the 52-memory backfill for #592. A revision now records the project the edit replaced. A project-only edit makes one revision, and setting the same project again makes none. A revert restores the project, clearing it when the revision held none, so a revert is the one way back to no project. The revert goes through the synced edit path, so peers get the restored project.

### Changed
- The engine's `memory_revisions` table moved to the `@2` layout (`RevisionRecord` gains `project`). A `@1` table is read under its own layout and rewritten at the next open, including its insert log. The upgrade publishes the `@2` blob durably (temp file, `fsync`, rename) before it removes the `@1` log, so a crash or error at any point leaves the legacy rows recoverable and the next open resumes, including from a published `@2` blob beside a `@1` log. Its revisions read the project as unknown, and reverting to one leaves the memory's project alone, as reverting an old revision does for `sensitive`. Revisions copied from a legacy SQLite file are unknown too. `SCHEMA_VERSION`, the stamp for the legacy SQLite schema, stays 32 because that schema did not change.
- `remind_me_history` JSON carries `project` for a revision that recorded one (`null` for none) and omits it when unknown. The Markdown is unchanged.

### Upgrade
- **One-way:** after this build opens a store, an older build refuses it, because it can't read the `@2` revisions table. To roll back the binary, restore the store backup taken before the upgrade.

### Tests
- `revert_project_test`: reverting a project edit restores no project, and an earlier project; a project-only edit makes exactly one revision, and repeating it makes none; an edit that omits the project leaves it, and reverting that edit keeps it; reverting a project edit queues exactly one outbox `update`, whose payload carries the restored project. All but the omitted-project guard failed on the base.
- `revisions_v1`: a `@1` table, with one row in the blob and one in the insert log, opens with both rows and the project unknown, and is rewritten so the next open needs no upgrade. A table under neither layout names both failures. A failed publication leaves the `@1` blob and log intact and a retry upgrades them; an upgrade stopped after publication resumes from the mixed layout; a torn temp blob is ignored. Each keeps a log-only revision and honours a logged tombstone. The failed-publication case lost the log-only revision on the first version of this change.

## 2026-11-03 — Redaction: fewer false positives, no half-hidden cards, linear scan (#353)

### Fixed
- `sk-` followed by a slug or branch name (`sk-learn-compatible-…`, `sk-1234-fix-…`) was redacted as an LLM API key. A key now needs upper case, lower case and a digit in the part after `sk-`, as a random key has.
- Digits after a decimal point (`0.5555555555554444`) were redacted as a card. A digit run that touches a decimal point (a `.` with a digit on each side) is no longer a card; a card at the end of a sentence still is.
- A card behind digits that happen to pass Luhn (`4000 0000 0000 4111 1111 1111 1111`) was redacted only up to the first valid window, leaving `1111 1111 1111` of the real card visible. Every valid window is redacted now, and overlapping ones merge, so the whole run goes.
- Diners cards written `4-6-4` (14 digits, prefix 36, 38 or 300–305) were documented but could never match. They now do.
- The session archive scrub (`boundary::scrub_jsonl`) redacted JSON strings only, so a card stored as a JSON number survived. A number that redacts is replaced by the redacted string.
- Repeated anchors (`sk-sk-sk-…`, `glpat-…`, `-AIza…`, `eyJ…`) made the scan quadratic on the write path: 200 KB of `sk-` took about 3 s. An anchor whose whole prefix lies inside a run already scanned is skipped, and the Google key run is capped, so each scan is linear. An anchor whose prefix crosses the end of the earlier run (`ghp_ghp_<token>`) is still scanned.

### Not changed
- A space-separated list of four four-digit numbers that happens to pass a network prefix and Luhn (`PRs 4012 4013 4015 4028`) is still redacted. Written that way it can't be told apart from a card, and over-redacting is the safe side.

### Tests
- `redact`: slugs and branch names after `sk-`; decimals, plus a card before a full stop; the Luhn-valid prefix case; three Diners cards; 200 KB of each of seven anchors (including `ghp_` and `sk_live_`) within 500 ms; a token nested in an invalid outer prefix (`ghp_ghp_…`, `npm_npm_…`, `sk_live_sk_live_…`, `whsec_whsec_…`) and a valid token followed by such a pair lose their whole bodies. `boundary`: a card as a JSON number is scrubbed. All six failed on the base. The existing nested-prefix test's `sk-` bodies now carry `X9`, since an all-`a` run is no longer a key.

## 2026-11-03 — An embedding with a non-numeric element is refused, and a NaN vector cannot break search (#352)

### Fixed
- An `/api/embed` or `/v1/embeddings` reply whose embedding held `null`, a string, a boolean or a number too large for `f32` was accepted, with the element stored as `0.0` or infinity. Such a reply is now an error naming the element, and nothing is stored. Normalisation sums in `f64`, so a large but finite vector no longer normalises to all zeros.
- Semantic search skips a stored vector whose similarity is NaN or infinite, which one stored before this fix can have, and ranks with a total order. Before, the NaN row was returned as a match, and enough of them could break the sort's ordering.

### Corrected
- The 2026-10-29 entry says Ollama requests are unchanged. That release also added the `qwen3-embed` query instruction, which applies on every backend, so Ollama Qwen3 queries changed too. Existing Ollama Qwen3 vectors are passages, which carry no prefix, so they need no reindex.

### Tests
- `openai_embedder_test`: `null`, `"0.1"`, `1e39` and `true` elements are each an error naming element 1; a `1e400` element is an error; a `[1.5e38, 2e38]` vector normalises to `[0.6, 0.8]` (all three failed on the base). `ollama_embedder_test`: a `null` element is an error. `vectors_test`: 20 NaN vectors among 20 finite ones are left out and the finite ones come back best first (failed on the base).

## 2026-11-03 — Capture keeps posted messages in full (card #706)

### Fixed
- A transcript capture kept only a 200-character preview of every tool call, so a claude.ai thread, which replies through `mcp__hearthbot__post_message`, was saved with its replies cut mid-sentence, and its summary said "Last reply: (none)". The text a message tool posts is now kept in full in the dialog, and the last posted message is the summary's "Last reply" when nothing plainly said comes after it, in the same message or a later one. A message's text and tool lines keep the order they were written in the dialog. Other tools keep their preview. A session captured before this is fixed on its next recapture.

### Added
- `REMIND_ME_MESSAGE_TOOLS`: the message tools, as comma-separated `tool=argument` pairs. Unset means `mcp__hearthbot__post_message=text`; blank means none; a malformed value is reported and the default used.

### Tests
- `transcript`: a posted message is kept in full and is the last reply while another tool in the same message keeps its preview; a tool left out of the setting keeps its preview; the setting's defaults, blank value, whitespace and malformed pairs. Within one message the reply is whichever of text and posted messages comes last, and the dialog lists text and tool lines in the order they were written (`ChatMessage::text_blocks`, `ToolUseSummary::block`): text then post, post then text, and interleaved posts and text.

## 2026-11-03 — A blank Ollama model or a malformed dimension no longer clears stored vectors (#362)

### Fixed
- `REMIND_ME_OLLAMA_EMBED_MODEL` set but blank became model `""`, and a `REMIND_ME_EMBEDDING_DIM` that did not parse fell back to the default dimension (`"0"` parsed to 0). Either read as a model change on the next open and cleared every stored vector. Both now make the embedder unusable, as #351 did for `openai` and `onnx`: the open keeps the vectors, semantic search stays off, and both status surfaces name the variable. Unset still means the default model and dimension. A set dimension must be a positive integer with no surrounding spaces, so `" 384"` is refused rather than trimmed. A set-but-empty `REMIND_ME_EMBEDDING_DIM=` (for example from compose substitution of an unset host variable) used to mean 384 and now turns semantic search off with the reason in status; unset it to get the default. A non-Unicode Ollama model or dimension is refused rather than read as unset (not covered by a test).

### Tests
- `open_reconcile_test`: reopening `ollama` with the model empty or blank, and with the dimension `"38 4"`, `"1024x"`, `"0"`, `""` or `" 4"` (and `"abc"` on `openai`), keeps the stored vector and names the variable in status (on the base the first of each went from 1 vector to 0); a guard that `ollama` with model and dimension unset keeps a vector stored under the defaults and reports `Active`, which goes red on a mutant that refuses an unset model.

## 2026-11-03 — A missing embedder setting no longer clears stored vectors (#351)

### Fixed
- Choosing `REMIND_ME_EMBEDDING_BACKEND=openai` with `REMIND_ME_OPENAI_EMBED_MODEL` unset or blank, or `onnx` with `REMIND_ME_ONNX_MODEL_PATH` unset or blank, made every open read the blank identity as a model change and clear every stored vector, with no model left to re-embed them. Such an embedder, and `onnx` with `REMIND_ME_ONNX_TOKENIZER_PATH` unset or blank (which never cleared, since the tokenizer is not in the identity), is now unusable rather than resolved: the open skips the model check and keeps the vectors, semantic search stays off, and `remind_me_server_status` (both its config-only report and the live check, which no longer probes) names the missing setting instead of reporting `Active` or a failed probe. A whitespace-only model, which no server routes on, is now refused like an empty one. A change to a different non-blank model still clears, as ADR-0002 intends.

### Changed
- `embedder::configured_embedder` returns `Off`, `Unusable { reason }` or `Ready(embedder)`; `resolve_embedder` returns the embedder only when it is ready.

### Tests
- `open_reconcile_test`: reopening `openai` with the model unset, empty or blank keeps the stored vector and both status surfaces name `REMIND_ME_OPENAI_EMBED_MODEL` (on the base the vector count went from 1 to 0); the same for `onnx` with each path unset in turn (on the base the model-path case lost its vector and the tokenizer case reported `Active`); and a guard that a change from model `m` to `m2` still clears, which goes red on a mutant that refuses every `openai` configuration.

## 2026-11-02 — 0.4.2: version bump

### Changed
- All workspace crates and the plugin manifest are now 0.4.2, so a build that includes #358 and #359 (explicit `project` on add, capture and update) can be told apart from 0.4.1. The code is otherwise unchanged.

## 2026-11-02 — Set a memory's project on update (#592)

### Added
- `remind_me_update` takes an optional `project`, validated as on `remind_me_add` (trimmed, one line, at most 200 bytes). It sets the `project` column through the normal edit path, so the change is queued for sync like any other edit. Omitted or blank leaves the project alone; it cannot be cleared to null. MCP only; the HTTP PATCH route is unchanged. Lets memories written before #592 (with no project) be filed under one.

### Tests
- `context_test`: an update sets the project, keeps it when omitted, replaces a detected one, and refuses a multi-line or over-long value without writing. `outbox_test`: a project edit enqueues one `update` row carrying the project. `forwarded_context_test`: a connector-forwarded `remind_me_update` sets it.

## 2026-11-02 — Explicit project, connector context, project_status filter (#592)

### Added
- `remind_me_add` and `remind_me_auto_capture` take an optional `project`. It replaces the project detected from the writer's directory (and, for a capture, a hook's); the rest of the context is still detected. Trimmed; blank is unset; a value over 200 bytes or spanning lines is refused. A capture's decomposed facts inherit it from the capture.
- `remind_me_search` and `remind_me_list` take an optional `project_status` (`active`, `dormant`, `abandoned`): only memories whose `project` names a registered project (`remind_me_project`, by name or alias, case-insensitive) with that status. A read-only join against the registry, read once per query; nothing is written.

### Changed
- A call forwarded by the remote connector (one carrying the `rusty-remind-me/caller` meta, local or proxied to the daemon) is stamped with no project, cwd, git remote, branch, sha or session id. Before, the server's own directory was used: `/` on the deployed connector, so the fields were null by accident, and a server started in a checkout would have stamped its own repository on every connector write. Local and daemon clients are unchanged.

### Tests
- `context_test`: explicit project wins and is validated, stamps both capture halves, a forwarded call leaves every context column null but keeps an explicit project, `project_status` narrows list and search (with aliases, combined with branch), deserialises from flat arguments and fails closed when never resolved. `forwarded_context_test` drives the same through `handle_request` with and without the caller meta.

## 2026-10-31 — Find duplicate entities (report only)

### Added
- Likely duplicate entities are listed for a person to confirm: `rusty_mux`, `rusty-mux` and `Rusty Mux` are three entities, because an entity id folds only case and whitespace. A pair is reported as `same_key` when some name or alias of each matches once case and `-`, `_`, `.`, `/` and whitespace are ignored, or as `similar` when the names are one edit apart (keys of 5 to 8 characters) or two (9 or more), never for shorter names, and at least two live memories mention both. Each candidate carries its shared-memory count and `kind_mismatch` (both kinds set and different).
- Nothing is merged, and entity ids do not change: they are the sync key. Adding one name as an alias of the other marks a pair reviewed and hides it. A real, sync-safe merge is a separate card.
- `remind_me_entity`, `GET /api/entity` and the `remind_me_entity_upsert` answer carry `possible_duplicates` (omitted when empty). New CLI subcommand `rusty-remind-me entity-duplicates [--json]`, with a matching daemon op, lists every pair, same-key first. The text report escapes control characters in names (`\n`, `\r`, `\u{1b}`), so a stored name prints as data on one line, never as a terminal instruction; `--json` and stored names are unchanged.
- `edit_distance` moved from `context_brief` to a shared `text` module; it now has two callers.

### Tests
- `entity_duplicates` unit tests cover the match key, the three spellings, alias keys, same-key over similar, the two-shared-memory rule, distant and short names (`rusty_mill`/`rusty_mux`, `ui`/`uix`, `q3`/`q4`), empty keys, reviewed pairs, kind mismatch and that shared counts are asked only for name matches. `entity_duplicates_test` checks that deleted and superseded memories do not count, the profile field and the daemon op against a real store; `entity_duplicates_cli_test` runs the binary; the MCP test covers the upsert and lookup answers.

## 2026-10-31 — Date phrases in the search text (off by default)

### Added
- `REMIND_ME_DATE_PHRASES=on` makes `remind_me_search` read a relative date phrase in the query when no `since`/`until` is given: "deploy decisions last week" searches last week for "deploy decisions" instead of matching the words "last" and "week". Only relative forms count (`yesterday`, `this|last week|month|quarter|year`, `past 3 days`, `last 24 hours`, `since monday`); month names, quarters and ISO dates in a query are usually its subject and are left alone, as is a phrase followed by "of" or a year ("the last week of September", "since March 2025"), which the relative part alone would get wrong. A count in the query must be plain digits: `past -3 days`, `past .5 days`, `past 3.5 days` and `past +3 days` infer nothing rather than a three- or five-day window. The explicit `since`/`until` parser is unchanged and still accepts `past +3 days`. The phrase and the filler words leading into it ("in the past week") leave the query; a query left with only fillers ("what happened yesterday") lists the window newest first. Phrases use `REMIND_ME_TZ`'s calendar.
- The response's `inferred_window` (`phrase`, `since`, `until`, `zone`) reports what was applied, in both JSON shapes; Markdown opens with a line naming the window and saying how to override it. Additive and the same for every client.
- Inference runs only in `search_with_expansions`, the search tool's path. Saved searches, the brief, export, the daemon's `Op::Search` and the CLI call the ranker directly and search their text as written.

### Tests
- `date_inference` covers stripping, fillers, rolling and calendar phrases, an explicit window or no phrase changing nothing, the time field kept, and a bad zone failing only a query that has a phrase. `search_date_inference_test` (its own binary, as it writes the env) runs `search_with_expansions` with the flag on and off, an explicit window winning, the ranker under saved searches and the brief never inferring, and a non-UTC calendar.
- The retrieval eval gains `keyword+dates` and `hashed+dates` modes that run every query through the same inference step, 16 rows and 8 `dated` queries whose distractor shares the topic outside the window, and rows that sit inside a calendar window by name (`during: "last week"`) so a calendar phrase finds the same rows on any weekday. The `+dates` modes' `must_not` and entity checks are gated; their scores are printed with each kind's lift over the plain mode, not gated, because which age-based rows fall inside "this week" changes through the week. `baseline.json` moves for the plain modes because of the new rows and queries. Measured under `auto`: `dated` MRR +0.146 keyword-only, -0.062 with the hashed embedder, whose meaningless similarity and the recency list outrank keyword hits inside a narrow window. The flag stays off.
- `REMIND_ME_EVAL_LIVE=1` now runs the configured embedder as `live` and `live+dates` and prints that pair's lift, so the default-on decision can be measured on a real model; still printed only. `the_live_run_measures_both_date_arms` checks both arms are wired using the hashed embedder.
- Must-not-infer regressions for signed and fractional counts in `find_relative` and `date_inference`, and regressions that explicit `since: "past +3 days"` still resolves in `date_phrase::parse` and `TimeWindow::resolve`.

## 2026-10-31 — Date phrases in `since` and `until`

### Added
- Search's `since`/`until` and the brief's `since` accept plain-English dates as well as RFC 3339 and ages: `yesterday`, `last week`, `past 3 days`, `since monday`, `in march`, `Q3 2026`, `2026-10`, `2026-01 to 2026-03` and similar. One pure parser, `remind_me_core::date_phrase`, serves both, so the two `since` parsers can no longer drift apart. A `since` phrase naming a whole period (`last week`) also ends the window at that period's end unless `until` is given; `until` takes a period's end and refuses a rolling phrase with a message saying to pass it as `since`. The brief takes a phrase's start and keeps its 365-day cap.
- `REMIND_ME_TZ` names the IANA zone (`Australia/Sydney`) whose calendar phrases mean, daylight saving included; unset means UTC. An unknown zone fails phrases with a message naming it and never affects RFC 3339 or age bounds. Rolling days, weeks, months and years keep the wall-clock time; across a daylight-saving change a time that happens twice takes the earlier, and one that never happens takes the first time after the jump. New dependency: `chrono-tz` (MIT/Apache-2.0), for the zone database.

### Changed
- `since: "yesterday"` and other phrases used to be refused; inputs that worked before resolve exactly as before. The MCP schema descriptions and README list the new forms.

### Tests
- Table tests for every phrase at fixed clocks, including year and quarter rollover, Sunday "this week", a leap day, a month-end clamp, local midnight in Sydney, a DST gap at midnight (Santiago), a 23-hour DST day, and rolling `past 1 day`/`past week`/`past month`/`past year` landing in Sydney's spring gap and autumn fold (also through `TimeWindow` and `parse_since`), with off-quarter-hour and fractional-second times that must still start exactly at the jump; near misses such as "weekly", "this weekend", "the last week of September", "may said", "Q5" and "2026-02-30" stay unparsed. `TimeWindow` covers the argument rules and that ages and instants never move with the zone; `parse_since` covers phrase starts, the cap and the future. `date_phrase_zone_test` (its own binary, as it writes the env) covers `REMIND_ME_TZ` end to end, including a bad zone that fails phrases but not `2d` or RFC 3339.

## 2026-10-31 — Dormant memories stay out of semantic results

### Fixed
- `remind_me_search` hid dormant memories (effective vitality under the 0.05 floor, or under `min_vitality`) from keyword matches only. With an embedder configured, the same memories still came back through the semantic stage, so whether an old row surfaced depended on which stage found it. The semantic stage now admits on the same floor, inside its scan and before its limit, as `ARCHITECTURE.md` already described. `include_dormant: true` still brings them back.

### Tests
- `search_dormancy_test` covers the semantic stage with an injected embedder: a dormant row with no words in common with the query stays hidden, `include_dormant` and `min_vitality` apply to it, and 40 dormant rows cannot crowd five live ones out of the semantic list. The retrieval eval gains three dormant rows and a `dormant` query kind whose `must_not` fails the run without the fix.

## 2026-10-31 — Search quality is measured in CI

### Tests
- `retrieval_eval_test` scores search against a checked-in golden set: 87 synthetic memories (no personal data) and 68 queries labelled exact, paraphrase, entity, temporal, reversed and hidden. It reports recall@5, recall@10 and MRR for every strategy (auto, balanced, keyword_favored, semantic_favored), keyword-only and with a deterministic hashed embedder, and fails when a score drops more than 0.02 below `tests/fixtures/retrieval_eval/baseline.json`. Any superseded, sensitive, other-project or unlinked row a query lists as `must_not` that reaches its top ten fails the test outright, as does an entity-filtered query that finds nothing relevant. The gated runs switch HyDE and rerank off whatever the environment says, so they never call a model. `REMIND_ME_EVAL_BLESS=1` rewrites the baseline. `REMIND_ME_EVAL_LIVE=1` also scores the configured embedder, which is printed but not gated. Fixture ages are relative to the run, so the test does not expire with the calendar.

## 2026-10-29 — Embeddings from an OpenAI-compatible server

### Added
- `REMIND_ME_EMBEDDING_BACKEND=openai` embeds through `POST /v1/embeddings`, the endpoint llama.cpp's server, llama-swap, vLLM and LM Studio serve. Before, remind-me could only call Ollama's `/api/embed`, so a llama-swap embedder was unreachable. Set `REMIND_ME_OPENAI_EMBED_URL` (default `http://localhost:8080`) and `REMIND_ME_OPENAI_EMBED_MODEL`, and `REMIND_ME_EMBEDDING_DIM` to the model's dimension. Response entries are placed by their `index`; a wrong count, a missing, malformed, repeated or out-of-range index, or a wrong dimension is an error, not a silent mismatch.

### Changed
- The Ollama backend's HTTP client is shared with the new backend, and now decodes `Transfer-Encoding: chunked` responses, which it previously failed to parse as JSON. Ollama requests and error messages are otherwise unchanged.

### Tests
- A fake `/v1/embeddings` server covers the request path and model, a trailing `/v1` in the URL, out-of-order entries, wrong counts, bad, missing and malformed (null, string, fractional, negative) indexes, chunked and truncated chunked responses, a dimension mismatch, a non-2xx status and a missing model. The Ollama, availability-cache and status suites pass unchanged.

## 2026-10-29 — Merged memories count their evidence

### Added
- `remind_me_consolidate` records on each canonical memory how many memories it now stands for, as `metadata.evidence`, accumulated across merges (a merged member that was itself a canonical brings its own count). The count raises `base_weight` by `1 + 0.1·ln(evidence)`, capped at 1.5× and within the existing `base_weight` bounds; only the change since the last merge is applied, so a repeat merge does not compound. No schema change.

### Tests
- Unit: default and malformed counts, first merge, repeat merge equals a single merge, the cap. Integration: a real merge writes `evidence: 2` and the boosted weight; a second merge reaches `evidence: 3` without compounding.

## 2026-10-29 — Redaction catches more secret shapes

### Added
- Write-time redaction (`redact.rs`) now also replaces OpenAI and Anthropic `sk-` keys (`llm_api_key`), Stripe secret, restricted and webhook keys (`stripe_key`), GitLab tokens (`gitlab_token`), GitHub fine-grained `github_pat_` tokens (`github_token`), npm (`npm_token`) and PyPI (`pypi_token`) tokens, Google API keys (`google_api_key`) and payment card numbers (`card_number`: a known network prefix and length plus a Luhn check, optionally grouped by spaces or hyphens). Still hand-rolled, no `regex`.
- Postgres, MySQL and MongoDB connection-string passwords were already covered by the URL-credentials rule; tests now say so.

### Tests
- One case per new shape, and ordinary text that must stay untouched: millisecond timestamps, numbers that fail Luhn or have no network prefix, phone numbers, `ask-me`-style words and bare prefixes.
- Not done: the optional `REMIND_ME_REDACT=block` mode for importers. It changes the importer's report, so it is left for its own change.

## 2026-10-29 — Tool descriptions say what a good fact looks like

### Changed
- `remind_me_decompose` asks for 2-5 facts per conversation, each self-contained (who, what, when, why) with relative dates resolved to absolute ones; its `content` field says the same. `remind_me_auto_capture` asks for a summary that stands alone, with absolute dates. Wording only; no schema or behaviour change.

### Tests
- The description-convention test (core leads with "remind-me") and the full `remind_me_mcp` suite pass unchanged.

## 2026-10-28 — 0.4.1: released from this repository again

### Changed
- rusty-remind-me is developed and released here again, not in the `Rusty-Mill/rusty_mill` monorepo. The history is kept: the monorepo-era commits were split out of `crates/apps/rusty_remind_me` and joined to this repository's own (#340).
- The plugin marketplace is at this repository's root again, so `rusty-remind-me@rusty-remind-me` installs update from here. Release tags are bare `vX.Y.Z` again.
- The monorepo crates it uses (`rusty_mcp_server`, `rusty_tokio`, …) are git dependencies pinned to rusty_mill's `libs-2026.10.0` tag.
- The cloud capture installer now always needs `--source`, because the hook stays in rusty_mill.
- No behaviour change: the code is the same as 0.4.0.

### Tests
- `cargo test --workspace` passes in the standalone layout (2,478 tests). CI ran the jobs ported from rusty_mill, including Windows.

## 2026-10-09 — The remote connector no longer uses `rmcp`

### Changed
- `remind_me_remote` serves MCP through the workspace's own stack (`rusty_mcp_server`, mounted in axum by `rusty_mcp_axum`). `RemindMeHandler` (the `rmcp` adapter) is replaced by `handler::describe`, which forwards tools, the one resource and the one prompt from `remind_me_mcp::Handler`; the in-memory `InProcessEventStore` is replaced by the server's resumable replies, so `Last-Event-Id` resumption still works with no session.
- `build_router` now returns `Result<Router, BuildError>` (it was `IssuerError`; `BuildError::Issuer` wraps it). `RemindMeHandler` and `InProcessEventStore` are gone from the public API.
- Resources and prompts are listed once, when the router is built; tools are asked for on every request.
- The server no longer offers a standalone `GET` stream for classic sessions (`405`, which the spec allows) and no longer advertises `listChanged` (it never sent one).

### Tests
- All 13 HTTP tests and 16 OAuth tests pass unchanged, including resumption of a dropped reply. With resumption switched off in the server, five of them fail.
- Not tested: a real claude.ai connector or `mcp-remote`.

## 2026-10-04 — A store written by another version is refused in plain words

### Changed
- Opening a store whose tables were written under a record layout this build does not read now fails with a message that names both versions and says what to do: open it with the version that wrote it, or restore a backup from before the upgrade. It used to fail with the engine's hash comparison. The store is not changed by the refusal.
- Checked by hand against a real rollback: a store written by 0.3.0 was opened with the build before it. Every command, read or write, was refused, nothing in the store changed, and 0.3.0 read it normally afterwards.

### Tests
- A store with its `memories` layout tag altered is refused with that message and keeps the engine's detail; putting the tag back opens it unchanged. The test fails if the recognition is removed.

## 2026-10-04 — Plugin hooks capture and recall without being asked (ADR-0026)

### Added
- `UserPromptSubmit` injects only the memories that match the prompt, under a 3,000-character budget. `rusty-remind-me context --hits-only` returns just that section. Prompts under 12 characters and slash commands are skipped.
- `Stop`, `PreCompact` and `SessionEnd` run `capture-transcript`, so a session no one remembered to save still leaves a capture. There is one capture per session, and each run replaces its dialog. `Stop` is throttled to once a minute and skipped when re-entrant. `SessionEnd` also closes the session and records a work log from git.
- `REMIND_ME_HOOKS=0` turns every hook off. `REMIND_ME_PROMPT_CONTEXT=0` turns off only the per-prompt injection.
- `scripts/test_hooks.sh` drives each hook end to end with real hook JSON against the built binary and a temporary store and git repo: 18 checks.

### Changed
- `SessionStart` opens the session row and injects a brief scoped to the project and branch (persona, reminders due within 7 days, open action items, recent memories), where it used to list the eight newest memories whatever the project.
- A memory written with a session id leaves a `sessions` row, and the dashboard stamps its writes as `human`.

### Tests
- `context_brief`: a hits-only request returns just the prompt matches under its own heading, and nothing without a prompt.

## 2026-10-04 — Sessions: transcript capture, episodes, work log and the context brief

### Added
- `rusty-remind-me session start --session-id ID [--cwd DIR] [--client NAME]` records a session and the repository's HEAD as its `start_sha`. A second start with the same id keeps the first `started_at` and `start_sha`. Prints `{"session_id","started_at","start_sha"}`.
- `rusty-remind-me session end --session-id ID [--cwd DIR] [--reason R]` sets `ended_at` and `end_sha` and writes a `work_log` memory (category and `memory_type` `work_log`, tags `[work_log, <project>]`, `written_by` `hook`, `capture_method` `auto`) from the repository's diff since `start_sha` plus the working tree: files, insertions, deletions, untracked count, at most 40 file lines then "+N more". Prints `{"session_id","ended_at","end_sha","work_log"}`; `work_log` is the memory id, or `null` when nothing changed (no memory is written). Ending twice refreshes the same memory. A session never started is created at its end, without a `start_sha`.
- `rusty-remind-me capture-transcript PATH.jsonl --session-id ID [--cwd DIR] [--reason stop|precompact|end]` stores a Claude Code transcript as ONE capture per session id. The first call creates the dialog and summary pair (`written_by` `hook`, `capture_method` `auto`, with the session, project, cwd and branch); later calls replace both halves' text in place and record a `recapture` revision. The summary's title is the first user message cut to 120 characters; its body is "First ask / Last reply / Messages / Tools used". The dialog keeps the last 200,000 characters. Prints `{"capture_id","dialog_id","summary_id","messages"}`.
- `rusty-remind-me context [--cwd DIR] [--project P] [--branch B] [--prompt TEXT] [--budget CHARS] [--json]` renders the brief a session starts with: persona, reminders due within 7 days, open action items, the project's 8 most recent memories (the branch's first), and with `--prompt` the top 5 matches. Sections that do not fit `--budget` (default 8000, `0` for none) are dropped whole and named. `--json` prints `{"context","sections","dropped"}`. Project and branch default to those of `--cwd`.
- `rusty-remind-me session timeline --session-id ID [--json]` and the MCP tool `remind_me_session_timeline {session_id?, project?, limit?, response_format?}`: one session with its memories oldest first, or without an id the most recent sessions with how many memories each wrote.
- `--session-id` falls back to `REMIND_ME_SESSION_ID` and `--cwd` to `REMIND_ME_CWD`, then the current directory. The commands run through the store daemon when it is on, like `add` and `search`; paths are made absolute first.
- A write that carries a `session_id` and finds no `sessions` row creates a minimal one: captures and chat imports do now.
- `REMIND_ME_WATCH_CLAUDE_PROJECTS=1` makes the folder watcher watch the Claude Code transcripts directory (`.claude/projects` under the home directory) when `REMIND_ME_WATCH_DIRS` is unset. Off by default.

### Changed
- A chat import keeps what the transcript envelopes say. `ChatMessage` gains `timestamp`, `session_id`, `uuid`, `cwd`, `git_branch` and `tool_use` (one summary per call: tool name, the first 200 characters of its main argument, whether it failed). A memory from a chat import now carries `session_id`, `cwd`, `git_branch` and `project` (the last part of the cwd), `created_at` set to the message's own time (`updated_at` stays the import time), `written_by` `importer:chat` and `capture_method` `auto`. Tool calls are summarised as `tool: Bash — cargo test -p …`, one line each, in the `conversations` extract mode only.
- `importer::extract_messages_with_tools` also returns a message that is only tool calls; `extract_messages` still drops it.
- Every chat import is stamped `written_by` `importer:chat`, `capture_method` `auto`; the v32 round-trip test now expects that for a plain chat (it expected `unknown` and `manual`).

### Tests
- Importer: a JSONL fixture with timestamps, session id, cwd and tool calls gives the stamped fields; a re-import adds nothing; tool lines appear in `conversations` mode only; a plain chat is still written by the importer.
- Transcript: parsing (ask, reply, tools, bad lines, meta lines, truncation) and one capture per session on the engine, with a recapture revision and separate captures for separate sessions.
- Work log against a temporary git repository: a commit plus an unstaged edit give the expected counts, no change and no repository give nothing, and the file list is capped.
- Episodes: start is idempotent, end writes and links one work log, an end with no change writes none, a stamped write creates its session. The context brief: project and branch scoping, hidden sensitive, expired and closed items, budget trimming, due reminders and prompt hits. The CLI argument parsing, the daemon op shapes and the MCP tool on an empty store.

## 2026-10-04 — Boundary passes: reference extraction, secret redaction, attachment references

### Added
- Rule-based extraction at write time (`extract.rs`, no new dependency). `owner/repo#123` and GitHub issue/pull URLs become `issue`/`pull` references (`o/r#5`); other URLs, commit shas (7-40 lowercase hex with a digit and a letter), `@handles` and file paths (`src/foo.rs`, `file.rs:123` with the line kept in the label) become references too. A bare `#123`, plain numbers and emails are never extracted. Capitalised two-to-four-word runs and `snake_case`/`PascalCase` identifiers that appear twice become entity mentions; the caller's entities win on kind. At most 50 references and 20 entities per memory.
- Extraction runs in `remind_me_add`, the summary half of `remind_me_auto_capture` (not the raw dialog), decompose facts and the importers' chunk insert (which also covers the webhook). `MemoryAddInput.extract` (default true) or `REMIND_ME_EXTRACT=0` turns it off.
- `remind_me_get` and `remind_me_search` (JSON) carry `references` on each memory, fetched in one pass by the new `References::for_memories`. Markdown search appends a `refs:` line (up to five) per memory that has any.
- New MCP tool `remind_me_references { kind?, value?, memory_id? }`: the reverse lookup ("everything about rusty_mill/x#321"), with a short view of each memory the references point from. Also `References::of_kind`.
- Secret redaction (`redact.rs`): AWS access key ids, GitHub tokens, Slack tokens, `api_key`/`secret`/`token`/`password` `:`/`=` values of eight characters or more (the value only), PEM private key blocks, JWTs and the password in `https://user:pass@host`. Each is replaced by `[REDACTED:<kind>]`; the memory gains the `redacted` tag and `metadata.redactions`. Applied in add, both capture halves, decompose and the importers, before the insert. `REMIND_ME_REDACT=0` opts out.
- Attachment references: `MemoryAddInput.attachments` (`{path?, url?, label?}`). A path is hashed with SHA-256 and stored as a `kind=attachment` reference `sha256:<hex>` labelled with the given label or the file name, plus `metadata.attachments[]` with path, size, mime (by extension) and hash. The bytes are never stored. A URL is stored as given. A missing path fails the add and names the path. `rusty-remind-me add --attach <path>` is repeatable. The `sha256` crate was already a dependency.

### Tests
- Table-driven unit tests for every extraction rule and its negatives, every redaction kind plus false-positive guards, attachment hashing, and the merge of caller and extracted entities. Integration tests on the engine store check the reference rows after `remind_me_add`, the `redacted` tag on the stored row, attachment references and the reverse lookup tool.

## 2026-10-04 — Every memory records where and by whom it was written; search and list filter on it

### Added
- A `context` module fills the schema v32 context columns on every new memory: `project`, `git_remote`, `git_branch`, `git_sha`, `cwd` and `session_id`. The directory is `REMIND_ME_CWD`, else the process's own. `project` is the git top-level directory's name, else the directory's. Each `git` call has a 2-second timeout and a failure leaves only that field empty. The result is cached per directory for 30 seconds, so a burst of writes forks `git` once while a long-running server still notices a branch switch.
- `git_remote` is stored as `host/owner/repo`: no scheme, credentials, port or `.git`. `https://user:token@github.com/o/r.git`, `ssh://git@github.com:22/o/r` and `git@github.com:o/r.git` all become `github.com/o/r`, so a token in `origin` never reaches the store and one repository is one value.
- `written_by` and `capture_method` are filled on every write path. `REMIND_ME_WRITTEN_BY` wins when set to `human`, `hook`, `unknown`, `model`, `model:<id>` or `importer:<name>`; an unrecognised value is ignored. Otherwise `rusty-remind-me add` is `human`, an MCP tool call is `model` (`model:<id>` when `REMIND_ME_MODEL` is set), and an importer is `importer:<source>`. The webhook marks what it ingests `importer:webhook`. An importer is never overridden by the environment.
- `capture_method` is `auto` for captures, promotions and importers, `manual` otherwise. An importer keeps only the project from the context: the branch and sha of wherever the tool ran say nothing about the files it read.
- `REMIND_ME_CWD`, `REMIND_ME_SESSION_ID`, `REMIND_ME_WRITTEN_BY` and `REMIND_ME_MODEL` travel with each daemon connection like `REMIND_ME_CLIENT`, so the daemon stamps the caller's directory and session, not its own. A client that sets no `REMIND_ME_CWD` sends its own current directory, and the CLI's `add` declares itself `human`. These four are left out of the settings clients compare with the daemon's.
- `remind_me_search` and `remind_me_list` take `project` (case-insensitive), `branch`, `session_id` and `written_by` (exact match). `rusty-remind-me search` and `list` take `--project`, `--branch`, `--session` and `--written-by`. They narrow inside the ranked query, so `limit` and `total` count only matching memories; the semantic half of a search is narrowed the same way.
- Markdown rendering shows `project@branch` on a memory's header line when it has a project. The session id appears only in JSON.
- `remind_me_stats` adds `by_project`, the ten projects with the most memories, busiest first, and a `### Projects` section in its markdown.

### Changed
- Feedback on a memory written by a hook or an importer counts half: a helpful or unhelpful signal moves `base_weight`, or is logged as a contextual event, at `0.075` instead of `0.15`. A verbatim capture is noisier than something a person or model chose to write.
- The dashboard-database and MemPalace importers, which stamped neither `node_id` nor `client`, now stamp both along with the rest.

### Tests
- `tests/context_test.rs`: list and search filtered by each field and by all four, project case-insensitivity, `total` after filtering, flat tool arguments deserialising into the filters, `add_memory` stamping the context and writer from the environment (and ignoring a bogus override), an importer stamping itself despite `REMIND_ME_WRITTEN_BY`, feedback at half weight for `hook` and `importer:*`, `by_project` capped at ten, and the markdown header.
- `context.rs` unit tests: remote normalisation, the `written_by` rule, `detect` against a real temporary git repository (skipped without `git`), a non-repository directory and a missing one.
- An engine test checks the webhook marker credits `importer:webhook`.

## 2026-10-04 — Typed memory kinds, outcome tracking, and validity-aware ranking

### Added
- Typed memory kinds. `MemoryKind` is a closed set (`decision`, `action_item`, `preference`, `fact`, `reference`, `insight`, `learning`, `blocker`, `work_log`, `unclassified`) in the new `kinds` module, with per-kind metadata checks: a decision needs `rationale` (a non-empty string) and may hold `alternatives` (strings) and `adr`; an action item may hold `due` (RFC 3339), `owner` and `status` (`open`, `done`, `dropped`). Other keys are allowed.
- `remind_me_add` and `remind_me_update` take `memory_type`, `confidence` (0 to 1), `valid_from`, `valid_until` (RFC 3339, not before `valid_from`) and `outcome` (only for decisions and action items). A malformed value is refused with an error naming the field, and nothing is stored. `remind_me_decompose` checks each fact's kind and takes a per-fact `metadata`; `remind_me_reclassify` checks the kind against the memory's stored metadata, so a decision without a rationale cannot be reclassified into one. A stated `memory_type` also sets the decay rate and weight.
- `remind_me_resolve { memory_id, outcome, note? }` and `rusty-remind-me resolve <id> <outcome> [--note]` close a decision or action item as `done`, `abandoned`, `reverted` or `superseded`. The state it replaces is kept in history with reason `resolve`. A reverted or abandoned memory loses half its `base_weight` (vitality is recomputed); `done` and `superseded` leave it. The note is stored as `metadata.outcome_note`. The tool is in the `core` profile.
- A scenario built on a reverted or abandoned decision is no longer offered as a persona candidate, and such a source stops counting as grounds for a persona statement.
- `remind_me_search` takes `include_expired` (default true, so nothing disappears) and `min_confidence` (default 0). A memory whose `valid_until` has passed ranks after everything in window (score times 0.25), and every memory's score is multiplied by its `confidence`. A future `valid_from` is treated like an expired window.
- Markdown output: a decision shows its rationale and alternatives, an action item its due date and status, and the header line shows `confidence` below 1, a `valid until` date or `expired`, and an `outcome`. Memories with none of these render as before.
- `remind_me_stale_candidates` also lists memories whose `valid_until` has passed, as `expired_at`, even when `REMIND_ME_CODE_ROOTS` is unset.
- `remind_me_contradiction_candidates` recommends which side of a same-subject, same-predicate pair to keep (higher confidence, then newer `verified_at`, then newer `updated_at`) in `recommended_keep`, and lists that side as `memory_a`.
- `remind_me_annotate` supersedes memories its triple contradicts, as `decompose` does, and reports `superseded_ids`.
- `remind_me_provenance` follows `source_capture_id`: the capture a fact was decomposed from appears in `sources`, and a capture's decomposed facts in `derived`.
- The MCP `initialize` reply carries an `instructions` string (under 600 characters) on when to search, add, auto-capture and resolve.

### Fixed
- `remind_me_add`'s schema advertised only five of the fields it accepts. It now lists `metadata`, `subject`, `predicate`, `object` and `entities` as well.

### Changed
- `remind_me_contradiction_candidates` now also pairs memories that state the same subject and predicate with different objects, which supersession should have settled and did not (a sync merge, an import). A restatement with the same object is still excluded.

### Tests
- `structure_test.rs` (16 tests): stored fields, rejection of each malformed kind with nothing written, update against the stored kind, resolve with weight and history, reclassify and decompose guards, provenance through a capture, expired and low-confidence ranking and filters, contradiction preference and its tie-breaks, expired stale candidates, annotate supersession, persona withholding.
- `kinds` and `retrieval` unit tests, including `validity_factor` at exactly `valid_until`, with no window, and at confidence 0 and 1.
- MCP tests over JSON-RPC for the schema, the `initialize` instructions, validation errors, `remind_me_resolve` and the Markdown extras; CLI parser and `Op::Resolve` tests.

## 2026-10-04 — The SQLite runtime store is removed (ADR-0025)

### Changed
- The node's only store is the `rusty_multimodal_db` engine. The `engine-store` feature, `REMIND_ME_STORE`, `Database::open_on_sqlite`, `Database::open_on_engine`, `Database::open_in_memory_on_engine`, `Store::sqlite()`, `Store::over_sqlite` and every SQLite arm of every repository under `db/` are gone; `Database::open` always opens the engine directory beside the configured path, and `Database::open_in_memory` always opens temporary engine tables. The SQLite schema files, their migrations and the open-time schema checks went with them (about 12,500 lines).
- Each repository under `db/` (`Memories`, `Entities`, `Outbox`, `WikiIndex`, …) is a thin layer over the `db/engine/<group>.rs` module that owns its records. Callers' names are unchanged.
- `rusqlite` is linked in one module, read-only: `db::legacy_sqlite`. It copies an old `memory.db` onto the engine on the first open (the file is then never opened again), reads the `dbs` and MemPalace importers' SQLite files, and writes test fixtures. `grep -rn rusqlite crates/*/src | grep -v legacy_sqlite` is empty.
- The copy reads a `memory.db` at schema version 30, 31 or 32 (v31's missing columns take the engine record's defaults). An older file is refused with the remedy: open it once with rusty-remind-me 0.2.x first. After a copy, entity ids an earlier build derived differently are rewritten once.
- `StoreError::Sqlite(rusqlite::Error)` is `StoreError::Legacy(String)`; `BackupError::Sqlite` and `BackupError::NotSqlite` are gone. The importers' `Sqlite` error variants are folded into `Store`.
- Backups are a copy of the engine directory (`backups/<label>-<timestamp>.engine`), taken while the tables are held and renamed into place from a `.partial` directory. Older `backups/*.db` files still list and are pruned in turn. A cloud upload of an engine backup checks the plaintext gate first, then reports `Unavailable`, as before.
- Background threads (scheduler, watcher, promotion nudge, sync worker, peer server) work on a `SecondarySource::store()` over the shared engine tables, which lock per call, instead of a SQLite connection of their own; `Database::open_secondary` and `open_secondary_at` are gone.
- Two things the SQLite open did on every open now happen on the engine's: the outbox is pruned by the retention rule, and a changed embedding model clears the stored vectors.
- `remind_me_server_status` reports `database_exists` as whether the engine directory exists and `database_bytes` as the engine directory's size; `schema_version` is the version the engine's records mirror (`db::SCHEMA_VERSION`, 32).
- `rusty-remind-me copy-store` is no longer behind a feature. The `store_bench` example runs `engine` and `open` modes only.
- `remind_me_hub`'s SQLite reader for the hub copy tool is renamed `import::legacy_sqlite` (from `import::sqlite`); its behaviour is unchanged.
- CI: the `store: sqlite` matrix leg is gone, and no leg passes `--features engine-store`.

### Tests
- The differential tests (`on_each_backend`, "the engine ... as SQLite does") are direct engine tests with the SQLite results written down as expectations. `schema_test.rs`, `migration_snapshot_test.rs` and `vector_rekey_test.rs` (SQLite schema, migrations and the v29 vector rekey) are deleted; the outbox gate and embedding-model checks at open moved from `schema_test.rs` to `open_reconcile_test.rs`, which also covers the outbox prune at open.
- The copy on first open is tested against two checked-in SQLite files written by the last SQLite-storing build, `tests/fixtures/legacy_store/legacy_v32.db` and `legacy_v31.db`, with a row in every table: both copy onto the engine and read back through every repository, refused rows are reported, a filled target and an unreadable version are refused, the source is byte-for-byte untouched, and a fresh node with no file starts empty.
- `backup_test.rs` round-trips an engine backup by restoring it and opening the restore, and checks a leftover SQLite backup still lists and prunes.
- Before: 2182 passed, 0 failed, 0 ignored across 151 test binaries. After: see the report.

## 2026-10-04 — Schema v32: where a memory was written, how far to trust it, and the tables for references and sessions

### Added
- `memories` gains thirteen columns, every one defaulted so existing rows need nothing: where the row was written (`project`, `session_id`, `git_remote`, `git_branch`, `git_sha`, `cwd`), how far to trust it (`valid_from`, `valid_until`, `confidence` at 1.0, `verified_at`, `outcome`) and who wrote it (`written_by` at `unknown`, `capture_method` at `manual`). `SCHEMA_VERSION` is 32. The entries above fill them.
- The columns travel everywhere a memory row does: `Memory`, `NewMemory`, `MemoryEdit` (one optional setter per column, so `remind_me_update` can set them), the engine's `MemoryRow`, the outbox payload (41 keys now) and `SyncRecord` (defaulted on the way in, so a peer on an older build still syncs), the hub's `MemoryRecord`, row and wire form, and `remind_me_export_memories`. Importing one of this crate's own exports reads them back; a chat someone else exported leaves them at the defaults.
- `models::WriteContext`: the six context columns a writer learns once per process, with `apply` to stamp a `NewMemory`.
- Two tables on the engine store, with their repositories: `memory_references` (`db::references::References`: `insert`, `for_memory`, `find`, `delete_for_memory`) for the URLs, issues, commits, paths, handles and attachments a memory names, and `sessions` (`db::sessions::Sessions`: `upsert_start`, `end`, `get`, `recent`) for each client session's start and end. A repeated start keeps the first beginning and fills in what the first did not know. Both are part of the memories core, so a `Store::transaction` covers them and the engine copy's emptiness check counts them.
- `SyncRecord::from_memory`, the wire record for a stored memory.

### Changed
- The engine's `memories` table moved to the `@2` layout. A table written before (`@1`) is read under its own layout and rewritten at the next open, every new column at its default; the journal and undo log need no upgrade. The hub's `MemoryRow` does the same.
- The engine is the only store for them (ADR-0025). An older `memory.db` is copied onto the engine on first open with every new column at its default.

### Tests
- A row with every new column set reads back as written, one with none reads the defaults, and the edit's setters write each column, across insert, synced upsert and edit.
- References inserted, listed by memory, found by kind and value, deleted; a session's repeated start, end and `recent` by project; a `@1` memories table (blob and insert log) upgrades at open and the garbage case names both failures; a journal batch from before v32 replays with defaults; a v31 SQLite file opens on the engine with every copied row's new columns defaulted.
- Sync: a record without the columns reads the defaults; the columns round-trip through the outbox, apply on another node and read back as the same record.
- Export: an export carries the columns and importing it reads them back; a plain chat import defaults them.
- Hub: the columns default on parse and reach the wire; a `@1` memories table is upgraded at open and new writes follow it. The recorded route answers carry the new keys.

## 2026-09-29 — Sync status reports tombstones still holding text

### Changed
- `remind_me_sync_status`'s `tombstones.compactable_now` is replaced by `tombstones.holding_text`. The old field counted tombstones older than the 30-day outbox retention, from when compaction was expected to purge them. Tombstones are never purged now (ADR-0024), so it measured nothing.
- `holding_text` counts tombstones that still hold their text. Every open, delete and sync apply empties them, so it should read 0. Any other number means a tombstone was written some other way.

### Tests
- `sync_status_test.rs`: a delete leaves a tombstone that is not counted; one stamped directly, keeping its text, is.

## 2026-09-29 — The store daemon compacts its tables every hour

### Added
- The store daemon compacts the engine tables every hour (`REMIND_ME_COMPACT_INTERVAL_SECS`, default `3600`, `0` for off), as the hub already does. Only tables with something to reclaim are rewritten: an insert log holding entries, or slots left by deleted rows. Each pass that compacts anything logs how many tables it did.
- Opening the store already folds each table's log into a fresh file, so this matters for a daemon that runs a long time between restarts. On a real node the pruned outbox left `sync_outbox.mmap.records` at 102.7 MB until the next restart or compaction.
- The engine gains `GenericMmapStore::needs_compaction`, a cheap check, since `compact` always rewrites a table whole.
- `REMIND_ME_COMPACT_INTERVAL_SECS` is left out of the settings clients compare with the daemon's, since only the daemon reads it.

### Tests
- On an on-disk store, compaction after writes and a delete compacts some tables, a second pass compacts none, and a reopen reads every row as before. An engine test covers `needs_compaction` before and after a replace, a delete and a compaction.

## 2026-09-29 — Hub compaction empties every tombstone that holds text (ADR-0024)

### Changed
- `POST /admin/compact_tombstones` empties every tombstone that still holds its text, whatever its age, and answers `{"emptied": n}`; the `retention_days` key is gone. `REMIND_ME_HUB_TOMBSTONE_RETENTION_DAYS` is removed, and a hub that still sets it ignores it.
- On the real hub the 90-day default emptied nothing: the 47,008 tombstones copied from Postgres were all younger than that, so they kept their text. Emptying never changes which write wins, so there was nothing to wait for.

### Tests
- Compaction empties a recent tombstone as well as an old one.

## 2026-09-29 — The outbox drops what the hub has taken

### Fixed
- Since sends became per remote, a sent outbox row was only pruned once it was 30 days old: the prune dropped rows with `sent_at` set, and per-remote sends never set it. On a real node the outbox was the largest thing in the store, 102.7 MB of 185 MB for 66,678 rows, every one already at the hub. Each row is a full copy of a memory as it was when queued, so it also kept the text of memories deleted since (ADR-0024).
- A row the hub has taken is now pruned on the next sync cycle or open. Every node pulls it from the hub, and a peer can also pull it from this node's feed, which reads the memories themselves, not the outbox. A row not yet taken by the hub is kept for the retention window as before, whatever peers have taken, and a node without a hub is unaffected.

### Tests
- A row the hub has taken is pruned at once, with its send marker; a row only a peer has taken waits for the window.

## 2026-09-29 — A node keeps no text of a deleted memory (ADR-0024)

### Changed
- A delete now keeps the tombstone without its text: `content` becomes `(deleted)`, `tags` becomes `[]`, and `subject`, `predicate` and `object` become null. The id, timestamps, `deleted_at`, `category`, `source` and `metadata` stay, so last-write-wins and re-import checks work as before. The copy queued for sync carries no text either.
- A deleted memory's revision history is deleted with it, whether the delete tombstones or removes the row.
- A tombstone arriving by sync is stored the same way, whatever the sender kept. A live copy that loses to a local tombstone no longer adds its tags to it.
- The first open after the upgrade empties every tombstone that still holds text and deletes the revisions of every deleted memory, on whichever store the node runs. It logs what it dropped. It is storage, not an edit: nothing is queued and `updated_at` stays, since every node empties its own copy. Later opens find nothing to do.
- `remind_me_export_memories` with `include_deleted` exports tombstones with the placeholder text, not their old text.

### Tests
- `tombstone_empty_test.rs`, on both stores: a delete drops the text, the history and the queued text; a hard delete drops the history; a tombstone arriving by sync is stored empty, a losing live copy adds no tags, and a newer edit still wins; an open empties tombstones an earlier build left, queues nothing and is idempotent; an open drops the history of deleted memories only.

## 2026-09-29 — The hub stores tombstones without their text and never deletes them (ADR-0024)

### Changed
- A pushed tombstone is stored emptied: `content` becomes `(deleted)`, `tags` becomes `[]`, and `subject`, `predicate` and `object` become null. Its id, timestamps, `deleted_at`, `category`, `source` and `metadata` stay. Last-write-wins compares `updated_at` only, so no push applies or loses differently.
- `POST /admin/compact_tombstones` no longer deletes anything. It empties tombstones older than `REMIND_ME_HUB_TOMBSTONE_RETENTION_DAYS` that still hold text, such as those a copy brought over from an older hub, leaving each row's `updated_at` and `hub_seq` as they were. It answers `{"emptied": n, "retention_days": d}`; the `purged` key is gone. Links to deleted memories are kept.

### Fixed
- Compaction could bring a deleted memory back. It hard-deleted tombstones by age, so a node offline for longer than the retention never saw the delete, and its next push of the memory found no row on the hub, was inserted as live, and reached every node. The tombstone now stays to lose against.

### Tests
- A pushed tombstone pulls back emptied, with its `source` and `metadata`; a stale live push loses to it after compaction, and a newer edit still wins; compaction deletes no tombstone and no link, and renumbers nothing; a copied hub's text-holding tombstone is emptied in place by compaction.

## 2026-09-29 — The hub's Quadlet unit keeps retrying until its address exists

### Fixed
- `deploy/remind-me-hub.container` publishes the hub on one address. At boot the unit can start before that address is assigned: `network-online.target` does not wait for it unless the host enables a wait-online service. Every attempt failed with `bind: cannot assign requested address`, and systemd's default start limit marked the unit failed after five tries in about a second. A real hub stayed down for six days that way. The unit now sets `StartLimitIntervalSec=0` and `RestartSec=5`, so it retries every 5 s until the address exists. `setup.sh install` and `setup.sh migrate` install the fixed unit. An already-installed hub picks it up on the next `setup.sh update`, or by adding the two lines by hand.

## 2026-09-29 — A process without the sync settings no longer switches sync off (ADR-0007)

### Fixed
- Every open aligned the store's sync switch with the opening process's own settings. On a node whose processes differ (a claude.ai connector with `REMIND_ME_NODE_ID`, `REMIND_ME_HUB_URL` and `REMIND_ME_SYNC_SECRET`, a dashboard without), each dashboard open switched sync off and emptied the outbox, and each connector open switched it on and queued the whole store again. Edits made in between were never queued, and the dashboard's deletes were hard deletes no other node saw. A real node's sync was broken this way for six days.
- A process without the settings now leaves a syncing store syncing, and warns on stderr. Its edits are queued, and its deletes are tombstones.
- Whether a delete (including `undo_import`) leaves a tombstone now follows the store's sync switch, not the process's settings.

### Changed
- Turning sync off takes `REMIND_ME_SYNC_DISABLE=1` (or `true`, `yes`, `on`). It empties the outbox and wins over the sync settings. Unsetting the settings in one process no longer turns sync off.

### Tests
- `sync_gate_test.rs` reopens one store under changing settings. Against the previous behaviour it fails as the node did: the switch off and the outbox empty.

## 2026-09-28 — The engine's search index holds live memories only (ADR-0023)

### Changed
- A node keeps deleted and superseded memories as sync tombstones: on a real node, 47,008 of 62,060 rows. The engine indexed all of them for full-text search, though every search keeps live memories only. Now only live memories are indexed. On 60,000 synthetic memories with three quarters deleted, the steady open went from 5.2–5.5 s and 419 MB resident to 2.1–2.2 s and 275 MB.
- Keyword search finds the same memories as before. Its BM25 scores now count live memories only, where SQLite's FTS5 counted tombstones too, so scores and near-tie ordering can differ slightly from a node on SQLite.

### Tests
- A superseded or deleted memory leaves the index, and one brought back is searchable again, including after a rebuild.
- The comparison with FTS5 runs twice: with no tombstones, the scores must match exactly; with tombstones, the matches and totals must.

## 2026-09-28 — The first start on the engine says what it is doing, and clients wait for it (ADR-0023)

### Changed
- The first start with an engine build copies `memory.db` into `memory.engine`, once. On a real 15,000-memory node that took about two minutes, and the node printed nothing while it ran. It now logs each table as it finishes and the total time, to stderr: in `memory.db.daemon.log` when a client started the daemon.
- A client waiting for the daemon it started now waits up to 30 minutes, not 60 seconds, once it sees that copy under way (`memory.engine.partial` exists), including the open that follows it. It says once on stderr why it is waiting and where the progress is. Before, the first client after the upgrade gave up after a minute and then failed, because the daemon held the store.
- `rusty-remind-me copy-store` prints each table as it finishes, with its time.

### Upgrading
- Expect the first start after upgrading to take a while on a large store: minutes, not seconds. Leave it running; the copy verifies every row and happens once. Don't run `copy-store` into `memory.engine` while the node is still running on SQLite. Rows written after the copy would be missing, because the new build finds `memory.engine` and does not copy again.

### Tests
- The copy reports every table it copied, once each and with the report's counts.
- Whether a copy is under way follows the partial and engine directories.

## 2026-09-28 — The engine opens faster in a fifth of the memory (ADR-0023)

### Changed
- The engine's full-text index is laid out compactly: each term and each memory is numbered once, instead of the memory's id and the term's text being copied into every entry. At 15,000 memories a node on the engine now opens in about 1.2 s with 110 MB resident, where it took 4.5 s and 622 MB. Keyword search returns the same results, scores and snippets.

### Tests
- A document slot freed by a delete is reused without leaking the old document's terms, and a phrase with a word no document holds matches nothing.

## 2026-09-28 — The copy onto the engine keeps every float exactly (ADR-0023)

### Fixed
- The first open on the engine refused memories whose `vitality` or `base_weight` did not survive `serde_json`'s default float parser, which reads some values back one bit off (`0.9774999999999999` as `0.9775`). Decay produces such values, so an ordinary node could refuse to start after upgrading. `remind_me_core` now enables `serde_json`'s `float_roundtrip`, as the rest of the workspace already does, so the engine reads back exactly what it stored.

### Tests
- A memory with such a value copies onto the engine and reads back bit for bit.

## 2026-09-28 — The engine is the default store (ADR-0023, phase 5.4b)

### Changed
- The node's store is now the engine. On the first start with this build, `memory.db` is copied into `memory.engine` beside it, keeping every id and verifying every row; if any row cannot be copied the start fails, names it, and leaves `memory.db` untouched. `engine-store` is now a default feature.
- `REMIND_ME_STORE=sqlite` keeps a node on SQLite. After the copy, move `memory.engine` aside first to go back to `memory.db` as it was at the copy.
- A client that cannot use a running daemon now says that the daemon holds the store and that `rusty-remind-me daemon stop` releases it, instead of a bare "in use by another process".

## 2026-09-28 — The store daemon is on by default (ADR-0023, phase 2b)

### Changed
- The store daemon is now on by default: the first MCP session, CLI command, `api` or `remote` starts `rusty-remind-me daemon`, and every other one talks to it. Set `REMIND_ME_DAEMON=0` (or `false`, `no`, `off`) to open the store in each process as before. A client that cannot use the daemon still falls back to opening the store itself and says why on stderr.

## 2026-09-28 — Backups of a store on the engine (ADR-0023, phase 5.4a)

### Added
- `remind_me_backup` backs up a store on the engine to `backups/{label}-{timestamp}.engine`: a directory holding the SQLite file and the engine directory, copied while the engine is held so no write lands half-copied. Restoring is putting both back beside each other. Listing and retention count these backups alongside `.db` ones.

### Changed
- A store on the engine is no longer refused a backup. With a cloud bucket configured, the upload of an engine backup reports that it is not available yet rather than skipping silently.

## 2026-09-28 — An on-disk node opens on the engine (ADR-0023, phase 5.3)

### Added
- With `engine-store` and `REMIND_ME_STORE=engine`, `Database::open` keeps the node's store in the engine directory beside its file (`memory.db` has `memory.engine`). The first open copies the SQLite file there, into a `.partial` directory that is renamed into place only once every row copied. A refused row stops the open and leaves the file as it was.
- `Database::open_on_sqlite` and `Database::open_on_engine`, which pick a backend whatever `REMIND_ME_STORE` says.

### Changed
- A background thread that writes while an import holds a page open now waits for the page to finish instead of being refused.
- Without the engine, `Database::open` refuses a file whose store has been copied onto the engine, since that file stopped changing at the copy.
- `remind_me_backup` refuses a store on the engine instead of backing up its SQLite file, which stopped changing at the copy. Engine backups follow in the next step.

## 2026-09-28 — Copy a whole node store onto the engine, and `copy-store` (ADR-0023, phase 5.2)

### Added
- `db::engine::copy::copy_store`, which copies a node's whole SQLite store onto the engine: the memories core, saved searches, import archives, the sync log, analytics snapshots, memory revisions and the wiki. Every id is kept, every row is verified, and refused rows are reported, never dropped silently.
- `rusty-remind-me copy-store --to <engine-dir> [--from <memory.db>]`, behind the CLI's new `engine-store` feature. It never writes to its source, and it exits non-zero, listing each refused row, if anything could not be copied.

### Fixed
- The core copy's differential test no longer depends on the unspecified order of `Memories::all_live`.

## 2026-09-28 — Copy the memories core from SQLite to the engine (ADR-0023, phase 5.1)

### Added
- `db::engine::copy::copy_core`, which copies the sixteen memories-core tables from a node's SQLite store into an empty engine core, keeping every id. It never writes to its source, and it refuses a source at another schema version. A row the engine cannot keep is refused and reported, never dropped silently. Every row is verified after it is written.

### Tests
- A differential test copies a store with a row in every core table and requires every repository read to answer the same on SQLite and on the copy. Further tests cover refusals, a non-empty target, an old source, the outbox sequence, and a source that is left untouched.

## 2026-09-28 — The memories core is switched on (ADR-0023, core PR 5b)

### Changed
- The engine's memories core is now always open. With `engine-store` and `REMIND_ME_STORE=engine`, memories and every group that joins them live on the engine, so the whole engine test leg runs on the core.

### Removed
- The test-only "no core" mode of the engine tables, its constructors and its two tests.

## 2026-09-28 — Tests reach stored rows through the repositories (ADR-0023, core PR 5a)

### Added
- `remind_me_core::testing`, a hidden public module for tests. Its raw reads and writes of memory columns, row counts, outbox entries and send markers work on SQLite and on the engine's memories core alike.
- `Database::open_sqlite_in_memory`, for tests of what only SQLite has.

### Fixed
- An in-memory database on the engine now sets the `sync_enabled` gate in the engine's own sync flags. Before this, with sync configured, writes on the engine were never queued.

### Tests
- About 330 tests in 52 suites no longer seed or read memories with SQL, so they are ready for the core to be switched on. No test or assertion was removed.

## 2026-09-27 — Import pages as one journal batch on the engine core (ADR-0023, core PR 4b)

### Added
- `Store::transaction`, which makes a unit of work land whole or not at all. It uses a SQLite transaction, plus one page on the engine's memories core when the core is present. An error or a panic rolls both back.
- Pages on the engine core. A page's writes are readable as it goes, and an undo log beside the redo journal makes a crash leave either all of the page or none of it.

### Changed
- The dbs and mempalace importers write each page through `Store::transaction`.

### Tests
- Page tests: finishing, abandoning, a crash inside a page, a crash after its redo commit, and another thread's write during a page.
- Differential tests on both backends: a failed transaction and a successful one, and a dbs import followed by a rerun that supersedes an item.

## 2026-09-27 — Vectors and import bookkeeping on the engine core, built dark (ADR-0023, core PR 4a)

### Added
- The engine's memories core gains tables for chunk vectors, embedding metadata, and the chat, dbs and mempalace import ledgers. `Vectors` and `ImportLedger` use the core when it is present, for every read and write. The chat-import count in the store stats moves with them.

### Changed
- Several orders that were unspecified are now fixed:
  - chunks come back in key order, so "any" embedding is the first by key;
  - consolidation candidates come oldest first, then by id, which also decides which ones a limit keeps;
  - embedding metadata comes back by key;
  - the earliest chat import is returned for a content hash;
  - every id list from the import ledger comes back sorted.

### Tests
- A differential test runs every vector and import-ledger method against SQLite and the core, and requires identical answers.

## 2026-09-27 — Curation and promotions on the engine core, built dark (ADR-0023, core PR 3c)

### Added
- The engine's memories core gains the promotions provenance table. `Promotions` and `Curation` use the core when it is present, for every read and write. This covers:
  - capture, normalization and maintenance queues;
  - contradiction pairs;
  - fact groups;
  - ready scenarios;
  - persona statements.

### Changed
- Several orders that were unspecified are now fixed, breaking ties by id:
  - a capture's rows;
  - the tags taken for a capture;
  - the undecomposed and unnormalized queues;
  - the entity fact groups and the ids within each group;
  - scenarios, statements and provenance lists.

### Tests
- A differential test runs every curation and promotion method against SQLite and the core, and requires identical answers.

## 2026-09-27 — Associations and the sync feed on the engine core, built dark (ADR-0023, core PR 3b)

### Added
- The engine's memories core now holds memory associations. When the core is present, `Related` uses it for bumping pairs, relatives through shared entities, the document window and co-retrieval.
- When the core is present, `SyncFeed` serves all four pull feeds and the graph counts from it.
- `Related::unlink_memory`, which removes a memory's associations when the memory is deleted.

### Changed
- The document window and co-retrieval now return tied results in id order. Before, the order of ties was unspecified.

### Tests
- A differential test runs associations, expansion reads and every sync feed page against SQLite and the core, and requires identical results.

## 2026-09-27 — Entities, relations and mentions on the engine core, built dark (ADR-0023, core PR 3a)

### Added
- The engine's memories core gains the knowledge graph: entities, mention links and relations. `Entities` uses them when the core is present.
- On the core, each graph write commits in one journal batch with its sync outbox entry. The backfill takes entities and links from the core.
- `Entities::unlink_memory`, which removes a memory's mention links when the memory is deleted.
- `Memories::unannotated_page`, the batch of memories still awaiting extraction.

### Changed
- Results that tie now come back in id order instead of an unspecified order. This applies to:
  - the mention-ranked entity page;
  - memories linked to an entity;
  - facts naming an entity;
  - relations touching an entity;
  - the unannotated batch.

### Tests
- A differential test runs every graph operation with sync on against SQLite and the core. It requires identical reads, queued outbox payloads and backfill.

## 2026-09-27 — Stats counts on the engine core, built dark (ADR-0023, core PR 2d)

### Added
- `StoreStats` counts memories on the engine's memories core when it is present. This covers:
  - live memories;
  - counts by category, source and tag;
  - totals and tombstones;
  - all memories by category;
  - the shareable digest;
  - the recent list.

  The chat-import count and the storage figures stay on SQLite.

### Changed
- Memories in the digest's newest-first list that share a creation time now come in descending id order.

### Tests
- A differential test runs every count against SQLite and the core, and requires identical answers.

## 2026-09-27 — Reminders, feedback and history on the engine core, built dark (ADR-0023, core PR 2c)

### Added
- The engine's memories core gains the `reminder_deliveries` and `memory_feedback` tables.
- `Reminders`, `Feedback` and `Revisions` use the core when it is present, for every read or write of memories, deliveries or feedback.
- `Feedback::delete_for` removes a memory's feedback events, which is part of deleting a memory.

### Changed
- Ties now break by id where the order was unspecified:
  - reminders with the same `remind_at`;
  - review candidates with the same weight and last access.
- A memory's feedback events now list oldest first.

### Tests
- Differential tests run reminders, feedback and history against SQLite and the core, and require identical answers. They cover:
  - reminder windows and deliveries;
  - rescheduled and cleared reminders;
  - the review queue;
  - refused feedback ids and signals;
  - importance;
  - deleting feedback;
  - reverts.

## 2026-09-27 — Search on the engine core, built dark (ADR-0023, core PR 2b)

### Added
- `Memories::keyword_hits` (with a `KeywordFilter`), `Memories::keyword_page` (with a `PageFilter` and an optional `EntityScope`), and `Memories::sensitive_ids`. Each uses the engine's memories core and its full-text index when present, and SQLite otherwise.

### Changed
- The keyword half of search and paginated search go through the repository instead of building SQL inline.
- Search results with equal BM25 scores now come in id order, where SQLite left their order unspecified. In a search with no terms, memories created at the same instant come in descending id order.

### Tests
- A differential test runs one corpus through FTS5 and the engine core. It covers ranked hits and scores, the category, sensitivity and vitality filters, limits, paging, tags, the entity scope, and superseded and deleted memories. It requires identical results.

## 2026-09-27 — Get, list and field edits on the engine core, built dark (ADR-0023, core PR 2a)

### Added
- New `Memories` methods: `get_live`, `live_category`, `list_page` with a `ListFilter`, `apply_edit` with a `MemoryEdit`, `delete_live` and `of_type_page`. Each uses the engine's memories core when it is present, and SQLite otherwise.

### Changed
- These now go through the repository instead of inline SQL: getting, listing, updating, deleting, bulk tagging, annotating and reclassifying memories, and the unclassified batch. Behaviour on SQLite is unchanged. Update, bulk tag, annotate and reclassify share one `MemoryEdit`, so their writes can't drift apart.

### Tests
- A differential test runs listings, edits, tombstones, hard deletes and the unclassified batch against SQLite and the core, and requires identical answers. It covers filters, sensitivity, paging, tie order and 500-character snippets of multi-byte text.

## 2026-09-27 — Memory writes on the engine, built dark (ADR-0023, core PR 1)

### Added
- With the `engine-store` feature, the engine tables can hold the memories core: memories, the sync outbox, its send markers and the sync flags, plus a full-text index and a tag index rebuilt from the memories at open. Nothing opens the core yet except its own tests. A running node, and the engine CI leg, keep these tables on SQLite until the switch-on PR.
- On the core, a memory write and the outbox entry recording it commit as one journal batch, the first cross-store batches. The journal replays an unapplied batch at the next open. After a batch fails part-way, the tables refuse further writes until reopened.
- `Memories`, `Outbox` and `SyncState`'s flags and sends use the core when it is present. The graph's outbox entries are queued into it from the SQLite rows.

### Changed
- The engine journal now replays core batches at open instead of refusing every non-empty batch. It still refuses changes to a store it does not know, and tables opened without the core refuse core changes.

### Tests
- A differential test runs every `Memories` write with sync on, against SQLite and the core. It requires identical rows, reads, counts and outbox payloads. The memories, outbox and sync-flag repository tests also run on both.
- Engine tests cover:
  - the derived indexes through update and delete;
  - the outbox gate;
  - a failed edit;
  - `json_each`'s tag semantics;
  - `json_set`'s ingest marker;
  - reopening, with outbox ids still rising;
  - replaying a batch left in the journal;
  - refusing core batches without the core.
- Lock re-acquire races with a forked sibling test are fixed: the daemon endpoint lock, the hub copy reopen, and the engine reopen tests now retry while the lock reads as held.

## 2026-09-27 — The wiki on the engine (ADR-0023, phase 4h)

### Added
- With the `engine-store` feature and engine tables present, the wiki's pages, links and metadata live in the engine, and wiki search runs on the engine's full-text index, rebuilt from the pages at open. Search results, their order and their snippets match FTS5's.
- `fts::query_phrases` and `fts::match_expression`: a query's search phrases, and the FTS5 expression built from them. `sanitize_fts_query` is now the two together. `WikiIndex::search` takes phrases rather than an FTS5 expression.
- `WikiIndex::link_count`.

### Tests
- The wiki repository's tests run on both backends, including listing orders and duplicate links. A differential test runs one corpus through FTS5 and the engine and requires identical hits and snippets. An engine test covers rebuilding the search index at open.

## 2026-09-27 — Memory revisions on the engine (ADR-0023, phase 4g)

### Added
- With the `engine-store` feature and engine tables present, memory revisions live in the engine, with ids from the journal's durable sequence. Listing, reverting by id, and the rule that a revision id from another memory is not found all behave as on SQLite.

### Tests
- A new repository test runs on both backends: revisions list newest first, edits in the same clock tick list in write order, limits apply, and a revision is only found under its own memory. An engine test covers ids and rows across a reopen. The reminders test counts revisions through `history()` instead of SQL.

## 2026-09-27 — Analytics snapshots on the engine, with journal-backed ids (ADR-0023, phase 4f)

### Added
- With the `engine-store` feature, the engine tables open the redo journal (`node.journal`) and use its durable sequences for integer ids. An id is made durable before the record that uses it is written, so a crash leaves a gap rather than a reissued id. A journal holding changes this build cannot apply is refused at open.
- Analytics snapshots live in the engine when engine tables are present. `snapshot_on` uses the UTC day of `captured_at`, as SQLite's `date()` does.

### Tests
- Snapshot storage runs on both backends, including a capture east of UTC that belongs to the previous day. Engine tests cover ids rising across a reopen and the refused journal. The analytics integration test plants its series through the repository; the malformed-value test stays on an on-disk (SQLite) database, since only SQL can plant one.

## 2026-09-27 — Sync cursors on the engine (ADR-0023, phase 4e)

### Added
- With the `engine-store` feature and engine tables present, `sync_log` (each remote's pull cursors and liveness stamps) lives in the engine. The other sync bookkeeping, `sync_flags` and `sync_sends`, stays on SQLite for now.
- `SyncState::remote_row` and `SyncState::put_remote_row`, a whole-row read and write over the new `SyncLogRow`, whose `new` holds the schema's defaults.

### Tests
- The sync-state repository's cursor tests run on both backends, and a new test covers whole-row round trips and default rows. The sync integration tests seed and inspect `sync_log` through the repository, so the engine CI leg covers them.

## 2026-09-27 — Background threads share the engine tables (ADR-0023, phase 4d)

### Changed
- The scheduler, folder watcher, promotion nudge, sync worker and sync peer server reopen the store through a `SecondarySource`: their own SQLite connection, as before, plus the database's engine tables, shared rather than dropped. `Database::secondary_source()` and `Store::secondary_source()` provide one. `SyncWorker::from_env`, `scheduler::start_scheduler` and `promotion::start_nudge` take a `SecondarySource` instead of a path.
- The dbs and mempalace importers keep the engine tables inside their own SQLite transaction (`Store::sharing_engine`).
- No behaviour changes in default builds: without `engine-store` a `SecondarySource` is just the path.

### Tests
- A thread's store and an importer's transaction store see the same engine tables as the main store, in both directions.

## 2026-09-27 — Import archives on the engine (ADR-0023, phase 4c)

### Added
- With the `engine-store` feature and engine tables present, raw-transcript archives and their per-memory spans live in the engine. The repository behaves as on SQLite: recording again replaces, removing an import takes its spans, a span without an archive has no source, and shared blobs are counted by hash.
- `Archives::span_count`, so callers and tests can count spans without SQL.

### Tests
- The archive repository's unit tests run on both backends. The archive integration tests use an in-memory database and repository reads, so the engine CI leg covers them.

## 2026-09-27 — Saved searches on the engine (ADR-0023, phase 4b)

### Added
- The `engine-store` feature of `remind_me_core` (off by default): `db::engine::EngineTables`, the engine stores for the table groups moved so far, locked by `node.lock` in their directory. With the feature on, `REMIND_ME_STORE=engine` makes `Database::open_in_memory()` keep those groups on temporary engine tables. On-disk databases stay on SQLite until the copy tool lands.
- Saved searches and their seen-memory rows are the first group with an engine implementation. The repository behaves identically on both backends: a name in use is refused, the first sighting is kept, and a delete takes the seen rows with it.
- `StoreError::Engine`, for failures the engine reports.

### Fixed
- `remind-me-checks.yml` parses again. A half-deleted header comment had broken it since the phase 0 change, so the plugin.json version check had not run.

### Tests
- The saved-search repository's unit tests run every case on SQLite and, with the feature, on the engine. Engine tests cover reopening, the directory lock, id collisions and temp-dir cleanup. A new CI leg runs the whole core suite with `REMIND_ME_STORE=engine`.

## 2026-09-27 — The store seam (ADR-0023, phase 4a)

### Changed
- Callers in `remind_me_core`, `remind_me_mcp`, `remind_me_api`, the CLI and `remind_me_remote` take a `db::Store` handle instead of a `rusqlite::Connection`. Repositories return `db::Result`, whose error is the backend-neutral `db::StoreError`. `Database::conn()` is now `Database::store()`, and `Store::sqlite()` is the escape hatch for schema code and tests. SQLite is still the only backend; behaviour is unchanged. This is the seam the engine-backed store plugs into, one table group at a time.

### Tests
- Existing suites were moved onto `Store` without changing their assertions. New unit tests pin `NotFound` to SQLite's message and check the borrowed-connection path.

## 2026-09-27 — Engine full-text index matching FTS5 (ADR-0023, phase 3b)

### Added
- `rusty_multimodal_db_engine::fulltext`: an in-memory full-text index that tokenizes, matches, scores and writes snippets exactly as SQLite FTS5 does for the node's queries, so its keyword search survives the move off SQLite unchanged. The `unicode61` tables are generated from the bundled SQLite (`scripts/gen_unicode61_tables.py`).

### Tests
- A differential suite runs a seeded corpus and 600 queries through FTS5 and the index: same rows, same order, scores within 1e-9, identical snippets. A test pins the tokenizer tables to the linked SQLite version.

## 2026-09-27 — Engine journal, sequences and directory lock (ADR-0023, phase 3a)

### Added
- `rusty_multimodal_db_engine::journal`: a redo journal that makes a batch across several engine stores crash-atomic, and durable named sequence counters. The node will write a memory, its tags and its outbox entry through it (phase 4).
- `rusty_multimodal_db_engine::dir_lock`: the data-directory lock, moved from the hub into the engine so the node daemon takes the same one.

### Changed
- The hub takes its directory lock from the engine. Same file (`hub.lock`), same error message; behaviour is unchanged.

### Tests
- Journal unit tests: replay order, checkpoint, sequences across reopen and checkpoint, every torn-tail cut, a zeroed last entry, corruption before the last entry, foreign files and versions. Integration tests over two real engine stores for crash-atomicity, idempotent replay and never-reissued outbox ids.

## 2026-09-26 — The store daemon, opt-in (ADR-0023, phase 2a)

### Added
- **`rusty-remind-me daemon`**: one process owns the store, and MCP sessions, CLI commands, `api` and `remote` become its clients over loopback. It is on only with `REMIND_ME_DAEMON=1`; the first client starts it. `daemon status` and `daemon stop` manage it.
- The reminder scheduler, folder watcher, promotion nudge and sync worker run once in the daemon, not in every long-lived process. When configured, the webhook and sync-peer listeners run once too, where before every MCP session tried to bind the same port.

### Changed
- `REMIND_ME_CLIENT`, `REMIND_ME_DEFAULT_RESPONSE_FORMAT`, `REMIND_ME_TOOL_PROFILE` and the MCP handshake's client identity are per connection on the daemon, so one client never takes on another's.
- A client whose other `REMIND_ME_*` settings differ from the running daemon's, or that is a different build, says why on stderr and opens the store in-process as before. Nothing changes silently.
- With the daemon off (the default), behaviour is unchanged.

### Tests
- The handshake, refusals, sessions, fingerprint and endpoint files are unit-tested. End-to-end tests run the real binary: CLI output through the daemon is byte-identical to in-process, a mismatched client falls back and names the setting, MCP over stdio records its own session's client, and the dashboard API is relayed.

## 2026-09-26 — The last store reads move into db:: (ADR-0023, phase 1, step 8a)

### Changed
- **No SQL against the node's store is left outside `db::`.** Expansion's reads and association writes (`db::related`), the peer server's pull feeds and counts (`db::sync_feed`), the digest, vitality report, code-reference scan, export, sync status and reconcile reads moved into repositories. `db::database_path` replaces six copies of `PRAGMA database_list`.
- The only remaining SQL outside `db::` reads the foreign SQLite files the dbs and mempalace importers take in. Behaviour is unchanged.
- ADR-0023: step 8b (a store handle replacing `&Connection`) moves to phase 4, where the engine-backed `NodeStore` gives it a second implementation. Phase 1 is complete.

### Tests
- New repository test: a co-retrieval pair is read from either side and its weight is capped.
- The core, API, MCP, CLI and remote suites pass unchanged.

## 2026-09-26 — No more SQLite triggers; schema v31 (ADR-0023, phase 1, step 7)

### Breaking
- **Schema version 31.**
  - The fifteen triggers that maintained the full-text indexes, the tag index and the sync outbox are gone, and opening an older database drops them.
  - `db::derived` does their work in the same savepoint as each write, so a failed write leaves the indexes as they were.
  - A write made with raw SQL outside `db::` is no longer indexed or queued; `db::derived::rebuild_indexes` rebuilds the indexes from the rows.
- **Synced records are no longer queued at all.** Before, the triggers queued them and the apply marked them sent. `sync_outbox` no longer holds sent echo rows, and `Outbox::high_water`/`suppress_echo` are removed.
- `Entities::link` and `Entities::insert_relation_or_ignore` take an `Origin`.
- `schema_triggers.sql` is removed. The v30 triggers are kept as a test fixture (`tests/fixtures/schema_v30_triggers.sql`).

### Unchanged
- Outbox payloads keep the triggers' shape exactly: SQLite's `json_object` over the same columns, with tags and metadata as JSON text and `sensitive` as 0 or 1. Peers and the hub need no change.
- Access tracking still queues nothing, and a local edit queues exactly one row.

### Tests
- New `db::derived` tests:
  - the index and tags follow a memory through insert, update and delete;
  - only local edits that move `updated_at` are queued, and nothing is queued with sync off;
  - a failed write leaves the index as it was;
  - the payload keeps the trigger shape, all 28 keys.
- Updated tests:
  - the stale-trigger test now installs the v30 outbox triggers and checks that reopening drops them, so an edit is queued once;
  - the v19 migration test checks that its triggers are gone;
  - the echo test checks that an applied record queues nothing while local edits stay queued.
- Fixtures that plant rows with raw SQL rebuild the indexes. The core, API, MCP, CLI and remote suites pass.

## 2026-09-26 — Vectors are keyed by memory id; schema v30 (ADR-0023, phase 1, step 4)

### Breaking
- **Schema version 30.** `vec_chunks` is now `(memory_id, chunk_ix, embedding)`, keyed by memory id rather than `memories.rowid`, and `vec_embeddings` is gone.
  - Opening a v29 database moves every chunk across, inside one savepoint, after the usual pre-migration backup. Chunks whose memory no longer exists are dropped.
  - Nothing needs re-embedding.
- **A database from a newer build is refused.** Before, an older build would have reshaped it back to its own schema; now it names the version and asks for an upgrade. An older build of this crate opening a v30 database fails when it tries to rebuild `vec_chunks`, which leaves the database as it was.
- **The optional ANN index must be rebuilt** (`--features ann`). Its manifest now keys vectors by memory id. An older manifest reads as unusable, so search uses the exact full scan until the index is rebuilt.
- `sync::ApplyOutcome::Applied` no longer carries a rowid.

### Changed
- Every vector statement lives in `db::vectors::Vectors`: storing, deleting, the semantic scan, the reindex list, consolidation's candidates and `embedding_meta`.

### Tests
- New migration tests build the v29 vector layout by hand, then check that opening it keeps every chunk under its memory id, drops the orphan, runs once, and that a newer stamp is refused and left untouched.
- The vector, ANN (with and without `--features ann`), consolidation and schema tests now seed the v30 table. The core, API, MCP and CLI suites pass.

## 2026-09-26 — The sync outbox goes behind db::outbox (ADR-0023, phase 1, step 6)

### Changed
- **`db::outbox::Outbox` now holds every statement against `sync_outbox` and `sync_sends`:** push batches, pending counts, pruning, the clear and backfill when sync is toggled, and echo suppression. Echo suppression works as before; it becomes a flag on the write once the triggers move (step 7). Behaviour is unchanged.

### Tests
- New repository tests: echo suppression touches only the key's rows above the mark; pending counts rows with no send to the remote; pruning drops old and sent rows and their send markers.
- The core, API, MCP and CLI suites pass unchanged.

## 2026-09-26 — Curation queue reads go behind db::curation (ADR-0023, phase 1, step 5c)

### Changed
- **`db::curation::Curation` now holds every statement `capture.rs`, `normalize.rs`, `maintenance.rs` and `contradictions.rs` ran:** the decomposition and normalization backlogs, capture lookups, the maintenance counts, and contradiction pairs. Behaviour is unchanged.

### Tests
- New repository tests: a capture leaves the backlog once a fact names it, and an import once it is normalized, with the batch count and the maintenance count agreeing each time; contradiction pairs page by keyset and respect the fan-out ceiling.
- The core, API, MCP and CLI suites pass unchanged.

## 2026-09-26 — Import bookkeeping goes behind db:: (ADR-0023, phase 1, step 5b)

### Changed
- **`db::archives::Archives`** now holds every statement against `import_archives` and `import_archive_spans`, and creates them at open. `archive::ensure_schema` is gone.
- **`db::imports::ImportLedger`** now holds every statement against `chat_imports`, `dbs_imports` and `mempalace_imports` from the importers and `undo_import`, including the undo's per-kind memory queries.
- Reading the foreign SQLite files the dbs and mempalace importers take in stays with them. Behaviour is unchanged.

### Tests
- New repository tests: a chat import is forgotten only once nothing of it is left; a dbs rerun replaces the tracked memory; a recorded drawer is not re-recorded; removing an archive takes its spans and leaves a shared blob counted.
- The core, API, MCP and CLI suites pass unchanged.

## 2026-09-26 — Promotion's storage goes behind db::promotions (ADR-0023, phase 1, step 5a)

### Changed
- **Every statement `promotion.rs` ran now lives in `db::promotions::Promotions`.** That covers the candidate queries and counts for all three rungs, source checks, duplicate detection, provenance, and the persona and demoted listings. The `promotions` table is created by `db::promotions::ensure_table`; `promotion::ensure_schema` is gone. Behaviour is unchanged.

### Tests
- New repository tests: surviving sources count only live, unsuperseded sources; a superseded source is unusable.
- The core suite passes unchanged.

## 2026-09-26 — The wiki index goes behind db::wiki (ADR-0023, phase 1, step 3)

### Changed
- **Every statement against `wiki_pages`, `wiki_links`, `wiki_meta` and `wiki_fts` now lives in `db::wiki::WikiIndex`.** `wiki.rs` and `wiki_fs.rs` keep the rules: files are the source of truth, reserved slugs, reconcile, the load budget and the compile watermark. The compile brief's reads of new memories moved to `db::memories`.
- `delete_wiki_page` now also clears the deleted page's outgoing links, as the file-backed delete already did.

### Tests
- New repository tests: an unbacked write keeps the cached mtime and a new one starts at 0; removing a page takes its links and reports a missing page; `wiki_meta` round-trips and overwrites.
- The core, API, MCP and CLI suites pass unchanged.

## 2026-09-26 — The knowledge graph's storage goes behind db::entities (ADR-0023, phase 1, step 2)

### Changed
- **Every statement against `entities`, `entity_relations` and `memory_entities` from `entity.rs` and `sync/graph.rs` now lives in `db::entities::Entities`.** That covers lookups, upserts, mention links, relations, the traversal's edge query, id renormalisation and sync apply. Nothing outside `db::` writes to the graph tables or to `memories` now. Behaviour is unchanged.

### Tests
- New repository tests: a synced entity overwrite keeps `created_at`; repointing drops a link the target already has; a traversal step from no entities is empty.
- The core, API, MCP and CLI suites pass unchanged.

## 2026-09-26 — Memory writes go through one repository (ADR-0023, phase 1, step 1)

### Changed
- **Every write to `memories` now lives in `db::`.** `db::memories::Memories` holds the inserts, the sync upsert and the field updates that capture, skeletons, promotion, normalization, consolidation, the importers, the watcher, the webhook, access tracking and sync apply used to write inline. A new row is a `NewMemory`, whose defaults are the schema's. This is the groundwork for moving the FTS, tag and outbox triggers into Rust (step 7).
- A normalized memory's tags, copied from its source, are re-serialized rather than copied as text. They read the same.

### Tests
- New repository tests: `NewMemory::new` matches the schema default of every column; `insert` refuses a taken id and `insert_or_ignore` reports it; a synced overwrite keeps `created_at`, `doc_id` and `chunk_index`; tags that are not an array read as none; access inputs skip unknown ids.
- The core, API, MCP and CLI suites pass unchanged.

## 2026-09-26 — The Python remind_me is retired (ADR-0023, phase 0)

### Changed
- **The schema files are hand-owned.** `schema_{tables,indexes,triggers}.sql` were dumps of the Python remind_me's schema, and CI failed when they drifted from it. With Python retired, they are edited by hand, and a change to them is a schema change (`db/migrations.rs`). `SCHEMA_VERSION` stays 29 and is now this crate's own number.
- **ARCHITECTURE.md Tenet 3 is replaced.** "Data Parity with `remind-me`" (an identical v29 SQLite file the Python server could open) becomes "Wire compatibility, not file sharing": the node keeps the MCP tool signatures and the sync protocol, and no longer promises a file the Python server can read. §5 now says where the schema lives and lists the objects this crate adds.
- **Docs:** the README's substitution section becomes "Coming from the Python `remind_me`", a one-way move. `docs/CUTOVER.md` and `gap-analysis.md` are marked historical. ADR-0007's regeneration half is superseded.

### Removed
- The `schema-drift` CI job, its weekly schedule, and `scripts/check_schema_drift.sh`, `scripts/check_schema_regen_drift.sh` and `scripts/regenerate_schema.py`. The plugin-version check stays.

### Fixed
- **`configure_mcp.py` and `configure_mcp.ps1` pointed clients at an empty database.** Their default path was not the one the server uses; both now default to `~/.remind-me/memory.db`.

## 2026-09-26 — The hub's Postgres and SQLite stores are removed

### Breaking
- **The hub stores its data only in the embedded engine** (ADR-0021, phase 3). A hub configured with `DATABASE_URL` or `REMIND_ME_HUB_DB_PATH` now refuses to start, even beside `REMIND_ME_HUB_DATA_DIR`. It prints the copy that moves its store over, so it never comes up empty in front of data that was not copied.
  - This lands in the same release as the engine default, not one later as ADR-0021 first planned. The ADR's decision 6 is amended.
- **Moving an existing hub over:**
  - A `setup.sh` hub: run `setup.sh migrate`. It builds the new image, checks every row can be copied while the hub still runs, stops the hub, copies the store with every `hub_seq` kept, rewrites `hub.env` (keeping the old one as `hub.env.pre-engine`), installs the one-container unit, and starts the hub. The old Postgres container or SQLite file is left for you to remove. `--drop-invalid` copies past rows the engine cannot store.
  - Anything else: run `rusty-remind-me-hub-copy`, then replace the old variable with `REMIND_ME_HUB_DATA_DIR`. The crate README has the steps; `deploy/fly.toml` has Fly's.
- **`setup.sh`:** `--postgres` and `--sqlite` are gone. `install` and `update` refuse a hub still on a retired store and point at `migrate`. `restore <dump.sql>` now loads the dump into a throwaway Postgres container and copies it onto the engine; a hub that already holds memories needs `--force`, and the data it replaces is moved aside, not deleted.
- **Deploy templates are engine-only.**
  - Removed: the Postgres Quadlet units and network, the Postgres and SQLite Compose files, and the Postgres and SQLite env examples.
  - Renamed to the plain names: `remind-me-hub.container` (was `remind-me-hub-standalone.container`), `docker-compose.yml` (was `docker-compose.engine.yml`), `hub.env.example` (was `hub-engine.env.example`).
  - `fly.toml` mounts a Fly Volume instead of attaching Fly Postgres. Railway takes a volume and two variables, set in its dashboard (`deploy/README.md`).
- **Cargo features:** `postgres-store` and `multimodal-store` are gone; the engine is always built. `postgres-import`, on by default, is the only feature left and gates the copy tool's Postgres reader.
- **`HubStore::migrate` is gone.** The engine has nothing to migrate, so the hub's 120-second startup wait for a database went with it. `REMIND_ME_HUB_STATEMENT_TIMEOUT_MS` no longer does anything.

### Unchanged
- The wire protocol. Nodes need no change.
- `rusty-remind-me-hub-copy` reads both old stores in this release and later ones, so a hub that migrates late is not stranded.

### Tests
- Before the stores went, their answers and databases were recorded (`remind_me_hub/tests/fixtures`, from `main` at `72299199d`). They replace the differential test:
  - the engine must give the SQLite store's answer to every read of the shared script, before and after a tombstone compaction and after a reopen;
  - the copy tests rebuild SQLite and Postgres hubs from those stores' own dumps, gap-ridden `hub_seq`s and the Python hub's legacy schema included, and hold each copy to the store's recorded answers.
- Breaking the engine's "a win keeps the first `created_at`" rule fails the recorded check.
- The concurrent `since_seq` puller test moved from the Postgres suite to the engine, which had no equivalent.
- The route suite now forwards `apply_records`, so it exercises the engine's batched push path rather than the one-by-one default.
- The node's `MockHub` (`remind_me_core/tests/support`) runs on the engine.
- New `hub_startup_test.rs` runs the binary: `DATABASE_URL` or `REMIND_ME_HUB_DB_PATH` refuses start and names the copy, even beside a data directory, and creates nothing.

### Provenance

The image was built with Docker 29 from the monorepo root and run end to end. A SQLite hub rebuilt from the recorded dump was:
- refused by the hub (`REMIND_ME_HUB_DB_PATH` set);
- copied by the tool inside the image (7 memories, highest `hub_seq` 8);
- served from the engine: `--health-check` passed, `/count` matched, and the next push got `hub_seq` 9.

`setup.sh` was run against stubbed Podman, systemd and curl:
- a fresh install gets the engine;
- `--postgres` and `--sqlite` are refused, pointing at `migrate`;
- `install` and `update` refuse a Postgres `hub.env`, and `status` warns;
- `migrate` stops nothing when the pre-copy check finds rows it cannot copy;
- `migrate` of a Postgres hub rewrites `hub.env` (both files kept at mode 600) and keeps the installed unit's `PublishPort`;
- `migrate --drop-invalid` of a SQLite hub skips the check;
- `migrate` of an engine hub is refused;
- `restore` loads through a throwaway container and swaps the copy in.

`docker compose config` resolves the Compose file's build context to the monorepo root.

## 2026-09-25 — The engine hub applies a push under one sync per chunk

### Changed
- **`/sync/push` on the embedded engine is about 13 times faster for batched pushes.**
  - The store applies a push in chunks of 64 records, each under one `fsync` per table rather than one per record (the engine's new `GroupCommit`).
  - In `examples/pull_latency.rs` with 4 pushers sending 100 records each, it went from 1327 to 17 040 records/s. SQLite managed 2780.
  - Pull p99 stayed at 11 ms.
  - A node's first full sync of 20 000 memories now spends about a second in the store, not 20.
- `HubStore` gains `apply_records`, which the push route calls once per request. The SQL stores keep the default, record by record, so their behaviour is unchanged.
- Each record is still isolated. A refused id or an LWW loss affects only its own outcome.

### Fixed
- **After a failed `fsync`, the engine store now refuses every write, and `/health` fails, until the hub restarts.** A failed sync leaves the chunk it covered applied in memory but possibly not on disk. Acknowledging later writes on top of that could lose them in a crash. The whole chunk is reported `failed`, so senders retry it.

- **A write pause at each power of two of rows, cut from up to a second to tens of milliseconds.**
  - The engine's record map regrows in one step under the write lock. With each ~800-byte memory held inline, that copied every row, and the lock hold reached 170–370 ms at 115 000 memories. Pulls behind it waited up to 1 s once under benchmark load.
  - The engine now boxes its records. The hold is under 10 ms at 115 000 memories and 37 ms at 229 000.
  - The pause was not new: the benchmark had never grown a hub that large before.

`examples/pull_latency.rs` gains a `BATCH` argument.

## 2026-09-25 — The embedded engine becomes the hub's default store; hub images build again

### Changed
- **A new hub runs on the embedded engine** (ADR-0021, phase 3).
  - `setup.sh install` sets up one container with a data directory and no database server. Pass `--postgres` or `--sqlite` for the other stores.
  - `remind_me_hub` builds the engine and the copy tool by default.
  - `deploy/docker-compose.engine.yml` and `hub-engine.env.example` are new.
  - The single-container quadlet is renamed `remind-me-hub-standalone.container`, since it now serves either the engine or SQLite.
- **Existing hubs are not switched.**
  - `setup.sh` keeps the store an existing `~/remind-me-hub/hub.env` names, and refuses a flag that contradicts it.
  - `docker-compose.yml`, Fly and Railway stay on Postgres.
  - To move a hub onto the engine, copy it with `rusty-remind-me-hub-copy`. The crate README has the steps.
- The Postgres and SQLite stores are still built in, and are removed in a later release.

### Fixed
- **The hub image had not built since the monorepo import.** The Containerfile, `setup.sh`, the Compose files, Fly and Railway all built from `crates/apps/rusty_remind_me`, which has no workspace `Cargo.toml` or `Cargo.lock`. They now build from the monorepo root, with a root `.dockerignore` and BuildKit cache mounts.
- **A Compose named volume came up root-owned**, so the hub (uid 10001) could not create its store. This affected the SQLite Compose file too. The image now creates `/data` owned by the hub user.
- **Missing binary:** the image and the release archives now ship `rusty-remind-me-hub-copy`.

### Provenance

The image was built with Docker 29 from the monorepo root and run end to end:
- the engine on a fresh named volume: push, `--health-check`, restart, count;
- a SQLite hub, then the copy tool inside the image, then the engine on the same volume (`hub_seq` 1 and 2 kept).

`setup.sh --dry-run` was run against stubbed Podman and systemd:
- a fresh install gets the engine;
- `--postgres` gets the Postgres units;
- an existing Postgres `hub.env` stays on Postgres without flags;
- a contradicting flag, both flags, a `hub.env` naming no store, and `restore` on an engine hub are each refused with a message.

`docker compose config` resolves all three Compose files' build context to the monorepo root.

## 2026-09-25 — The embedded-engine hub no longer starves pulls under push load

### Fixed
- **A pull could wait seconds behind queued pushes on the embedded-engine backend.** Every push holds the store's write lock through its `fsync`. `std`'s `RwLock` also lets a waiting writer go ahead of waiting readers. With four pushers, a pull's median wait was 10 s. Writers now queue on a mutex before asking for the lock, so a pull waits for at most one push. Pulls also copy their rows under the lock and build the JSON after releasing it.
- **Writes got slower as the store grew.** This was an engine bug: every insert read the whole insert log. It was fixed in `rusty_multimodal_db_engine`.

### Added
- **`examples/pull_latency.rs`**, the measurement ADR-0021 requires before the default switches. It preloads a hub, runs pushers against pullers, and prints push throughput and pull latency percentiles for SQLite and the engine. Run it with:

  ```sh
  cargo run --release -p remind_me_hub --features multimodal-store --example pull_latency
  ```

### Provenance

| 20k memories preloaded, 4 pushers, 2 pullers | SQLite | Engine before | Engine after |
|---|---|---|---|
| Pushes per second | 2534 | 259 | 1102 |
| Pull latency, p50 / p99 | 27 / 232 ms | 10 s / 10 s | 3.2 / 7.1 ms |

With one pusher, the engine manages 1893 pushes/s against SQLite's 828. The full table is in ADR-0021's phase 3 notes. All hub tests pass on every feature combination, including against Postgres.

## 2026-09-25 — rusty-remind-me-hub-copy: move a SQLite or Postgres hub onto the embedded engine

### Added
- **`rusty-remind-me-hub-copy`** (feature `multimodal-store`). Phase 3 of ADR-0021. It copies a SQLite hub (`--from-sqlite PATH`) or a Postgres hub (`--from-postgres`, which reads `DATABASE_URL`) into a new embedded-engine data directory.
- **Every `hub_seq` and `origin_node` is kept exactly**, so nodes carry on from their cursors. The next `hub_seq` starts above the highest the source ever issued. That can be above every remaining row. For Postgres it is the sequence's last value, and for SQLite the mark it keeps in `hub_meta`.
- **Rows the engine cannot store are listed, and nothing is written**: ids over 64 bytes or holding NUL, and rows that do not parse. `--check` lists them without writing; `--drop-invalid` copies everything else.
- **After writing, the tool reads every row back and compares it with the source.**
- **The source is only ever read.** SQLite is opened read-only. Postgres is read in one repeatable-read, read-only transaction. A legacy Python-hub database (`TIMESTAMPTZ` columns) is read as it stands, not migrated.
- **New feature `postgres-import`** for the Postgres reader. It is kept apart from `postgres-store` so it can outlive that store.

### Provenance

New tests:
- `tests/hub_copy_test.rs`. A copied SQLite hub answers every read of the shared differential script exactly as the source does, before and after a reopen. It covers refused and dropped ids, a source left byte-for-byte unchanged, a non-empty target, and the binary end to end.
- In `hub_postgres_test.rs`, two cases:
  - a Postgres hub with `hub_seq` gaps copies exactly, and the next write gets the same `hub_seq` on both;
  - a legacy database copies to exactly what the Postgres store's own in-place migration makes of it.
- In `hub_copy_test.rs`, a SQLite hub that compacted away its newest row: the copy's next write gets the same `hub_seq` as the source's. It failed (2 against 3) before the SQLite reader read `hub_meta`.
- A mutation check: when the copy ignores the sequence's high-water mark, the gap test fails.

## 2026-09-25 — The SQLite hub no longer reissues a `hub_seq` after tombstone compaction

### Fixed
- **A node pulling from a SQLite-backed hub could miss a memory written just after a tombstone compaction.** The SQLite store numbered each memory write `MAX(hub_seq)+1`. If `/admin/compact_tombstones` purged the row holding the highest `hub_seq`, the next write was given that same number again. A node whose `since_seq` cursor already sat on it resumes strictly after it, so it never pulled the new row, short of a `full` pull.
- The store now keeps the highest `hub_seq` it has issued in a one-row `hub_meta` table, written in the same transaction as each memory write and pinned again before compaction deletes anything. The next number is one past the larger of that mark and `MAX(hub_seq)`. Numbering is otherwise unchanged: an LWW loser still consumes no number.
- `migrate` creates the table and seeds it from the rows present, idempotently, so an existing hub is covered from its first start on this version. A number already reissued before the upgrade cannot be recovered; a node stuck behind one needs a `full` pull.
- The Postgres store (a real sequence) and the embedded-engine store (its seq floor file) were not affected.

### Provenance

New route-suite test `compacting_the_newest_tombstone_never_reissues_its_hub_seq` runs against SQLite and the engine store. It failed on SQLite before the fix (the node at cursor 2 pulled nothing) and passes after. Two SQLite unit tests cover an upgraded database without `hub_meta` and a repeated `migrate`. `cargo test -p remind_me_hub` passes with and without `multimodal-store`, and clippy with `-D warnings` is clean.

## 2026-09-25 — The hub gains a third storage backend: the embedded rusty_multimodal_db engine (preview)

### Added
- **`MultimodalHubStore`, behind the new `multimodal-store` feature (off by default).** Phase 2 of ADR-0021. Set `REMIND_ME_HUB_DATA_DIR` to run the hub on `rusty_multimodal_db`'s storage engine in-process: one data directory, no database server. Selecting more than one of `DATABASE_URL`, `REMIND_ME_HUB_DB_PATH` and `REMIND_ME_HUB_DATA_DIR` is a startup error, as is a variable for a backend the binary was built without.
- It answers every route as the SQLite store does. The differences: it refuses ids over 64 bytes or containing NUL (the record counts as `failed` and stays in the sender's outbox); it keeps the whole dataset in memory; pulls wait while a push is being written; it folds its insert logs hourly (`REMIND_ME_HUB_COMPACT_INTERVAL_SECS`) and on every `/admin/compact_tombstones`; and it locks its data directory against a second hub.
- `hub_seq` never repeats on this backend, even after a tombstone compaction deletes the row holding the highest one.

### Changed (tests and CI)
- The route suite (`tests/suite/routes.rs`) now runs once per backend that needs no server: SQLite, and the engine under `multimodal-store`.
- A shared differential script (`tests/suite/differential.rs`) replaces the Postgres-vs-SQLite check. It pushes ids that prefix each other, an id at the 64-byte cap, LWW wins and losses and tombstones, then walks every cursor a page at a time and compares every read. It runs SQLite against the engine with no server, and all three backends against Postgres in CI. A cursor walk that never advances now fails with a message instead of looping.
- The CI hub job also runs clippy and the tests with `multimodal-store`.
- `rusty_multimodal_db_engine` gains `tests/stacked_ordered.rs`, the phase-2 spike: three stacked sort orders page correctly through writes and a reopen.

Not the default, and no copy tool yet: an existing hub cannot move onto this backend until phase 3.

### Provenance

`cargo test -p remind_me_hub` passes with every feature combination (default, `multimodal-store`, `--no-default-features` with and without it), including against Postgres 16 with `REMIND_ME_HUB_REQUIRE_POSTGRES=1`. Clippy with `-D warnings` is clean on all four. Mutation checks: breaking the `created_at` rule, the `hub_seq` cursor, the keyset cursor or `exclude_node` in the engine store each fails the differential test.

## 2026-09-25 — ADR-0021: the hub's storage is to move to an embedded rusty_multimodal_db

### Added
- **`docs/adr/0021-hub-storage-moves-to-rusty-multimodal-db.md` (Proposed).** It records the plan to replace the hub's Postgres and SQLite stores with `rusty_multimodal_db`'s storage engine embedded in the hub process, with record types the hub owns. The node's own SQLite stays, because of Tenet 3 and the SQLite features it depends on.
- Planned in four phases: extract the engine to a libs crate; add a third `HubStore` backend tested alongside the other two; build a copy tool that preserves `hub_seq`, then switch the default and retire the old stores; later, a storage port in core.
- It also records the behaviour changes and costs: ids capped at 64 bytes, the whole dataset held in RAM, pushes that block pulls, scheduled compaction, and backups that copy the data directory.

Documentation only; no code or behaviour change.

## 2026-09-25 — v0.2.3: the Postgres hub no longer lets a node's pull skip rows

### Fixed
- **A node pulling from a Postgres-backed hub could silently miss memories pushed at the same time.** The hub numbers each memory write with `hub_seq` from `nextval()`, which Postgres assigns when the statement runs, but a row only becomes visible when its transaction commits. Two concurrent pushes could therefore commit out of order. A node that had already pulled seq 12 moved its cursor past 11, and when 11 committed a moment later, that node never pulled it, short of a full re-sync. In a test of 1200 concurrent pushes on 8 threads, a puller on the `since_seq` cursor (the one nodes use) missed 36 to 40 rows on every run.
- `apply_record` now takes a transaction-scoped advisory lock before assigning `hub_seq`, so memory writes commit in sequence order. That is the ordering the SQLite hub store already had, since it serialises writes; it missed no rows in the same test. Memory pushes to a Postgres hub are now applied one at a time.
- **If you run a Postgres hub:** a node that pulled while other nodes were pushing may be missing rows. Its next `full` pull re-fetches everything.
- Bumped to 0.2.3 (all six crates and `.claude-plugin/plugin.json`), so this ships as its own release.

### Provenance

New regression test `a_seq_puller_sees_every_row_under_concurrent_pushes` in `remind_me_hub/tests/hub_postgres_test.rs`, which CI runs against a real Postgres. Against Postgres 16 it skipped 37 of 1200 rows without the fix, and passed 5 runs out of 5 with it. All hub tests pass (80), and clippy with `-D warnings` on Rust 1.98 is clean.

## 2026-09-24 — Test binaries no longer segfault when a test changes an env var

### Fixed
- **Any test binary could crash with SIGSEGV when a test changed an environment variable.** Tests run on parallel threads. A core dump showed the crash was SQLite's one-time setup, which runs on the first connection a process opens and reads `SQLITE_TMPDIR`/`TMPDIR` with C `getenv`. That call takes no lock, and glibc's `setenv` on another thread can free the array it is walking. `image_import_test` hit this in CI twice.
- Every test-side env write (480 call sites across 64 files) now goes through `crate::test_env::set_var`/`remove_var`. The helper, in `remind_me_core/src/test_env.rs`, finishes SQLite's setup once per binary before its first write. After that SQLite never reads the environment again, so no test needs a lock merely to be safe from a write it never sees.
- A new `clippy.toml` at the product root disallows `std::env::set_var`/`remove_var`, so a direct call fails `clippy -D warnings`. CONTRIBUTING documents the rule.

Test-only: no product code or behaviour changes, so no version bump.

### Provenance

Reproduced the crash on the pre-fix `image_import_test` binary: it segfaulted on run 1214, and the core dump's faulting frame was `getenv("SQLITE_TMPDIR")` inside `sqlite3_initialize`, racing a concurrent `set_var`. The same pre-fix test, changed only to write through the helper, ran 3000 times with 0 segfaults, where about 7 would be expected at the old rate.

Also checked that no two library test modules write the same variable under different locks. The only shared one, `SYNC_SECRET_ENV`, already shares `sync`'s lock. Clippy with `-D warnings` on Rust 1.98 is clean for the default, combined-features and `cloud-backup` builds; a probe test calling `std::env::set_var` directly is rejected.

Full suites on Rust 1.98: default features across all six crates 1950 passed, 0 failed; `remind_me_core` with `ann,ocr,rerank,local-embed,pdf` 1478 passed; with `cloud-backup` 1477 passed.

## 2026-09-24 — v0.2.2: the SessionStart hook survives an install path with a space in it

### Fixed
- **The `SessionStart` hook failed whenever the plugin was installed under a path containing a space.** `hooks/hooks.json` ran `${CLAUDE_PLUGIN_ROOT}/hooks/scripts/session-start.sh` unquoted, so the shell split the expanded path into several words and the hook exited 127 (`not found`) instead of injecting recent memories. The command is now double-quoted. `claude plugin validate` flagged it.
- **The hook's "not on PATH" hint named a path that no longer exists.** It suggested `cargo install --path crates/remind_me_cli`, which went stale with the move into the monorepo. It now names `crates/apps/rusty_remind_me/crates/remind_me_cli` from a rusty_mill checkout.

### Provenance

Ran the hook command through `sh -c` with `CLAUDE_PLUGIN_ROOT` set to a directory containing a space: the quoted form runs the script (exit 0), the previous form fails (exit 127). The script's fallback output still parses as JSON. `claude plugin validate` no longer reports the hooks warning. Bumped to 0.2.2 (all six crates and `.claude-plugin/plugin.json`), so this ships as its own release and installed plugins pick up the new hook.

## 2026-09-24 — v0.2.1: moved into the Rusty Mill monorepo

This product now lives in [`Rusty-Mill/rusty_mill`](https://github.com/Rusty-Mill/rusty_mill) at `crates/apps/rusty_remind_me`, imported with its full history via `git subtree`. `baileyrd/rusty_remind_me` is frozen at v0.2.0. The decision records are `docs/adr/0020` here and the monorepo's `docs/adr/0004`.

### Changed
- **Releases come from the monorepo, tagged `rusty-remind-me-vX.Y.Z`.** `.github/workflows/remind-me-release.yml` at the monorepo root builds the same four platform archives and the plugin archive, triggered by a version bump in any of the six crate manifests. v0.2.1 is the first; v0.2.0 and earlier stay on the standalone repository's Releases page.
- **The plugin marketplace moved to the monorepo root** (`claude plugin marketplace add Rusty-Mill/rusty_mill`, then `rusty-remind-me@rusty-mill`). The standalone repository's marketplace entry now uses a `git-subdir` source pointing at this directory, so existing `rusty-remind-me@rusty-remind-me` installs keep updating without doing anything.
- **`remind_me_self_update` rebuilds `-p rusty-remind-me -p remind_me_hub`, not `--workspace`.** At the monorepo root, `--workspace` is ~240 crates, several of which need system libraries this product never did.
- **`remind_me_check_update` counts only commits that touch this product.** In the monorepo, `main` moves for every crate; counting all of them would leave the update notice on permanently. Both layouts are recognised (`updater::product_dir`), so an old standalone clone still reports accurately.
- **Each crate carries a literal `version`**, since the monorepo's `[workspace.package]` belongs to other crates. `scripts/get_workspace_version.sh` now fails when the six disagree, the lockstep that inheritance used to guarantee, and `check_plugin_version.sh` runs it.
- **`rusqlite` 0.31 → 0.39 and `rmcp` 3.0.1 → 3.1.4**, forced by the shared `Cargo.lock`: `rusqlite`'s `links = "sqlite3"` allows one version per graph, and Cargo keeps one `rmcp` per semver-compatible range, where the rest of the workspace needs `^3.1`. One source change came from `rusqlite`: `recalibrate.rs` binds its `LIMIT` as a saturating `i64`, because `usize` lost `ToSql` in 0.32.
- **A session-free `2026-07-28` request without per-request `_meta` is now rejected** with `-32602` by `remind_me_remote`. `rmcp` 3.1 enforces the spec's requirement for `io.modelcontextprotocol/protocolVersion` and `clientCapabilities` on those requests. A conformant client already sends both; the six test fixtures that didn't were fixed, not the server. Session-based and pre-`2026-07-28` requests are unaffected.
- **No more `rust-toolchain.toml`.** CI builds with stable, like the rest of the monorepo; the 1.94 floor is unchanged. `scripts/configure_mcp.py`/`.ps1` now find `target/` at the Cargo workspace root, and the `.ps1` no longer hardcodes `C:\dev\rusty_remind_me`.

### Provenance

From the monorepo root, local rustc 1.94.1 (the floor), `RUSTFLAGS=-D warnings`: `cargo test --locked` over the six crates, 1950 passed / 0 failed across 144 test binaries; `cargo test --locked -p remind_me_hub --no-default-features` 73/73; `cargo clippy --locked --all-targets -- -D warnings` over the six, clean. The optional-feature legs and the Postgres leg were not run locally and are left to CI. Updater: five new tests (`product_dir` in both layouts and neither; in the monorepo layout, only commits under this product count, and unrelated ones alone are not an update), and the successful-build test's fixture is now a two-member workspace named after `BUILD_PACKAGES`. `scripts/check_schema_drift.sh` and `check_schema_regen_drift.sh` run from their new location: in parity at v29, no regen drift. `get_workspace_version.sh` checked against a copy with one crate bumped (exit 1, names the crate). `claude plugin validate` passes on the monorepo marketplace, the plugin directory, and the standalone repository's redirected marketplace. The rmcp cause was read out of `rmcp` 3.1.4's `handler/server.rs` (`missing_required_keys` for 2026-07-28) after capturing the actual 400 body, not inferred.

## 2026-09-06 — Every reply carries `resultType`, so a `2026-07-28` client can call a tool again

### Fixed
- **A client speaking MCP `2026-07-28` rejected every reply as malformed, and no tool could be called at all.** That revision made `resultType` a required member of every result — `"complete"` for an ordinary reply, `"input_required"` for a multi-round-trip interim one — and only a peer negotiated at an *earlier* revision is allowed to read an absent member as complete. This server has answered `initialize` with whatever `protocolVersion` the client asked for since the handshake was made dynamic, so a `2026-07-28` client was told it had that revision and then failed validation on the first `tools/call`. The symptom in a Claude Code session was every `remind_me_*` call, `search` and `add` included, failing with *"malformed result ... missing required resultType"*.
- **`McpServer::handle_request` now stamps `resultType: "complete"` on every reply that carries a `result` and does not already name one**, at the single point every reply passes through (`stamp_result_type`), rather than at the several hundred `json!` sites that build them. A JSON-RPC `error` reply has no `result` and is untouched; a future `input_required` reply keeps its own value. Stamped unconditionally rather than per negotiated version — the handler keeps no per-connection state, and a pre-`2026-07-28` peer ignores an unknown member, as every revision's forward-compatibility rule requires. The streamable-HTTP path in `remind_me_remote` deserializes the same JSON into `rmcp`'s result types, whose `result_type` is an `Option` that accepts the member, so it inherits the fix.

### Provenance

`cargo test -p remind_me_mcp --lib` 65/65 (one new: `every_result_carries_result_type_complete`, driving `initialize`, `ping`, `tools/list`, `resources/list`, `resources/read`, `prompts/list`, a `tools/call` that succeeds and one that returns `isError`, asserting `"complete"` on each, and that `no/such/method` still answers a bare JSON-RPC error; one adjusted: the caught-panic test's `ping` reply is now `{"resultType":"complete"}` rather than `{}`), `cargo test -p remind_me_remote` 67/67, `cargo clippy -p remind_me_mcp -p remind_me_remote --all-targets -- -D warnings` and `cargo fmt --all --check` clean on the pinned `1.97.0`. The required-member rule was read out of the `2026-07-28` specification's tools page (every `tools/call` and `tools/list` example carries `"resultType": "complete"`, including the `isError: true` one) and out of `rmcp` 3.0.1's own `model.rs` doc ("protocol version MUST include `resultType` in every result"), not inferred from the client's error text alone.

## 2026-08-16 — Three loose ends from the standards audit are closed

### Removed
- **The digest panel's 7d/30d/90d window selector.** `remind_me_digest`, the scheduled digest and this panel now all answer the same question, because the panel no longer asks a different one: `GET /api/digest` with no `since_days` uses `digest::DEFAULT_SINCE_DAYS`, the same default the tool uses. Three buttons and a piece of view state existed so the dashboard could disagree with the rest of the system about what "recent" means. Nothing else in the product offers that choice, and a surface that lets one client redefine a shared term is the kind of growth `PHILOSOPHY.md` warns about. The route still accepts `since_days` and clamps it — the parameter is not gone, only the UI insisting a reader pick one.

### Fixed
- **`routes.rs`'s wiki section cited a document that does not exist here.** It pointed at "SCHEMA.md's 'you are the disciplined maintainer' framing"; there is no `SCHEMA.md` in this repository and that phrase appears nowhere in it — it names the reference project, which a reader here cannot open. Now cites `wiki_fs::DEFAULT_SCHEMA`, seeded as the vault's `schema.md` on first read, and quotes the two rules it actually carries ("Distil, do not paste", "Revise in place"). Recorded as a loose end in `docs/adr/0019` and closed here.
- **`RELEASE_NOTES.md` was not in the order its own header promises.** #336's entry sat below #333's and #331's despite merging after both, because it was written against a base predating them and its patch anchored where that base put it. Moved into merge order; the entry's text is untouched. Verified as a pure reordering by sorting the file before and after the move and diffing -- identical, so no line was altered or lost in the process.

### Considered and deliberately not done
- **Three of the four dashboard surfaces flagged as over-reach survive review.** Re-read against the code rather than against the earlier critique: the **retitle warning** describes a real and non-obvious consequence — saving under a new title writes a *new* page and leaves `[[links]]` pointing at the old one — so removing it would trade a line of text for silent duplicate pages. The **maintainer-schema viewer** in the wiki editor is the only place the curation rules are reachable from the web UI at all, since generated pages are not content pages and do not appear in the page list; it is also lazy-loaded, so it costs nothing until opened. And the **reminder surfaces** are not four surfaces for one capability on inspection — they are a list view, an entry point from a card, and the form that entry point opens. The digest selector was the one that did not survive, and only it was removed.

### Provenance

`cargo test -p remind_me_api` (all 18 binaries, 210 tests), `cargo fmt --all --check` and `cargo clippy -p remind_me_api --all-targets -- -D warnings` all clean. Each dashboard file syntax-checked with `node --check`. The digest route's fallback was read out of `api_digest` (`int_query(req, "since_days", digest::DEFAULT_SINCE_DAYS)`) rather than assumed, so dropping the query parameter provably lands on the shared default rather than on zero.

## 2026-08-16 — Two decisions taken during this release are written down as ADRs

### Added
- **`docs/adr/0018`: the optional features stay inside `remind_me_core`, for now.** The CI work raised a question its fix did not answer — whether the crate layout was itself part of why CI was slow — and the analysis was done and then never recorded, which is a decision taken by omission. The answer is to leave them, because the 30m20s turned out to be cache-action overhead, incremental-compilation artifacts nothing read, and full debug info, all now fixed with the longest pole at ~10m30s. Filed with four expiry triggers rather than as a permanent excuse.
- **`docs/adr/0019`: the wiki became writable over HTTP.** Retroactive, and says so. #328 added `POST /api/wiki`, `DELETE /api/wiki/{slug}` and `POST /api/wiki/compile`, reversing a `routes.rs` note that said "there is deliberately no POST/PUT/DELETE here". The reasoning went into the module docs and this file but never into an ADR, so the decision lived only inside the change that made it. The distinction it records: "LLM-curated" describes who does the *synthesis*, which has not changed, and the read-only posture was incidentally withholding an editorial veto the vault's owner should have over their own notes.

### Changed
- **`ARCHITECTURE.md`'s route inventory is no longer a stale path list.** It enumerated routes predating #327 and #328, so it omitted reminders, the digest, subsystem status, saved searches and every wiki write route. Replaced with a list of families: the paragraph already declared `routes.rs`'s `ROUTES` table authoritative and said it would not duplicate it, then duplicated it anyway, which is how the two drifted apart. A family list conveys the same breadth and survives a route joining an existing group.
- **`ARCHITECTURE.md` gains the optional-adapter list** and names the concentration in `remind_me_core` — 6.3× the next-largest crate — as the workspace's main structural liability, both pointing at `0018`.

### A figure corrected rather than quietly improved
An earlier pass put the feature-gated share of `remind_me_core` at 7.5%. It is **5.4%** (1,919 of 35,415 lines); the old number counted all 941 lines of `embedder.rs` as optional when only the 148-line `onnx_backend` module is gated. The correction makes the imbalance sharper, not softer — that 5.4% forces the other 94.6% to recompile on each of the eight feature legs.

### Provenance

Every figure in `0018` was re-derived against the tree rather than carried over: `wc -l` per crate `src`, the seven gated module spans, and `grep -E "^use (crate|super)"` per module for the coupling claim — which is what established that five of the six standalone modules have no intra-crate imports at all. `0019`'s claims were read out of `slugify`, `RESERVED_SLUGS`, the `WIKI_*_MAX` constants and `remind_me_api`'s auth dispatch rather than recalled. The route families were checked exhaustively against all 33 distinct paths in the `ROUTES` table. Documentation only — no code, tests or CI touched.

## 2026-08-16 — The dashboard's single 1,664-line file is split into seven

### Changed
- **`crates/remind_me_api/src/dashboard/App.jsx` becomes `theme`, `api`, `stores`, `icons`, `components`, `forms` and `app`.** It had reached 1,664 lines and 41 top-level definitions holding the fetch layer, the icon set, every store, every form and the whole shell in one scope — failing `PHILOSOPHY.md`'s Modularity ("simple parts, clean interfaces") and its "each piece fits in one head" test. The largest file is now `app.jsx` at 582 lines.
- **A pure move.** Every line of the original is accounted for; the only reordering is the three shared style tokens (`iconBtn`, `inputSt`, `labelSt`), which move up beside the `theme`/`mono`/`sans` they are built from rather than sitting below the icon set they have nothing to do with. Verified by sorting both the original and the concatenated split and diffing: identical, and the same 41 top-level definitions.
- **`routes.rs` serves each file as its own `<script type="text/babel" data-file="...">` block** rather than one paste. Separate blocks rather than a concatenation so a syntax error or a runtime throw names the file it came from, instead of an offset into a 1,600-line document.

### Added
- **`the_dashboard_sources_are_served_in_dependency_order`** in `dashboard_test.rs`. There is no bundler here: the blocks share one global scope and run in document order, so a file may reference anything above it and nothing below it. That makes the order of `DASHBOARD_SOURCES` load-bearing in a way nothing else checked — reordering it would leave every test green and the page blank, because the failure is a `ReferenceError` in a browser the suite never opens. The test pins the order and additionally requires the `ReactDOM.createRoot` call to fall in the last block.

### Provenance

`cargo test -p remind_me_api` green (15 dashboard tests, including both endpoint-wiring guards, which independently confirm the served page still carries every endpoint literal across the split), plus `cargo fmt --all --check` and `cargo clippy -p remind_me_api --all-targets`. Each split file was syntax-checked with `node --check`, as was their concatenation. The page was then driven in Chromium against a seeded vault: all six views opened, and a reminder was set from a Browse card and read back in the Reminders view — a path crossing `stores`, `components`, `forms` and `app` — with no page errors.

## 2026-08-16 — CI caches dependencies instead of the whole target directory

### Changed
- **Every toolchain job in `.github/workflows/ci.yml` swaps `actions/cache` over `target/` for `Swatinem/rust-cache`** — `check`, `combined-features`, `hub`, `windows`, and each of the eight `features` matrix legs. Measured rather than assumed: on run `31951918373`, the `combined-features` job spent **4m49s restoring and 6m59s saving** a cache in order to avoid **5m44s** of compilation — 66% of its wall clock moving a cache that cost more than it saved. `windows` spent 6m40s of 16m42s the same way, and `check`'s restore was a 5-second miss, which is what several multi-GB caches evicting each other against the repository's 10GB cache budget looks like.
- `Swatinem/rust-cache` caches the registry and *dependency* artifacts only, pruning both the workspace's own crates (rebuilt every run regardless) and stale entries. Far smaller, so far faster, and small enough that the caches here stop fighting each other. Each job keeps a distinct key (`check`, `combined`, `hub`, `windows`, and `feature-<name>` per matrix leg); the action already keys on runner OS, so the Windows job cannot collide with the Linux ones.

### Provenance

One caveat stated rather than glossed: run `31951918373` was a PR that touched `Cargo.lock`, so its primary key missed and it paid restore *and* save. On a lock-untouched PR only the restore is paid — still more than the compilation it saves. One of three changes split out of the original combined PR per `ATLAS-TOOL-0033` (focused pull request scope); the other two are the build-tuning env vars and the optional-feature job matrix.

## 2026-08-16 — Version corrected to 0.2.0; 0.1.2 was misnumbered under ATLAS-EVS-0030

### Fixed
- **`v0.1.2` was released under the wrong version number and this supersedes it.** `ATLAS-EVS-0030` (Atlas Engineering Standards Library, ATLAS-200 Chapter 4, "The Pre-1.0 Surface Rule") states that while a crate is at `0.y.z`, **any** change to its public API surface — additive or breaking — MUST bump `y`; `z` is reserved for changes touching no public item's shape. #327 and #328 added thirteen public HTTP routes and their `pub` handler functions and constants, so the correct version was `0.2.0`.
- **The reasoning that produced `0.1.2` was the exact reading the standard names and rejects.** `RELEASE_NOTES.md`'s `0.1.2` entry, #329's description, and its commit message all argued that additive-and-non-breaking means a patch bump under Cargo's 0.x compatibility rules. ATLAS-200 Chapter 4 addresses that directly: it is "stricter than the common 'additive changes are patch-level' reading", because a public surface is consumed from more than one side and additive-for-callers is not additive-for-implementers. That argument was made confidently and was wrong; it is recorded here rather than quietly overwritten.
- **Superseded rather than retracted.** `v0.1.2`'s tag, release and five attached assets are left in place: `ATLAS-TOOL-0042` forbids rewriting merged history, and deleting a published release is irreversible where publishing a correct successor is not. `v0.1.2` and `v0.2.0` therefore carry the same code; the second is the one whose number is correct.

### Provenance

Verified with `scripts/get_workspace_version.sh` and `scripts/check_plugin_version.sh` (both report `0.2.0` and agree), and `cargo check --workspace` to regenerate `Cargo.lock`'s six workspace-member entries. `remind_me_core::updater::INSTALLED_VERSION` is `env!("CARGO_PKG_VERSION")`, so `/health` and `/api/status` report `0.2.0` without a second edit — asserted by `digest_status_test.rs`. Merging triggers `.github/workflows/release.yml`, which builds the four platform archives and the plugin archive and publishes them as `v0.2.0`.

## 2026-08-16 — The embedder availability cache now expires on a config change, not only on time

### Fixed
- **`available_embedder`'s availability cache outlived the configuration it was a verdict about.** A failed probe is held for `AVAILABILITY_FAILURE_TTL` (30s) so the hot search path does not pay a ping round-trip per call, but the cache was keyed on time alone. Point the backend at a daemon that is actually up after a failed probe and `remind_me_server_status` kept reporting "configured but not answering" for the rest of the TTL, because nothing invalidated the failure the *old* address had earned. `resolve_embedder`'s own documentation promises the opposite — "a configuration change takes effect on the next search rather than requiring a restart" — and the availability-gated resolver quietly did not honour it.
- **The cache is now keyed on a fingerprint of every environment variable `resolve_embedder` reads** (`REMIND_ME_EMBEDDING_BACKEND`, `_DIM`, `_OLLAMA_URL`, `_OLLAMA_EMBED_MODEL`, `_ONNX_MODEL_PATH`, `_ONNX_TOKENIZER_PATH`), joined on a unit separator so no two distinct configurations can collapse into one key. A verdict expires when its TTL runs out **or** when the configuration changes, whichever comes first.
- **`EmbeddingIdentity` was the obvious key and would have been wrong.** It carries backend, model and dimension but not the endpoint, so two probes against different daemons on the same model would still have shared a verdict — which is precisely the case that was failing.

### Why it surfaced as a CI flake
`remind_me_mcp`'s `test_server_status_reports_embeddings_active_when_the_backend_is_configured_and_reachable` binds a fake daemon on a fresh port and asserts `active`. It inherited the stale failure from whichever test had last probed an unreachable backend in the same process, so it passed or failed depending on test scheduling — intermittently, and most often on the slowest runner. The `ENV_LOCK` convention those tests follow serialises the *environment*; a process-global cache is not the environment, so the lock never covered it. The flake was this bug wearing a test's clothes, which is why the fix is in `remind_me_core` rather than in the test.

### Provenance

`crates/remind_me_core/tests/embedder_availability_cache_test.rs` adds two tests: one asserting a failed probe does not answer for a different address (the regression), one asserting a successful probe is *still* cached within one configuration — the stub answers exactly one connection, so a re-probe would find nothing listening and fail. Verified with `cargo test -p remind_me_core`, `cargo clippy -p remind_me_core --all-targets` and `cargo fmt --all --check`.

## 2026-08-16 — CI runs the optional-feature matrix in parallel

### Changed
- **The ~10 sequential optional-feature steps inside `check` become a `features` job matrix**, one runner per feature (`pdf`, `cloud-backup`, `ann`, `ocr`, `audio`, `rerank`, `local-embed`, `stack-dumps`). The work is identical; only the wall clock changes — from the sum of every feature's build to the slowest single one (`ann`, whose usearch C++ build dominates). `check` keeps its default-feature fmt/build/test/clippy **and its job name**, so any required-status-check configuration still matches.
- **`check`'s "Free disk space" step and all three `cargo clean` steps are removed**, because what they worked around is gone. All four existed because consecutive feature steps relinked every integration test binary in `remind_me_core`/`remind_me_hub` against a new feature set, and the accumulated dead binaries exhausted the runner's disk mid-link — an ENOSPC during `ann`'s link, and an `ld` SIGBUS during `local-embed`'s. One feature per runner means nothing accumulates. Together those steps cost ~2 minutes per run and forced a full recompile after each `cargo clean`. If `check` ever hits ENOSPC again, restoring a disk-freeing step there is the fix — it was dropped because its cause moved, not because runners grew.

### Unchanged on purpose
- **Every feature's test-versus-clippy mapping is preserved exactly**, including the four clippy-only legs and the two that run tests without a clippy pass. That mapping is load-bearing and documented per feature: models must never be downloaded in CI, and `ann`/`rerank`/`stack-dumps` assert things a compile check cannot. `local-embed` is clippy-only for a reason a dedicated runner now removes — its own comment says the constraint was disk exhaustion during linking, explicitly not a missing model — so it could gain real test coverage. Left as-is: this change is about how long CI takes, and quietly widening what is verified inside it would make a speed change and a coverage change indistinguishable in the history.

### Provenance

The workflow YAML was parsed and the matrix asserted leg-by-leg against the steps it replaces — all eight features with identical `test`/`clippy`/`apt` flags. One of three changes split out of the original combined PR per `ATLAS-TOOL-0033` (focused pull request scope); the other two are the cache-action swap and the build-tuning env vars.

## 2026-08-16 — CI drops incremental compilation and full debug info

### Changed
- **`CARGO_INCREMENTAL=0` and `CARGO_PROFILE_{DEV,TEST}_DEBUG=line-tables-only` in `.github/workflows/ci.yml`'s `env` block.** Incremental compilation is pure overhead on a runner: its state is never reused across runs — each starts from a restored dependency cache at best — so it only writes artifacts nothing reads, while inflating `target/`, which this workflow has repeatedly run out of (hence `check`'s disk-freeing step and its three `cargo clean` steps). Full debug info across the workspace's 131 integration-test binaries is a large share of both link time and `target/` size.
- **Deliberately workflow env vars rather than a `[profile.*]` block in `Cargo.toml`.** The cost being paid is specific to a runner; putting it in `Cargo.toml` would silently strip debug info from every contributor's local builds to fix a problem they do not have.
- **`line-tables-only` rather than `0`.** Dropping debug info entirely would leave a CI panic with a backtrace and no line numbers, and a CI log is the one place a backtrace has to be readable without attaching a debugger.

### Provenance

Verified that Cargo reads these overrides rather than ignoring them: an invalid value is rejected with a message enumerating `line-tables-only` among the accepted set, so a silent typo cannot leave the setting inert. One of three changes split out of the original combined PR per `ATLAS-TOOL-0033` (focused pull request scope); the other two are the cache-action swap and the optional-feature job matrix.

## 2026-08-16 — Version bumped to 0.1.2, releasing the dashboard command surface

### Added
- **Bumped `[workspace.package].version` in `Cargo.toml` from `0.1.1` to `0.1.2`**, with `.claude-plugin/plugin.json`'s `"version"` alongside it — `scripts/check_plugin_version.sh` fails CI on exactly that mismatch. Merging this triggers `.github/workflows/release.yml`, which builds `rusty-remind-me`/`rusty-remind-me-hub` for Linux, macOS (Intel + Apple Silicon) and Windows, packages the Claude Code plugin archive, and publishes all of it as the `v0.1.2` GitHub Release. Nothing here pushes a tag by hand; the release action creates `v0.1.2` from the version it reads.
- **Patch rather than minor, deliberately.** Everything shipping in this version is additive — thirteen new HTTP routes and the dashboard surfaces over them — with no existing route, response shape or default changed. Under Cargo's 0.x compatibility rules the *minor* position is the breaking one (`0.1` → `0.2` tells every downstream crate this release is incompatible), so a minor bump here would assert a break that did not happen. `0.1.2` says what is true: new surface, nothing removed or altered.

### Provenance

Verified with `scripts/get_workspace_version.sh` and `scripts/check_plugin_version.sh` (both report `0.1.2`), `cargo check --workspace` (regenerating `Cargo.lock`'s six workspace-member version entries, no dependency-graph changes), plus `cargo test --workspace`, `cargo clippy --workspace --all-targets` and `cargo fmt --all --check`. `remind_me_core::updater::INSTALLED_VERSION` is `env!("CARGO_PKG_VERSION")`, so `/health` and `/api/status` report `0.1.2` without a second edit — confirmed by `digest_status_test.rs`, which asserts the two agree.

## 2026-08-16 — The wiki is writable from the dashboard

### Added
- **Four routes that make the wiki editable over HTTP**, in `crates/remind_me_api/src/routes.rs`: `POST /api/wiki` (`Wiki::write_page`), `DELETE /api/wiki/{slug}` (`Wiki::delete_page`), `POST /api/wiki/compile` (`Wiki::compile`) and `GET /api/wiki/schema` (`Wiki::read_schema`). Each defers to the function its MCP tool already calls. The write route is title-addressed rather than slug-addressed, mirroring `remind_me_wiki_write` exactly — the slug *is* `slugify(title)`, so a caller-supplied slug disagreeing with the title would name a file the index could not find. It answers 200 rather than 201 even on creation, because the same request updates in place when the slug already exists; the `created` flag says which happened. `remind_me_wiki_write`'s own JSON-schema bounds (title 200, content 100000, log note 500) are enforced here too, since core enforces none of them and a page writable over HTTP but rejected over MCP would be one the two surfaces disagree about.
- **A wiki editor and compile panel in the dashboard** (`crates/remind_me_api/src/dashboard/App.jsx`): New page / Edit / Delete in the **Wiki** view, with a markdown editor that can reveal the maintainer schema inline and warns that retitling writes a new page rather than renaming one. The pending-compile badge became a button — it was previously the only place that count appeared, and a notification about a job you had to leave the page to start. Compiling is presented as what it is: phase one shows the brief with a copy-to-clipboard button, since the brief is a prompt written for a model and this page has none; phase two ("Mark integrated", behind a confirm) advances the watermark once the pages exist.

### Changed
- **`routes.rs`'s wiki section previously said "there is deliberately no POST/PUT/DELETE here."** That note was right on its own terms and this reverses it deliberately rather than by oversight, so the reasoning is recorded in the module docs rather than only here. "LLM-curated" describes who does the *synthesis*, and that has not changed — `Wiki::compile` still returns a brief for a model to act on, and nothing added here writes a page's prose on its own. What the read-only posture also did was leave the owner of the vault unable to fix a typo, delete a page a compile pass got wrong, or write one by hand without opening an MCP client. The write routes hand over the mechanical operations and leave the judgment where it was.

### Security
- **Containment for the new write paths is structural rather than checked at the route.** Every page is `wiki_root/{slug}.md` where the slug comes from `wiki_import::slugify`, which keeps ASCII alphanumerics, turns everything else into `-`, and falls back to `page` when nothing survives — so a title cannot carry a separator, a `..`, a leading dot or an extension however it is spelled. `a_title_cannot_escape_the_wiki_root_however_it_is_spelled` asserts this over `../../etc/passwd`, `/etc/shadow`, `..`, `.bashrc`, `page.md.md` and a Windows-style path, checking both that each lands directly in the wiki root and that nothing else appears there. Core's refusal of the reserved `index`/`log`/`schema` slugs is surfaced as 403 on both write and delete. All four routes are `POST`/`DELETE` and so sit behind the existing write gate: refused without `REMIND_ME_API_KEY`, unchanged from every other mutating route. The wiki read routes stay open on an unauthenticated server, asserted so that adding the write paths cannot have dragged them behind the key.

### Provenance

Verified with `cargo test --workspace`, `cargo clippy --workspace --all-targets` and `cargo fmt --all --check`, all clean. `wiki_write_test.rs` adds 23 tests over create/update-in-place, wikilink extraction, log notes, the length bounds, reserved pages, slug containment, both compile phases and the auth posture on each write. `dashboard_test.rs` gained `every_wiki_write_endpoint_the_dashboard_calls_is_a_real_route`, which drives each write endpoint with the method it actually uses against an authenticated server — a `GET` cannot stand in, because an unrouted `/api/*` path answers 401 on a keyed server and falls through to the page lookup on an unkeyed one, so neither status would distinguish routed from unrouted. The UI was driven end to end in Chromium against a seeded vault: compile brief, copy to clipboard, hand-write a page, edit it, mark the batch integrated, and a reserved-title attempt refused visibly rather than silently. `index.md` and `log.md` were checked on disk afterwards and had regenerated correctly.

## 2026-08-16 — Reminders, digest, server status and saved searches are runnable from the dashboard

### Added
- **Nine HTTP routes over `remind_me_core` functions that previously had no surface outside MCP**, in `crates/remind_me_api/src/routes.rs`: `GET`/`POST /api/reminders` (`reminders::list_reminders` / `reminders::set_reminder`), `GET /api/digest` (`digest::build_digest`), `GET /api/status` (`status::server_status`), and `GET`/`POST /api/saved-searches`, `GET /api/saved-searches/{name}/run`, `DELETE /api/saved-searches/{name}` (`saved_searches::*`). Every handler defers to the function its MCP tool already calls rather than reproducing the query — a reminder set from a browser and one set by Claude are the same row through the same validation. The auth posture is the existing one for the `/api/` prefix, deliberately not a new one: reads are open until `REMIND_ME_API_KEY` is set, writes (setting a reminder, saving or deleting a search) are refused without it. Core's outcome enums are mapped onto the HTTP statuses that mean the same thing — a reminder on a missing memory is 404 and a past timestamp is 400, rather than a 200 whose body has to be read to notice nothing happened.
- **The dashboard now drives all of them** (`crates/remind_me_api/src/dashboard/App.jsx`): a clock button on every memory card opens a set/clear reminder dialog and cards show a reminder badge; a **Reminders** view carries the upcoming/overdue/all windows with an overdue count badged into the header from every view; a **Searches** view lists, runs and deletes saved searches, with "Save search" in Browse prefilled from whatever is on screen; and a digest/server-status panel sits at the foot of **Stats**, run on demand rather than on page load because a digest rebuilds a vitality report and a sync status every call.

### Fixed
- **`GET /api/status` reported `dashboard` as not-implemented from inside the dashboard process itself.** `status::server_status` says so because, from an MCP process, the `rusty-remind-me api` daemon is a separate process reachable only through its PID file — but the daemon answering this route *is* that dashboard, so the report was contradicted by its own delivery. The route now overrides the field to `active`, the same shape of override `remind_me_server_status` already applies to `sync`, `embeddings` and `dashboard`. Deliberately not by reusing `pid::dashboard_status`: that probes the recorded URL over HTTP, and this server answers one connection at a time, so a request to itself could not be accepted until the request making it had finished.

### Provenance

Verified with `cargo test -p remind_me_api` (17 binaries green, including three new ones — `reminders_test.rs`, `saved_searches_test.rs`, `digest_status_test.rs`, 32 new tests covering the windows, the outcome-to-status mapping, percent-decoded names, clamping and the auth posture on each new write), `cargo clippy --workspace --all-targets` and `cargo fmt --all --check`. `dashboard_test.rs` gained `every_command_endpoint_the_dashboard_calls_is_a_real_route`, which walks the served page for each endpoint literal and confirms a real request to it is not a 404 — the JSX is an opaque string to the Rust build, so nothing else would fail when a route is renamed out from under the page. The dashboard itself was driven end to end in Chromium against a seeded database (set a reminder, list it in the Reminders view, save a search from Browse, run it in the Searches view, run the digest) with no page errors.

## 2026-08-14 — Version bumped to 0.1.1, the first release the automation from #324 publishes

### Added
- **Bumped `[workspace.package].version` in `Cargo.toml` from `0.1.0` to `0.1.1`**, and `.claude-plugin/plugin.json`'s `"version"` alongside it — `scripts/check_plugin_version.sh` (added in #324) would otherwise fail this PR for exactly that mismatch. This is the first version bump since `.github/workflows/release.yml` started watching pushes to `main` that touch `Cargo.toml`: merging this triggers it to build `rusty-remind-me`/`rusty-remind-me-hub` for Linux, macOS (Intel + Apple Silicon), and Windows, package the Claude Code plugin archive, and publish all of it as the `v0.1.1` GitHub Release.

### Provenance

Verified with `scripts/get_workspace_version.sh` and `scripts/check_plugin_version.sh` (both report `0.1.1`), `cargo check --workspace` (regenerates `Cargo.lock`'s six workspace-member version entries, no dependency-graph changes), and `cargo fmt --all --check`, all clean.

## 2026-08-12 — thiserror bumped to 2.x workspace-wide, resolving the duplicate-major dependency (#280)

### Fixed
- **The root `Cargo.toml`'s `[workspace.dependencies]` pinned `thiserror = "1.0"`**, while `rmcp = "3.0.1"` (pulled in by `remind_me_remote` → `remind_me_cli`) requires `thiserror` 2.x, so `Cargo.lock` resolved and built both `thiserror v1.0.69` and `thiserror v2.0.19` for the `rusty-remind-me` binary — two independently-versioned copies of the same derive machinery, plus doubled compile time for that crate's dependency graph. Bumped the workspace pin to `thiserror = "2.0"` (resolving to 2.0.19, the version `rmcp 3.0.1` itself already pulls). The two `#[derive(thiserror::Error)]` enums in the workspace (`remind_me_core::pid::PidError`, `remind_me_core::backup::BackupError`) needed no source changes — both already used the `#[error(transparent)] ... #[from]` and implicit-`source`-field-name shapes that carry over unchanged from thiserror 1.x to 2.x, so the whole migration was a one-line version bump plus a `Cargo.lock` update. `cargo tree -i thiserror` still shows a `thiserror v1.0.69` entry, but it is unreachable from this workspace's own crates or from `rmcp` — it comes solely from `dirs` → `dirs-sys` → `redox_users`, a dependency gated to `cfg(target_os = "redox")` that never compiles on this workspace's actual build targets (confirmed: no `thiserror v1.0.69` compile step appears in a real `cargo build`). That entry is unrelated to #280 and pre-existed the fix.

### Provenance

Filed as #280; fixed by bumping the workspace pin and verifying with `cargo tree -i thiserror`, `cargo build --workspace`, `cargo test --workspace`, `cargo clippy --workspace --all-targets`, and `cargo fmt --all --check`, all clean.

## 2026-08-11 — remind_me_core now has local test coverage for metrics/import_paths/api_keys (#284)

### Fixed
- **`metrics.rs`, `import_paths.rs`, and `api_keys.rs` in `remind_me_core` were
  only exercised by tests living in the sibling `remind_me_api` crate**, so
  `cargo test -p remind_me_core` gave zero signal on any of them — label
  escaping, float formatting, and `metrics_enabled()`'s env parsing;
  `is_contained`/`resolve_lexically`/`validate_import_file`'s
  security-critical containment checks; and `create_key`/`revoke_key`/
  `verify`'s storage and duplicate-name/corrupt-store handling. Added
  `crates/remind_me_core/tests/metrics_test.rs`,
  `crates/remind_me_core/tests/api_keys_test.rs`, an extended
  `crates/remind_me_core/tests/import_paths_test.rs` (previously only
  `split_path_list` coverage from #298), and an inline `#[cfg(test)]` module
  in `src/metrics.rs` for the two private helpers (`escape_label_value`,
  `sample`) an external integration test cannot reach. The `remind_me_api`
  tests that already covered this logic over HTTP are unchanged. Also
  includes a new symlink-escape regression test for `validate_import_file`
  (a symlink inside an import root pointing outside it must not grant
  access) that the existing test suite did not previously exercise anywhere.

### Provenance

Filed as #284; fixed by adding `remind_me_core`-local tests duplicating the
behavioral coverage `remind_me_api`'s `metrics_test.rs`,
`import_export_test.rs`, and `api_keys_test.rs` already established.
Verified: `cargo test -p remind_me_core` (full suite green, 184
lib-unit-test + new integration tests all passing), `cargo clippy -p
remind_me_core --all-targets` (clean), `cargo fmt --all --check` (clean).

## 2026-08-12 — MCP surface consistency: `id`/`memory_id` alias, shared limit constants, backlog counts, error-prefix nit (#283)

### Fixed
- **`remind_me_get` used `"id"` where ~15 other single-memory tools use `"memory_id"`.** Its schema now advertises `memory_id` as the canonical, required parameter, matching `remind_me_delete`/`remind_me_update`/`remind_me_history`/etc. `id` is still accepted in the dispatch handler as a deprecated alias (checked only when `memory_id` is absent), so existing callers passing `id` keep working.
- **`promotion_candidates`/`stale_candidates`'s limit bounds were unlinked JSON/Rust literals.** Both hardcoded `1`/`20`/`100` directly in their MCP schemas, independently re-hardcoded as `.clamp(1, 100)` in `promotion.rs`/`code_refs.rs` — two copies that could silently drift. Added `PROMOTION_LIMIT_MIN/MAX/DEFAULT` and `STALE_CANDIDATES_LIMIT_MIN/MAX/DEFAULT` to `remind_me_core::models`, referenced from both the schema JSON and the Rust-side clamps, matching the existing `CONTRADICTION_LIMIT_*`/`RECALIBRATE_LIMIT_*` pattern.
- **`promotion_candidates`'s `backlog` figure was capped at `BACKLOG_PROBE`**, so once the true backlog exceeded that cap the reported number never changed again; **`stale_candidates` had no count-behind-limit field at all.** Both now return an uncapped `total_candidates` field, matching `recalibrate_candidates`'s shape. `promotion::count_candidates(conn, rung)` runs the same predicate as `promotion_candidates` without a `LIMIT`; `code_refs::stale_candidates` now `stat`-checks every anchored row regardless of `limit` (no early break) and only truncates the returned page, returning a `StaleCandidatesResult { candidates, total_candidates }`. Full cursor pagination for these two tools is out of scope here — just the count.
- **`"Stale-candidates error: {}"` was hyphenated where every other dispatch arm uses a space** (`"Promotion error"`, `"Contradiction candidates error"`, etc.). Fixed to `"Stale candidates error: {}"`.

### Provenance

Filed as #283, a bundle of four small MCP-surface inconsistencies found in one audit sweep. Fixed by direct source inspection of `crates/remind_me_mcp/src/lib.rs`, `crates/remind_me_core/src/models.rs`, `crates/remind_me_core/src/promotion.rs`, and `crates/remind_me_core/src/code_refs.rs`. Verified with `cargo test -p remind_me_mcp -p remind_me_core`, `cargo clippy -p remind_me_mcp -p remind_me_core --all-targets`, and `cargo fmt --all --check`, all clean.

## 2026-08-11 — `promote()` now rejects duplicate calls with identical sources (#274)

### Fixed
- **Two `promote()` calls with the same `source_ids` created two independent promoted memories from the same evidence.** The write used `INSERT OR IGNORE INTO promotions (promoted_id, source_id, ...)`, which only dedupes rows *within* one call's source list — a fresh `promoted_id` is minted every call, so nothing stopped a repeated call (retried tool invocation, re-run backlog pass, etc.) from producing a second scenario or persona statement grounded in the exact same facts. Added `existing_live_promotion`, which checks whether the exact `source_ids` set (as an unordered set, at the same rung) already has a *live* promoted memory — not deleted, not superseded — before writing anything, and returns the new `PromotionError::DuplicateSources` naming the existing memory's id if so. A promotion whose earlier promoted memory has since been superseded or deleted no longer counts, so re-promoting the same sources after that is treated as a fresh, legitimate call.

### Provenance

Fixed per GitHub issue #274.

## 2026-08-11 — `watcher.rs`'s `imports` map now evicts entries absent for N scans (#286)

### Fixed
- **`Watcher::imports` grew without bound for the life of a long-running process.** `attempted`/`pending` are pruned every scan to only paths currently seen, but `imports` — the map from watched path to its most recent import id, which lets a changed file supersede its previous import's memories — was deliberately never pruned that way, since a file that comes back changed still has to supersede its old import. That left it bounded only by *distinct file paths ever seen*, not by scan count or elapsed time: a watch directory with high churn over months or years would add one `(PathBuf, String)` entry per new filename, forever.
- Added a bound: each `imports` entry now tracks how many consecutive scans its path has been missing from the current scan's `seen` set (`Watcher::imports_absent`), and the entry is evicted once that streak reaches `DEFAULT_IMPORTS_STALE_SCANS` (1,440 — a day's worth of scans at the default one-minute interval). A path seen again has its streak cleared, so a file that keeps getting watched, however long the process has run, never ages out. A file that returns *after* eviction still ingests — it just does so as a fresh import with nothing to supersede, the same as a path never seen before, rather than growing the map forever to avoid that edge case. The threshold is overridable via `Watcher::with_imports_stale_after_scans` for tests.

### Provenance

Found during a 2026-08-11 codebase-wide audit (background-loop memory-growth sweep, tracked as #286). Verified with new watcher tests: a file absent past the threshold is evicted and a later change no longer supersedes; a file absent for fewer scans than the threshold still supersedes on return; a file watched continuously across many scans never ages out.

## 2026-08-11 — Hub's busy_timeout raised to 30000ms, matching core (#281)

### Fixed
- **`remind_me_hub`'s `SqliteStore::open` set `PRAGMA busy_timeout=5000`**, the
  same value `remind_me_core/src/db/schema.rs` carried before #252 raised it
  to 30000ms because 5s wasn't enough headroom for two processes cold-opening
  the same database around the same time. The hub is the component actually
  designed to be hit concurrently by multiple independent client processes —
  every syncing node pushes and pulls against it — yet it never got the
  equivalent fix, leaving it more exposed to `SqliteFailure(DatabaseBusy)`
  under contention than the single-process core ever was. `busy_timeout` is
  now 30000ms in `crates/remind_me_hub/src/store/sqlite.rs`, matching core.

### Provenance

Filed as #281; fixed by cross-referencing the #252 fix already documented
below, verified by direct source inspection of both files' current values.

## 2026-08-11 — CI now builds and tests on Windows (#271)

### Fixed
- **`remind_me_core`'s Win32 FFI (`sidecars.rs`'s job-object sidecar teardown, `export.rs`'s `\\?\`-prefix stripping) never compiled in CI at all.** Every CI job runs on `ubuntu-latest`, so every `#[cfg(windows)]` block — including the workspace's only unconditional FFI dependency (`Cargo.toml`'s `[target.'cfg(windows)'.dependencies]` on `windows-sys`) — compiled exactly zero lines, ever. A syntax error in that code could have shipped unnoticed indefinitely. Added a `windows` job running on `windows-latest`: default-feature build, test, and clippy, scoped to the default build rather than mirroring `check`'s full optional-feature matrix, since the platform-specific risk lives in the unconditional dependency and several of those features (`stack-dumps`'s Linux-only `ptrace` backend, in particular) would not even build on Windows.

### Provenance

Found during a 2026-08-11 codebase-wide audit (build/CI hygiene sweep), verified by direct source inspection. Not verified against a real Windows CI run in this session — no such runner was available to test against locally, so whether the workspace actually passes on Windows once this job runs for real is unconfirmed as of this fix.

## 2026-08-11 — Path-list env vars no longer break on Windows drive letters (#298)

### Fixed
- **`REMIND_ME_CODE_ROOTS`, `REMIND_ME_IMPORT_ROOTS`, `REMIND_ME_EXPORT_ROOTS`, and `REMIND_ME_WATCH_DIRS` all split their value on a literal `':'`** — a Unix `PATH`-style convention that silently breaks on Windows, where a colon is not a separator but part of every absolute path's drive letter. `REMIND_ME_CODE_ROOTS=C:\Users\me\code` split into `["C", "\Users\me\code"]`, neither of which is the real root, so nothing ever resolved as contained in it. Added `import_paths::split_path_list`, backed by `std::env::split_paths` — the standard library's own platform-aware answer to exactly this problem (`:` on Unix, `;` on Windows) — and switched all four env vars to it.

### Provenance

Caught by a real Windows CI run (`windows-latest`, added in #271/#296): `code_refs_test.rs` failed 8 of 15 tests there, all with the same shape — a real file inside a correctly-configured root reported as not anchored. Not an audit-time finding; the earlier source-inspection audit had no way to catch a bug that only manifests against an actual Windows filesystem/environment.

## 2026-08-11 — A panic in one MCP tool call no longer takes down the whole stdio loop (#269)

### Fixed
- **`run_stdio_loop` ran `handle_request` on its own unguarded call stack**, so a panic inside a single tool call (an unwrap on unexpected input, an out-of-bounds index) unwound straight out of the loop and ended the whole server process — every other in-flight and future request on that connection along with it. The loop now runs each line's dispatch through `catch_unwind`, converting a panic into an ordinary JSON-RPC `-32603` internal-error response (echoing the request's `id` when parseable) instead of exiting.
- `db.conn()`'s lock is a `parking_lot::Mutex`, which — unlike `std::sync::Mutex` — does not poison when unwound through a held guard, so a caught panic mid-call leaves the database fully usable for the very next request with no extra handling needed.

### Provenance

Found during a 2026-08-11 codebase-wide audit (panic/crash-isolation sweep), verified by direct source inspection.

## 2026-08-11 — The scheduler, watcher, and promotion nudge now report whether their thread is actually alive (#270)

### Fixed
- **A crashed background loop kept reporting itself healthy.** `watcher::live_status()` unconditionally set `running: true` whenever a loop was registered, whether or not its thread had actually panicked out from under that registration. The reminder scheduler had no liveness surface in `remind_me_server_status` at all, and the promotion backlog's `nudge_enabled` field was computed from `nudge_interval().is_some()` alone — configuration, not whether the loop was actually running. All three could silently stop working (a panic, a bug, anything that ends the thread without going through its own `stop()`) while every status surface kept saying otherwise.
- Added `scheduler::Liveness`/`LivenessGuard`, a small primitive shared by all three background loops: a thread holds a `LivenessGuard` for its whole run, and its `Drop` marks the loop dead — during an ordinary return or, just as importantly, while unwinding from a panic, since `Drop` runs either way. `watcher::live_status()` now reports real thread health instead of a hardcoded `true`; `ServerStatus` gained a `scheduler: SchedulerStatus` field driven by the same mechanism; `nudge_enabled` now reads `promotion::nudge_running()`, which folds "configured" and "actually running" into one honest answer.

### Provenance

Found during a 2026-08-11 codebase-wide audit (liveness / crash-isolation sweep), verified by direct source inspection.

## 2026-08-11 — `stale_candidates`'s `limit` is now clamped, and its doc comment stopped overclaiming (#273)

### Fixed
- **`stale_candidates(conn, limit)` applied no floor or ceiling to `limit`.** A caller passing `0` got zero candidates back with no indication a stale one existed; a caller passing an unbounded value had no ceiling at all. `limit` is now clamped to `1..=100`, matching `promotion::promotion_candidates`'s existing convention.
- **The doc comment claimed shape-parity with `promotion_candidates`'s SQL-level `LIMIT` that did not actually hold.** It described `stale_candidates` as bounding "candidates returned, not paths checked... matching `promotion_candidates`'s shape" — but `promotion_candidates` achieves that via a real SQL `LIMIT ?` in each of its sub-queries, while `stale_candidates` has never applied any SQL-level bound; it only stops once enough *stale* rows are found, in Rust, after each anchor is `stat`-ed. The doc now says this directly, and explains why a SQL `LIMIT` would be unsafe here: this query's `WHERE` clause is a broad pre-filter ("has code_refs at all"), not a staleness filter, so truncating it at the SQL layer could hide a real stale candidate sitting past the first N rows in default order.

### Provenance

Found during a 2026-08-11 codebase-wide audit — a doc comment described a correctness guarantee (SQL-shape parity with `promotion_candidates`) that the implementation did not provide.

## 2026-08-11 — Removed a duplicate `response_format` key from `remind_me_vitality_report`'s schema (#272)

### Fixed
- **`remind_me_vitality_report`'s `inputSchema` defined `response_format` twice inside the same JSON object literal.** Legal but meaningless Rust — a `json!` macro with a duplicate key just overwrites the first entry with the second when building the resulting map — so the second, undescribed copy (with its `enum` order reversed and no `description`) silently won, discarding the first copy's caller-facing description text. Deleted the duplicate, keeping the described version.

### Provenance

Found during a 2026-08-11 codebase-wide audit (MCP surface consistency sweep), verified by direct source inspection. `test_vitality_report_tool` gained assertions on the surviving `enum` order and the presence of `description`, so either kind of regression — a dropped description, or the duplicate silently reappearing — would be caught.

## 2026-08-11 — Chat imports, directory imports, and webhook pushes now stamp node_id/client (#266)

### Fixed
- **`import_content` — the shared writer behind `import_chat`, `import_directory`, and webhook `/ingest` push — never stamped `node_id`/`client`.** #258 fixed this for six write paths (`add_memory`, `auto_capture`, `decompose`, `promote`, `write_skeleton`, `apply_normalizations`) but missed a seventh. Every memory created by importing a file, a directory, or a webhook push got `node_id = NULL` and `client = 'unknown'` regardless of what was configured — reopening exactly the bug #258 was filed to close, in a path #258's own test suite never exercised.
- Since `node_id` rides the sync outbox payload, the same downstream consequence #258 fixed elsewhere applies here too: every imported memory synced to a hub with a NULL origin, breaking per-node attribution there.

### Provenance

Found during a 2026-08-11 codebase-wide audit (test coverage / doc-invariant-drift sweep) — the audit specifically went looking for more instances of the pattern #258 had already found once (a doc comment claiming an invariant broader than what the code actually established), and found this one.

## 2026-08-11 — Fixed a data race between two `query_expansion` unit tests (#292)

### Fixed
- **`query_expansion::tests::disabled_by_default` and `mode_is_case_insensitive` raced on the unguarded process-global `REMIND_ME_QUERY_EXPANSION` env var.** `cargo test` runs `--lib` unit tests in parallel threads by default, so one test's `set_var`/`remove_var` could land between another's `set_var` and its `assert!`, producing an intermittent, unreproducible-on-demand test failure. Both tests now hold a `Mutex`-backed `ENV_LOCK` for their duration, matching the established convention already used for the same class of process-global env var elsewhere in this crate (`retrieval.rs`, `sync_test.rs`, `peer_server_test.rs`, `webhook_test.rs`, `importer_test.rs`).

### Provenance

Surfaced once during unrelated verification of #268's PR (a `cargo test --workspace` run failed exactly one test, `query_expansion::tests::mode_is_case_insensitive`, with no source changes touching that file). Reproduced the failure's root cause by inspection; did not reproduce the failure itself in several follow-up runs, consistent with a genuine low-frequency data race rather than a deterministic bug.

## 2026-08-11 — The peer server no longer blocks every other database call while serving a slow peer (#268)

### Fixed
- **`PeerServer`'s accept loop held `Database::conn()`'s process-wide mutex for the whole of `serve_once`**, including reading the incoming request off the socket. A slow, wedged, or hostile peer connection — up to the full 10-second `IO_TIMEOUT` — blocked every other MCP tool call on this node for that entire span, since `conn()`'s mutex guards all local reads and writes, not just sync traffic. The peer server now works its own `Database::open_secondary()` connection instead, matching how `SyncWorker` already avoids the same trap on the outbound side (a hub that never answers no longer blocks a local read there either): opened once and reused across accepted connections, reopened on the next accept if the attempt itself failed.

### Provenance

Found during a 2026-08-11 codebase-wide audit (concurrency sweep) — `SyncWorker` had already been fixed for the identical shape of bug on its outbound side; the peer server's own accept loop, serving inbound connections, still held the shared mutex the same way.

## 2026-08-11 — `remind_me_stale_candidates` re-applies write-time containment and sensitivity on read (#267)

### Fixed
- **A hand-written `code_refs` entry could turn `remind_me_stale_candidates` into a filesystem existence/mtime oracle.** `metadata` is free-form JSON, settable directly through `remind_me_add`/`remind_me_update` (or carried in unfiltered over sync from a peer), which bypasses `detect_code_refs`'s write-time containment check entirely. Before this fix, `stale_candidates` trusted whatever path was recorded in `metadata.code_refs` and `stat`'d it directly — a caller could write `metadata: {"code_refs": [{"path": "/etc/shadow", ...}]}` by hand and learn whether that path exists and when it last changed. `stale_candidates` now re-applies `import_paths::is_contained` before ever touching the filesystem, matching the "containment before existence" ordering `import_paths.rs`'s own module doc requires.
- **`stale_candidates` never excluded sensitive memories.** Every other ambient read surface (the digest, the persona bootstrap) excludes `sensitive = 1` with no override; this one didn't, so a sensitive memory's content snippet could surface through the tool regardless of the flag.

### Behaviour
- A recorded path outside the configured roots is silently skipped — not reported stale, not reported current, simply untrusted.
- No `include_sensitive` override, matching `digest.rs`'s reasoning: this is an ambient surface assembled to be read, not asked for, so there is no per-call intent to opt back in against.

### Provenance

Found during a 2026-08-11 codebase-wide audit (security sweep), verified by direct source inspection. Both gaps were in the module #260 shipped this session.

## 2026-08-11 — Sync no longer drops `sensitive`, `remind_at`, or (on the direct peer path) `deleted_at` (#265)

### Fixed
- **The hub silently stripped `sensitive` from every memory it stored or served.** Neither SQLite nor Postgres backend had a `sensitive` column, and the hub's internal `MemoryRecord` had no field for it. A memory marked sensitive, pushed to a hub and pulled by a second node, arrived on that node as **not** sensitive — permanently, since nothing on the receiving node ever knew otherwise. Both backends now carry `sensitive` and `remind_at` end to end: schema, wire columns, row parsing, and the push upsert. Existing hub deployments are retrofitted via a `PRAGMA table_info` check (SQLite has no `ADD COLUMN IF NOT EXISTS`) and the existing `NEW_MEMORY_COLUMNS` mechanism (Postgres does).
- **Direct node-to-node sync (no hub) had the identical bug, independently** — `sync/server.rs`'s own `SYNC_RECORD_COLUMNS`/`parse_sync_record_row` also omitted `sensitive` and `remind_at`. Fixed the same way.
- **Also found while fixing the above: direct peer sync never propagated tombstones at all.** `deleted_at` was missing from the same column list, so a memory deleted on one node (with sync configured, so it tombstones rather than hard-deleting) pulled down on a peer as an ordinary live row — the deletion never propagated over a direct pull. Hub-mediated sync was unaffected; this was specific to the direct peer-server path.

### Behaviour
- `sensitive` accepts a JSON boolean or a SQLite-style `0`/`1`, matching how the sending side already serializes it; an absent or malformed value reads as `false` rather than failing the record.
- Nothing is backfilled. A memory already synced with the wrong `sensitive` value before this fix stays as it landed; the fix only changes what happens on the next sync.

### Provenance

Found during a 2026-08-11 codebase-wide audit (security/containment sweep), verified by direct source inspection before fixing. The `deleted_at` gap was found while implementing the fix for the audit's reported findings, not in the audit itself.

## 2026-08-11 — Flag memories whose referenced code has changed (#260)

### Corrected
- #260 proposed detecting staleness by reusing `watcher.rs`'s scan: anchor a
  memory to a path inside a watched directory, and let the watcher's existing
  per-file check notice a change. That cannot work for the issue's own
  example. `watcher::collect` only enumerates files whose extension is in
  `import_paths::SUPPORTED_SUFFIXES` — documents and media, never `.rs` or any
  other source file. A memory anchored to a watch directory would simply
  never be rescanned.

### Added
- **`code_refs` module.** Detecting staleness needs no directory enumeration
  at all — only a `stat` on an already-known path. `remind_me_stale_candidates`
  checks each anchored path on demand, when asked, rather than through a
  second background loop next to the watcher's.
- **`REMIND_ME_CODE_ROOTS`** gates the whole feature and names the boundary
  anchoring is allowed inside — deliberately its own variable rather than
  reusing `REMIND_ME_IMPORT_ROOTS` or `REMIND_ME_WATCH_DIRS`, both of which
  name *document* boundaries. Unset or empty means off: no filesystem access
  happens at all, not merely no results.
- `remind_me_add` and `remind_me_decompose` now anchor a memory to any
  path-shaped token in its content that resolves to a real file inside a
  configured root, recording `(mtime, size)` in `metadata.code_refs`.
- **`remind_me_stale_candidates`** lists memories where an anchored path has
  since changed or disappeared, distinguishing the two.

### Behaviour
- **Flags, never supersedes.** A changed file does not prove a memory's claim
  false — the statement may still hold after a refactor. `stale_candidates` is
  read-only: the memory it reports on is not superseded, not decayed, and
  stays exactly as findable as before.
- **Containment before existence**, matching `import_paths`'s own reasoning:
  a real file outside the configured roots is rejected before its existence
  is even checked.
- **A cheap filter, not a parser.** Only whitespace-delimited tokens
  containing `.` or `/` are ever resolved or stat'd, so ordinary prose costs
  nothing beyond a string scan. A small set of wrapping punctuation
  (`` ` ``, quotes, parens, angle brackets) is stripped from token ends; a
  trailing `.` or `,` is deliberately left alone; the existence check is the
  real filter and a token that fails to resolve is dropped rather than
  guessed at.

### Not included
- **The watcher is untouched and unrelated.** This does not run on a schedule,
  does not integrate with `Watcher::scan_once`, and does not affect import
  behaviour in any way.
- **Only two of the write paths anchor** — `add_memory` and `decompose`,
  matching the issue's own examples ("a decision recorded via
  `remind_me_add`", "a fact from `remind_me_decompose`"). Captures, promoted
  statements, skeletons and normalizations are not anchored; extending
  coverage is a separate, smaller change once this shape is proven.
- **Symbol-level anchoring** (a function name rather than a file) is the
  expensive tier the issue itself flagged as a follow-up, not part of this
  cut.

## 2026-08-10 — Record who wrote each memory, on every write path (#258)

### Fixed
- **Five of the six paths that create memories recorded no writer at all.**
  `add_memory` set `client` and `node_id`; `auto_capture`, its `decompose`
  half, `promote`, `write_skeleton` and `apply_normalizations` set neither, so
  `client` fell back to the schema default `'unknown'` and `node_id` to `NULL`.
  All six now go through `sync::memory_provenance()`.
- That mattered beyond attribution: **`node_id` rides the sync outbox payload**
  (`schema_triggers.sql`), so per-node counts on the hub silently saw only
  manually-added memories. Anything captured, decomposed, promoted, skeletoned
  or normalized synced with a NULL origin.

### Added
- **The MCP `initialize` handshake's `clientInfo` is now recorded.** The
  handler read `protocolVersion` and discarded the rest, while `client` was
  filled from an environment variable defaulting to `"unknown"` — the calling
  agent's identity was on the wire and being thrown away. Stored as
  `name/version`.
- **`sync::memory_provenance()`** returns the `(node_id, client)` pair every
  new memory is stamped with, so the next write path added cannot quietly omit
  them the way these five did.

### Behaviour
- **Precedence: handshake, then `REMIND_ME_CLIENT`, then `"unknown"`.** The
  handshake wins because it is *observed* rather than *configured* — one server
  serving several clients has one env value and many real callers. Non-MCP
  paths (CLI, dashboard, importer) never handshake and keep the configured
  value.
- **Advisory, not authentication.** A client supplies its own name and nothing
  verifies it. That is sufficient for "which agent wrote this" and is not a
  basis for any access decision; this store has none.
- A blank or absent client name falls through to the configured value rather
  than recording a client called `""`.
- **Nothing is backfilled.** Existing rows keep `'unknown'` / NULL, which is
  the honest record — a backfill would invent a writer for memories whose
  writer was never captured.

### Corrected
- #258 said nothing recorded which client. The column existed and one path
  populated it; the real fault was that it was *inconsistently* populated,
  which is worse — `'unknown'` could not be told apart from "nobody configured
  a client".
- The issue also asked for "which tool". That is already recorded: `source`
  distinguishes `manual`, `capture`, `decomposition`, `promotion`,
  `normalization`.

### Not included
- **The model.** MCP conveys no model identifier in any message, so there is
  nothing to record. Adding a field the protocol cannot fill would produce
  exactly the ambiguous `'unknown'` this change exists to remove.

## 2026-08-10 — A wall-clock deadline for search (#257)

### Added
- **`REMIND_ME_SEARCH_DEADLINE_MS`** bounds how long a search spends. The
  reference caps retrieval by item count, character budget *and* timeout; this
  port had the first two and no clock at all.
- **`retrieval::SearchTiming`** rides on every search response with the elapsed
  time, the deadline in force, and which stages were skipped.
- **`queries::search_memories_deadlined`** takes the deadline as an argument
  instead of reading the environment, in the shape
  `search_memories_with_embedder` already established.

### Behaviour
- **Unbounded unless configured**, and unset, `0` and unparseable all mean
  unbounded. Zero is treated as unset rather than "expire immediately", since a
  zero-length deadline would silently reduce every search to keyword-only.
- **Degrades rather than fails.** Past the deadline the semantic stage is
  skipped and the keyword half still answers — the same choice already made for
  an unreachable embedder.
- **Skipped stages are named, not counted.** Losing the semantic stage means
  "there is nothing about this topic" is *not* a safe inference; losing the
  rerank only means the ordering is RRF's rather than the cross-encoder's.
  Those warrant different reactions, so the report names them.
- **A timeout is reported even when the result set is empty.** `_No memories
  found._` reads as authoritative and is the answer a caller is most likely to
  act on, so a search that ran out of time before finishing says so.
- The rerank gate is guarded on `reranker::available()` **and** `enabled()`.
  `enabled()` defaults to true while `available()` is `cfg!(feature =
  "rerank")`; guarding on the setting alone reported a skipped rerank on builds
  with no reranker compiled in.

### Known limit
- **This gates stage entry; it does not interrupt work already running.** A
  socket read inside the embedder is bounded by that embedder's own
  `IO_TIMEOUT` (60s), not by this, so the worst case is the deadline plus one
  in-flight stage. What it prevents is *compounding*: a search that already
  spent 60s failing to reach Ollama will not then spend more on a rerank nobody
  is waiting for. Bounding the blocking call itself means deriving the socket
  timeout from the remaining budget inside `Embedder`, which is a public
  signature change and separate work. There is a test that pins this contract
  down, so a later change to it is visible rather than silent.

### Corrected
- #257 claimed a stalled embedder had "no ceiling". It does — `CONNECT_TIMEOUT`
  is 5s and `IO_TIMEOUT` 60s, both already applied. The real problem is that
  60s is far too long for an interactive search and that stages compound, not
  that the call was unbounded.

## 2026-08-10 — Layered retrieval: the persona as a context bootstrap (#255)

### Added
- **`bootstrap` on `remind_me_search`** prepends the durable persona (L3) to a
  search, *whether or not it matches the query*. #254 built the refinement
  ladder and nothing read from it: promoted rows are ordinary memories, so
  they could always match like anything else, but nothing ever injected them
  deliberately. The ladder's whole payoff is L2/L3 arriving as context, and it
  was going unrealised.
- **`promotion::bootstrap`** assembles that context under a token reserve, and
  reports what it withheld.
- **`REMIND_ME_BOOTSTRAP_RESERVE`** sets the share of `token_budget` the
  bootstrap may spend. Default `0.25`.

### Behaviour
- **Off unless asked for.** The bootstrap spends budget on every search that
  requests it, so it is opt-in rather than ambient.
- **The reserve is capped at half the budget, whatever the environment says.**
  A bootstrap that can crowd out the answer is worse than no bootstrap — the
  caller asked a question, and the persona is context for it rather than a
  substitute. `0.9`, `90` and `4.0` all clamp to `0.5`; malformed values fall
  back to the default rather than failing the search around them.
- **The reported `budget` stays the one the caller set.** Reserving from it is
  an internal split, and reporting the remainder would tell someone who asked
  for 800 that they asked for 600.
- **One code path with `remind_me_persona`.** The bootstrap calls `persona()`
  rather than re-querying, so demotion on lost provenance and the
  unconditional sensitive exclusion apply identically. A second query would
  eventually drift, and the failure mode is a withdrawn — or sensitive —
  statement being injected into every search while `remind_me_persona`
  correctly reports it gone.
- **A bootstrap with no hits is still an answer.** A search that matches
  nothing but carries persona context now renders that context plus `_No
  memories matched the query._`, rather than the bare `_No memories found._`
  that would discard what the caller paid budget for.

### Not included
- **L2 scenarios are not injected.** Unlike the persona, scenarios are
  numerous and topical, and there is no notion of "current project" to select
  the relevant ones — injecting all of them would be unbounded and mostly off
  topic. They already reach callers through ranked retrieval, being ordinary
  rows with `category = 'scenario'`.
- **`digest.rs` is untouched.** A digest that omits the persona is arguably
  incomplete, but that is a second surface with its own exclusion rules and
  belongs in its own change.
- The CLI's `search` calls `search_memories`, which has no bootstrap; only
  `search_with_expansions` assembles one.

## 2026-08-10 — A scheduled nudge for the refinement backlog (#208 follow-up)

### Added
- **`REMIND_ME_PROMOTION_INTERVAL`** starts a background loop that counts the
  refinement backlog and notifies through the configured channels when there
  is work waiting. The ladder shipped pull-only: candidates existed but
  nothing surfaced them, so a backlog could grow indefinitely with nothing
  ever mentioning it.
- **`promotion::backlog`** counts all three rungs at once, and rides along in
  every `remind_me_promotion_candidates` response — a caller working one rung
  otherwise has no way to notice the one below it filling up.

### Behaviour
- **Off unless configured**, matching the folder watcher (#55) and webhook
  (#56) rather than the reminder scheduler, which always runs. A zero or
  unparseable interval reads as off rather than as a busy loop.
- **An unchanged backlog is announced once and then goes quiet.** Re-sending
  the same sentence every interval makes the channel useless within a day —
  the reader learns to filter it and takes the real change with it. A backlog
  that grows nudges again; one worked down to zero says nothing rather than
  sending an empty notification.
- The "already announced" mark is **process-local, not a table**, and
  deliberately so: a notification is a prompt to do work, not a record that
  work happened — the record is the `promotions` table. Persisting it would
  mean a backlog nobody ever works eventually stops being mentioned, which is
  the exact failure a nudge exists to prevent. The cost is one repeat
  announcement per restart.
- Started alongside the scheduler and watcher in `server` mode, and joined on
  shutdown so an in-flight count cannot outlive the database handle.
- Shares `scheduler::Stop`, already the "sleep for an interval but wake
  immediately on shutdown" primitive the watcher uses.

### Verified
- `cargo test --workspace`: 1729 passed, 0 failed, across 129 test binaries.
- The anti-repeat rule is pinned directly: two passes over an unchanged
  backlog notify once, and adding a third fact makes the next pass speak
  again.
- `cargo clippy --workspace --all-targets`: no warnings.

## 2026-08-10 — Archive retention: age and size ceilings (#212 follow-up)

### Added
- **`REMIND_ME_ARCHIVE_MAX_AGE_DAYS` and `REMIND_ME_ARCHIVE_MAX_BYTES`.**
  Raw-transcript retention shipped earlier today with no bound at all — the
  archive grew forever. Both ceilings are now enforced, oldest-first.
- **`remind_me_archive_prune`**, defaulting to `dry_run: true`. This is the
  one tool in the set that destroys data the caller cannot get back, so the
  destructive reading is the explicit one.

### Behaviour
- **Unset means unlimited, for both.** Anyone already running with
  `REMIND_ME_ARCHIVE_DIR` set has an archive they chose to keep, and switching
  on silent deletion underneath them during an upgrade is the wrong way round.
  The report carries `limits_configured` so zero removals cannot be misread as
  "nothing was old enough".
- **Totals are summed over distinct blob hashes, not rows.** Storage is
  content-addressed, so two imports of the same file are two rows pointing at
  one file; summing rows would over-count the duplicate and evict history to
  reclaim bytes that were never on disk. A shared blob is unlinked only when
  the last row referencing it goes — the same rule `undo_import` already
  follows.
- **Pruning runs after each archived import**, so the archive cannot outrun
  its ceiling between manual passes. A no-op when no limit is set, and a
  failure is swallowed: retention housekeeping must never fail the import it
  is decorating.
- **Only the archive is dropped, never the memories.** `source_for` already
  reads a missing blob as "no source" rather than an error, so a pruned import
  degrades exactly like one made before retention was switched on.
- A row whose `archived_at` will not parse sorts as epoch, so an age limit
  removes it first. Skipping it would make the one row least worth keeping
  permanently unprunable.

### Verified
- `cargo test --workspace`: 1723 passed, 0 failed, across 129 test binaries.
- Age eviction removes the archive and leaves the memories; the size ceiling
  evicts oldest-first and keeps the newest (the one most likely to be drilled
  into); a dry run reports what it would remove and then does not; and with no
  limits set a 4000-day-old archive survives.
- `cargo clippy --workspace --all-targets`: no warnings.

## 2026-08-10 — The refinement ladder: capture → fact → scenario → persona (#208)

### Added
- **`remind_me_promotion_candidates`, `remind_me_promote`,
  `remind_me_persona`, `remind_me_provenance`.** The rungs already existed —
  `capture.rs` holds dialog, `remind_me_decompose` makes facts, `wiki.rs`
  compiles topics, `consolidation.rs` merges duplicates — but every promotion
  was agent-initiated and one-shot. Nothing walked the store asking which
  captures were never decomposed, which facts had accumulated enough for a
  scenario, or which scenarios were stable enough to say something durable.
  `UndecomposedCapture` already existed: the backlog was visible and never
  worked. This is the missing walk.
- **Two new categories**, `scenario` and `persona`, and a target-only
  `promotions` table recording what each promoted artifact was distilled from.
- Nothing here calls an LLM. Candidates are reported, the distillation comes
  back from the calling agent's model — the shape `remind_me_decompose`
  already uses.

### Behaviour
- **Provenance is mandatory.** A promotion with no sources is refused: without
  it a persona statement is unfalsifiable, since you cannot ask what it rests
  on and therefore cannot tell whether it still holds. The table is indexed
  both ways, so `remind_me_provenance` answers "what did this come from" and
  "what was built on this" at the same cost.
- **Demotion is automatic and needs no scheduler.** `remind_me_persona`
  omits any statement whose sources have *all* been superseded or deleted, so
  a fact contradicted through `supersede_contradicting_facts` withdraws what
  was built on it at read time. One surviving source is enough to keep a
  statement. Withheld statements are omitted, **not deleted** — a restored
  fact brings its statement back, and the row remains the record of what was
  once believed and why. `include_demoted` lists what is currently withheld,
  so a statement that quietly stopped appearing is distinguishable from one
  never written.
- **Idempotency lives in the candidate query**, not in the caller's memory:
  each rung excludes sources already promoted at that rung, so a second pass
  over unchanged data finds nothing and a scheduled loop could not
  re-promote forever.
- **Rung 1 reports a backlog but refuses to promote**, naming
  `remind_me_decompose` instead. That tool already links `source_capture_id`,
  applies entity mentions and supersedes contradicted facts; a second write
  path to one rung would be two implementations that drift.
- **Sensitive memories are excluded at *candidate* time, not just at promote
  time.** Refusing only at the end would invite a caller to spend a model call
  on something certain to be rejected. `remind_me_persona` excludes sensitive
  statements with no override, matching `digest.rs`: a persona is assembled to
  be injected rather than asked for.
- Scenarios cluster facts **by shared entity**, not by embedding similarity.
  `consolidation.rs` already clusters on cosine distance to find things that
  are *the same*; this rung wants things that are *related but distinct*, and
  the entity graph is the existing structure that expresses that. Three facts
  is the floor — two is a coincidence, and a lower bar makes the candidate
  list one entry per entity in the store.

### Considered and rejected
- **Excluding `scenario`/`persona` from `extract_batch`**, on the theory that
  derived content re-entering as source content would loop. It would not:
  `extract_batch` writes triples and mentions *on* a memory, it does not mint
  new fact memories, and the scenario candidate query filters on
  `category = 'fact'`. Leaving both annotatable makes scenarios findable by
  entity, which is strictly better.

### Schema
- `promotions` + `idx_promotions_source`, target-only, created by
  `promotion::ensure_schema` on the `vec_embeddings` pattern and registered in
  `schema_test`'s `OWN_ADDITIONS`. `SCHEMA_VERSION` stays at 29. No foreign
  keys: a cascade would erase the provenance explaining why a persona
  statement vanished, which is the record most worth keeping at that moment.

### Verified
- `cargo test --workspace`: 1719 passed, 0 failed, across 129 test binaries.
- `crates/remind_me_core/tests/promotion_test.rs` pins the three properties
  that make the ladder trustworthy rather than merely present: promoting
  shortens the candidate list, provenance walks persona → scenario → fact and
  back up again, and superseding the last source empties the persona.
- `cargo clippy --workspace --all-targets`: no warnings.

## 2026-08-10 — Symbolic compression: a capture skeleton with drill-down (#207)

### Added
- **`remind_me_skeleton_write` / `remind_me_skeleton_read`.** A capture has
  had two altitudes since it existed — the verbatim dialog and a summary —
  and nothing in between. A caller wanting more than the summary had to read
  the whole transcript. A **skeleton** is a third artifact at that missing
  altitude: a Mermaid diagram of the conversation's structure whose nodes
  each name a line range in the dialog. Reading the diagram costs a diagram;
  following one node costs one turn; neither costs the transcript.
- **Drill-down.** `remind_me_skeleton_read { capture_id, node }` returns
  exactly that node's lines. Without `node` it returns the diagram and its
  node map.

### Behaviour
- **Nodes address the dialog by inclusive, 1-based line range, not character
  offset.** The diagram is drawn by the calling agent's model, the way
  `remind_me_decompose`'s facts already are. A model can count lines; a
  character offset wrong by forty is indistinguishable from a correct one
  until someone reads the slice it returns.
- **Ranges are validated against the dialog at write time and the write is
  refused if any is out of bounds** — including a 0 start, so a model that
  emitted 0-based offsets fails on its first node instead of returning one
  line too many forever. A rejected write stores nothing.
- Writing again **replaces**: a capture has one shape, not a history of them.
- A skeleton is stored as a third memory sharing the `capture_id`,
  distinguished by its metadata `type` exactly as the dialog and summary are.
  So `remind_me_get_capture` already carries it (under `other`, an existing
  field documented for precisely this), sync already replicates it, and
  deleting a capture already takes it along. `Capture`'s serialized shape is
  unchanged, so the reference-parity tool's response is untouched.
- `skeleton` joins `dialog` in the `extract_batch` exclusion: Mermaid source
  has no triple in it, and offering one would spend a model call to find that
  out. This is a target-only category, so a shared database sees no
  difference unless skeletons are actually written.

### Verified
- `cargo test --workspace`: 1707 passed, 0 failed, across 128 test binaries.
- `crates/remind_me_core/tests/skeleton_test.rs` asserts the two properties
  that pull against each other: drill-down returns *exactly* its node's lines
  and nothing from the neighbouring turns, and reading the skeleton of a
  120-turn transcript costs **more than 20x less** than the dialog — asserted
  as a ratio so a later change that inlines the transcript fails here rather
  than quietly costing every caller the saving.
- `cargo clippy --workspace --all-targets`: no warnings.

### Fixed
- **`schema_test`'s `OWN_ADDITIONS` now lists #212's archive tables.** They
  were added in the previous entry without being registered here, so the four
  schema tests failed from that commit until this one. The list is the
  mechanism that distinguishes a deliberate target-only table from schema
  drift, and a new one has to be declared to it.

## 2026-08-10 — Raw transcript retention: an addressable L0 archive (#212)

### Added
- **`REMIND_ME_ARCHIVE_DIR` retains the bytes an import was derived from.**
  `extract_messages` pulls `{role, content}` out of a chat export and
  `text_of` then drops `tool_use`, `tool_result`, `thinking` and image
  blocks; the envelope's own `uuid`, `parentUuid`, `sessionId`, per-message
  timestamps and token usage were never read at all. That flattening is
  correct — tool chatter stored as memories buries the recallable facts —
  but it was also terminal. With retention on, the source file is kept
  content-addressed under the configured directory and every memory records
  the byte span it came from, so the discarded material is recoverable
  without changing a single memory the import produces.
- **`remind_me_source { memory_id }`** returns the raw envelope behind a
  memory, capped at 256KB with truncation reported rather than silent. A
  memory marked `sensitive` yields nothing unless `include_sensitive` — the
  raw source discloses strictly more than the memory distilled from it. All
  "nothing to show" cases share one message, so the refusal cannot be used
  to probe which memories are flagged.
- **Off unless configured**, matching the folder watcher (#55), webhook
  (#56) and embedder convention. With `REMIND_ME_ARCHIVE_DIR` unset an
  import is byte-identical to before.

### Behaviour
- Spans are recorded only where one memory traces to one contiguous region.
  JSONL qualifies — one envelope per line — and so does a whole-file
  markdown import. A JSON array of conversations and markdown role-splitting
  do not, and record no span rather than a guessed one: a wrong span would
  hand back some other turn's bytes and look authoritative doing it.
- Offsets are counted over `split_inclusive('\n')`, so a malformed line the
  importer skips does not slide every subsequent span.
- Spans are only recorded when `raw.as_bytes() == raw_bytes` — they index
  the decoded string, the blob holds the original bytes, and the two agree
  only when the decode was not lossy.
- `undo_import` now drops an import's archive rows and blob alongside its
  tracking row, under exactly the same "nothing of this import survives"
  condition the tracking-row delete uses. A blob shared by two imports of
  the same file is unlinked only when the last one goes.
- Archives are node-local and never sync: the tables carry no triggers and
  `sync/` enumerates the reference's tables, not this crate's.

### Schema
- Two **target-only** tables, `import_archives` and
  `import_archive_spans`, created by `archive::ensure_schema` at open time
  in the same way `vectors::ensure_schema` creates `vec_embeddings`.
  Deliberately **not** a column on `chat_imports`: `schema_tables.sql` is
  generated verbatim from the reference and would revert the addition on
  the next `regenerate_schema.py` run. `SCHEMA_VERSION` is untouched at 29,
  and `migration_pending` only iterates reference tables, so reconciliation
  never sees these.

### Verified
- `cargo test --workspace`: all suites pass, 0 failed.
- `crates/remind_me_core/tests/archive_test.rs` asserts the property the
  feature exists for rather than that a file appeared: after importing a
  Claude Code transcript, the memory holds only the flattened text while
  `source_for` returns the `thinking` block, the `tool_use` call,
  `sessionId` and `parentUuid`. Two-line and malformed-line fixtures pin
  that each memory gets *its own* envelope, not the whole file.
- `cargo clippy --workspace --all-targets`: no warnings.

## 2026-08-10 — Raise busy_timeout to 30s to survive concurrent cold-start DB opens (#252)

### Fixed
- **`remote` (MCP server) and `api` (dashboard) crashed together on cold
  start.** They are launched as two independent processes against the same
  SQLite database (`serve-mcp-rust.ps1`). On the current ~427MB `memory.db`,
  both processes cold-opening within moments of each other could hold the
  write lock past `PRAGMA busy_timeout=5000`, so one side lost the race:
  both crashed with `SqliteFailure(DatabaseBusy)` / "database is locked"
  simultaneously, taking down the locally-hosted `remind-me-win`/`remind-me`
  MCP connections until the scheduled task was manually restarted.
  `busy_timeout` is now 30000ms (`crates/remind_me_core/src/db/schema.rs`),
  so one process's open-time checks wait out the other's instead of
  failing. A companion out-of-repo fix staggers the two launches by 5s in
  `serve-mcp-rust.ps1`.

### Verified
- `cargo test -p remind_me_core`: 1276 passed, 0 failed.
- Rebuilt release binary, redeployed to the live scheduled task; clean
  startup log and a real `initialize` MCP handshake against the token URL.

## 2026-08-09 — Discover-lifecycle (SEP-2567, protocol version 2026-07-28) support in the remote connector (#246)

### Added
- **`remind_me_remote` now speaks both Streamable HTTP lifecycles `rmcp`
  3.0.1 implements.** The session-managed one every client through protocol
  version `2025-11-25` uses — `mcp-remote`, Claude Desktop, everything
  ADR-0010 built — keeps working exactly as before: `legacy_session_mode`
  is unchanged, still on by default. `2026-07-28`+ clients get SEP-2567's
  newer "discover lifecycle" instead: a tool call is a single POST with no
  `initialize`/session at all, decided per request from its negotiated
  protocol version rather than by configuration.
- **`InProcessEventStore`** (`crates/remind_me_remote/src/event_store.rs`):
  `rmcp` ships the `EventStore` trait but no implementation of it. Attaching
  one to `build_router`'s `LocalSessionManager` is what makes `GET /mcp`
  (resuming a dropped response stream via `Last-Event-Id`) work at all for
  discover-lifecycle clients, and — traced directly in
  `LocalSessionManager::resume`, not assumed — upgrades legacy-session
  resumption too, from a more limited in-worker mechanism to the
  store-backed one `rmcp` already preferred when available.

### Behaviour
- No client sees any change unless it negotiates protocol version
  `2026-07-28` or later. `2025-11-25` is still classified legacy (SEP-2567's
  own lifecycle cutover is `2026-07-28`, not the version number closest to
  the SEP's own name).

### Verified
- A `2026-07-28` client round-trips a real mutating tool call
  (`tools/call`), a resource read (`resources/read`), and a prompt listing
  (`prompts/list`) in one POST each, no session, driven through the real
  HTTP router (`crates/remind_me_remote/tests/http_test.rs`).
- The OAuth-enabled router (an issuer configured) authenticates a
  `2026-07-28` discover-lifecycle request via bearer token
  (`crates/remind_me_remote/tests/oauth_test.rs`) — auth-gating and
  lifecycle dispatch compose correctly.
- `GET /mcp` with `Last-Event-Id` resumes a dropped discover-lifecycle
  response stream with no session at all, replaying the missed result —
  driven through the real router and `InProcessEventStore`, not just
  unit-tested against the store directly.

### Docs
- `docs/adr/0017-sep-2567-discover-lifecycle-shared-event-store.md`.

## 2026-08-09 — Every per-user file now resolves under one directory, hyphen not underscore (#228)

### Fixed
- **The wiki root, ICS feed token, API key store, connector token, and
  OAuth state file** all now resolve under the same directory
  `db::resolve_db_path` already uses (`$REMIND_ME_MCP_DIR` or
  `~/.remind-me`), via new `db::resolve_memory_dir`/
  `resolve_memory_dir_child` helpers. `wiki_fs.rs`, `ics.rs`, and
  `api_keys.rs` were still hardcoding `~/.remind_me` (underscore) —
  `#219`'s own release note claimed that directory was gone; it was only
  gone from the database path. `remote.rs`'s connector token and OAuth
  state (`#243`) already pointed at the hyphenated directory, but with no
  fallback for existing data — retrofitted with the same helper below.
- **A user with existing data under the old `~/.remind_me` (underscore)
  directory does not lose it.** If the new hyphenated location for a given
  file doesn't exist yet but the old underscored one does,
  `resolve_memory_dir_child` reads from the old location instead — read
  only, nothing is migrated or written to the old directory. An explicit
  `REMIND_ME_MCP_DIR` override opts out of the fallback entirely: a custom
  directory has no "legacy" counterpart to fall back to.
- Confirmed this wasn't hypothetical: this exact fix was written against a
  machine with both `~/.remind_me/wiki` and `~/.remind-me/wiki` already
  present, exactly the drift this issue describes.

### Verified
- `resolve_memory_dir_from`'s precedence (mirrors `db_path_test.rs`'s
  existing coverage of `resolve_db_path_from`) and
  `resolve_memory_dir_child_from`'s full fallback matrix — neither location
  exists, only the new one, only the legacy one, both (new wins), an
  `REMIND_ME_MCP_DIR` override opts out, works for a plain file and not
  just a directory — against real scratch directories
  (`crates/remind_me_core/tests/memory_dir_test.rs`).
- A regression guard: a test that walks every `crates/*/src/**/*.rs` file
  and fails if the quoted literal `".remind_me"` appears in real code
  anywhere outside `db/mod.rs`'s own allowlisted fallback constant.

## 2026-08-08 — One setting makes this a drop-in MCP server

### Added
- **`REMIND_ME_DEFAULT_RESPONSE_FORMAT`** (#226), `json` (default) or
  `markdown`. With `REMIND_ME_MCP_DIR` from #219, these are now the two
  settings that make this binary substitutable for `remind_me`'s MCP server:
  same database, same output.
- **`configure --default-format json|markdown`**, which writes it into every
  MCP client entry — the same place `REMIND_ME_DB_PATH` is written. Validated
  at parse time, because a typo baked into every client config would otherwise
  be silently ignored by the server and look like the flag did nothing. Only
  written when asked for, so a later change to the shipped default can still
  reach anyone who ran `configure` without it.

### Scope — deliberately narrow
The setting moves **only the twelve tools from #211**, for which the reference
has no `response_format` at all: it returns Markdown and offers no JSON, so the
parameter is a pure addition here and JSON was chosen to keep this port's
existing callers working (#206). That choice is right for this port's callers
and wrong for anyone substituting it into a client configured against
`remind_me`, and one default cannot serve both. This is the switch.

**Tools that mirror a reference input model are untouched by it.** After #224
they already use that model's own default — Markdown for `search`, `list`,
`wiki_list`, `stats`, `history`, `digest`, `list_reminders`; JSON for
`vitality_report`. Making `vitality_report` render Markdown because someone
asked for "markdown defaults" would move the port *away* from the reference,
which is the opposite of the point. A test pins exactly this.

### Behaviour
- Unset leaves every byte as it is today — asserted, and the reason this is
  additive rather than a breaking change.
- A per-call `response_format` argument still wins, in both directions.
- A typo, a blank, or any unrecognised value resolves to **JSON**, not
  Markdown. Failing toward the documented default matters more than being
  lenient: a misspelling that silently enabled Markdown would change output for
  someone who believed they had configured nothing.

### Verified
Three sabotages each fail the suite (exit 101): ignoring the switch entirely,
letting it leak into a reference-mandated default, and making a typo select
Markdown. The third did not apply on the first attempt — the substitution-count
assertion caught the bad regex rather than reporting a guard that had not run.

The env var is process-global, so its tests hold a mutex and restore what they
found. One pre-existing test read the variable *without* the lock, which made
it race the tests that set it; it was removed rather than locked, being an
exact duplicate of the unset case. Ten consecutive multi-threaded runs clean.

## 2026-08-08 — Four tools stop ignoring `response_format`

### Fixed
- **`remind_me_search` and `remind_me_list` honour `response_format`** (#224).
  Both input models already carried the field, already defaulting to Markdown
  exactly as the reference's do — the value was parsed correctly and then
  discarded when the dispatch serialized JSON regardless. A caller passing
  `{"response_format": "markdown"}` got a *successful* JSON response.
- **`remind_me_wiki_list` and `remind_me_vitality_report` gained the parameter**,
  which they had no way to express at all.
- All four now advertise `response_format` in their `tools/list` schema. None
  did before, so a caller reading the schema had no way to learn it existed.

### Changed
- **Default output is now Markdown for `search`, `list` and `wiki_list`**,
  matching `MemorySearchInput`, `MemoryListInput` and `WikiListInput` in the
  reference. **This changes what existing callers of those three receive** —
  same class of break as #220's CLI `search` change, and equally loud. Pass
  `"response_format": "json"` to keep the old output.
- `remind_me_vitality_report` still defaults to JSON, because
  `VitalityReportInput` is the one reference model that does. Its default was
  already right, by absence rather than intent; Markdown was simply
  unreachable.

### Not changed
- **The twelve tools from #211 keep their JSON default.** The reference has no
  `response_format` for those at all — it returns Markdown and offers no JSON —
  so the parameter is a pure addition here and JSON keeps every existing caller
  working (#206). There is no single global default and there should not be:
  tools mirroring a reference model take that model's default, additive tools
  take JSON.

### Corrected
This started as #225, filed claiming that four tools defaulting to Markdown
were an accident of the enum's `#[default]` and should be flipped to JSON.
They were not an accident — `stats`, `history`, `digest` and `list_reminders`
are the tools that were ported *faithfully*, and flipping them would have
introduced the divergence the issue thought it was removing. `HistoryInput`
even carries a comment saying so. #225 is closed as not-a-bug with the full
per-model mapping; #224 was widened to the tools that are genuinely wrong.

Observation established what the port did; only the reference could establish
what it should do.

### Verified
Driven through `handle_request` rather than by reading dispatch arms — the bug
was invisible in both the input model and the struct definition, and only the
returned text showed it. Five sabotages each fail the suite (exit 101):
restoring the pre-fix drop on `search` and on `list`, flipping `wiki_list` to
JSON, flipping `vitality_report` to Markdown, and forcing unknown format values
to a global JSON instead of the tool's own default.

The Markdown rendering of `search` is deliberately **less** than the
reference's: the per-hit method badge, `distance`, the `_Tiers: …_` footer and
the `verbose` rank line all need search-pipeline signals this port does not
track. The renderer says so at its definition rather than inventing substitutes
that would look right and mean something else.

## 2026-08-07 — The gap analysis catches up, and admits what it missed

### Changed
- **`gap-analysis.md` refreshed** against target `68ae0a9` / reference
  `f199a11`. Surface counts re-derived from both codebases rather than carried
  forward, which corrected two of them: target-only tools are **2**, not 1
  (`remind_me_entity_upsert` and `remind_me_wiki_import`), and the route
  comparison needs care because `/api/reminders/{token}.ics` is served by prefix
  dispatch and has no matching string literal — a naive diff reports it missing.
- **The headline now carries its caveat.** "100%" in that table has always meant
  names and paths, never responses. The document said "surface parity" on
  2026-08-05 and was correct; the sweep that followed found ~40 divergent
  response fields behind those same matching names. Two more instances are now
  recorded alongside it: #167 closing a missing subcommand while leaving missing
  flags, and a drop-in claim that was true for data and false for
  configuration.
- **New "Deliberate divergences" section.** Eight places the port knowingly
  differs — `response_format` defaults, CLI `search` output, id format, vector
  store, sync cursor advance, the hub's trailing-zero migration,
  `estimated_tokens`, Unix sidecar teardown — each with its reason and ADR. They
  were scattered across ADRs and release notes; nowhere did one list say
  "parity does not mean identical, and here is exactly where".
- **New "What is guarded, and what is only true" section.** The schema version
  is checked per-PR and daily. Tool lists, route lists, response fields and CLI
  flags are checked only when someone re-runs the analysis by hand — and all
  three 2026-08-07 findings lived in that second category. That gap is larger
  than any specific unported feature.
- The C1 row records that it closed at the wrong boundary: scoped to a missing
  *subcommand*, it left the missing *flags* on the two that already existed.

### Method
The section on the drop-in verification says plainly that none of the three
findings came from reading either codebase — two prior revisions of this
document did exactly that and missed all of them. Running the two
implementations against one database found them in an afternoon.

Two things noticed in passing are recorded rather than filed, so they are not
re-discovered as novel: `MemoryListInput`'s derived `Default` yields `limit: 0`
because the serde attribute only applies when deserializing; and
`remind_me_search` in the MCP dispatch layer ignores `response_format`
entirely, unlike the twelve tools fixed in #211. Both were re-verified against
current `main` before being written down.

## 2026-08-07 — Two id formats in one database, now on purpose

### Added
- **`docs/adr/0016`: memory ids are opaque** (#217). `remind_me` writes
  `sha256(content + timestamp)[:12]`; this crate writes `mem_` plus a uuid4.
  Both land in the same `memories.id` column of the same shared database, and
  each side reads the other's fine — `id` is opaque `TEXT` with no length
  constraint and no parsing anywhere. The ADR states the rule that was only
  ever implicit: the `mem_` prefix is not a contract, length is not a contract,
  ids are not derivable, and nothing may branch on any of it.
- **`id_format_test.rs`**, which drives reference-shaped ids through the real
  read, update, delete and list paths rather than inspecting the generator — a
  generator test would keep passing if `get_memory_by_id` started assuming a
  prefix. Includes a row whose id is neither hex nor prefixed nor 12
  characters, because that is what breaks first if anything starts pattern
  matching.

### Not changed
- **Neither scheme.** Adopting the reference's was the obvious candidate and is
  rejected on the merits: its id is a function of content plus a timestamp, so
  two identical memories added in the same timestamp resolution collide on
  exactly the inputs a duplicate shares. uuid4 cannot. It would also fix
  nothing retroactively — every `mem_` row already written keeps its id — so
  the database would still hold two formats, bought at the price of a collision
  mode in a column nothing parses.
- **Entity and relation ids are deliberately outside this rule** and continue
  to match the reference byte for byte: `sha256(normalized_name)[:12]` and
  `sha256("subject|relation|object")[:12]`. There the determinism *is* the
  mechanism — it is how two peers agree on one entity without coordinating — so
  a divergence would split an entity in two across a sync. A test now pins
  three of those values against output computed by `remind_me` v1.54.0 itself.

### Verified
Three sabotages, each failing the suite (exit 101): making `get_memory_by_id`
require a `mem_` prefix, switching id generation to the content-derived scheme,
and dropping normalisation from `entity_id`. The first of them initially failed
to apply at all — the substitution-count assertion caught the bad regex rather
than letting a no-op masquerade as a verified guard.

## 2026-08-07 — `add` and `search` stop eating their own flags

### Fixed
- **`add` takes `--category` and `--tags`; `search` takes `--limit` and
  `--json`** (#216). Both subcommands did `args[2..].join(" ")`, so every
  argument became the content or the query — flags included. `add "note"
  --category engineering` stored the literal string
  `"note --category engineering"` in category `general`, exited 0, and printed
  a success line. `search "fact" --limit 1` returned exactly what no flag
  returned, because the limit stayed hardcoded at 20 and `"--limit 1"` was part
  of the query.
- **Unknown flags are now rejected** rather than stored. This is the part that
  made the bug invisible: `argparse` refuses an unrecognised flag, but a `join`
  cannot, because every argument is valid text. The only way to see the failure
  was to read the row back.
- `--` ends flag parsing, so content that genuinely starts with dashes is still
  expressible.

### Changed
- **`search` now prints Markdown by default, with `--json` opting in.**
  Previously it always printed JSON. This matches the reference's `_cmd_search`
  *and* this CLI's own `list`, which has defaulted to Markdown since #167 — the
  two subcommands disagreed with each other in the same binary. **A script
  piping `rusty-remind-me search` into a JSON parser needs `--json` added.**
  The break is loud rather than silent: the output looks completely different
  immediately.
- Markdown search output deliberately drops the scores, because the reference
  renders search hits through the same `_fmt_memories` it uses for `list`.
  `--json` still carries the full result — score, per-signal components, and
  all. Inventing a richer Markdown layout here would have been a divergence
  introduced by the port rather than inherited from the reference.
- `--limit` is bounded on `search` exactly as on `list`: out of range is an
  error, not a silent clamp, so a caller who asked for 500 is told they cannot
  have it rather than handed a short page.

### Deliberately not matched
The reference declares a single positional, so `add one two` is an error there.
Here the words still join, which is what this CLI already did and what unquoted
shell input produces. A superset, kept so working invocations keep working.

### Verified
Against stored rows, not exit codes — the old bug exited 0. `add "written by
the rust port" --category engineering --tags work,important` now stores exactly
that content, in `engineering`, with both tags; `search --limit 1 --json`
returns one result; an unknown flag on either subcommand exits 1.

Five sabotages each fail the suite (exit 101): restoring the pre-fix `join` on
`add`, re-hardcoding `search`'s limit, accepting unknown flags as content,
keeping blank tags, and defaulting `search` to JSON. Each asserted its own
substitution count, so a regex matching nothing could not pass as a guard.

## 2026-08-07 — Both implementations can finally find the same database

### Changed
- **The default database is now `~/.remind-me/memory.db`** (#218), matching the
  reference. It was `remind_me.db` *relative to the current working directory*,
  so the same command run from two directories was two separate stores — and
  neither was the file `remind_me` opens. **This is the breaking part of this
  change**: an existing store sitting in a working directory will no longer be
  found. Point `REMIND_ME_DB_PATH` at it, or move it to the new default.
- **`REMIND_ME_MCP_DIR` is now honoured**, resolving `$REMIND_ME_MCP_DIR/memory.db`
  exactly as `config.py:122` does. This is the reference's own variable, so one
  setting now aims both implementations at one file.
- `REMIND_ME_DB_PATH` still works and still wins when both are set. It names a
  file rather than a directory, so it is strictly more specific — and every MCP
  client entry `configure` has ever written sets it, so dropping it would have
  relocated those installs.
- `configure` no longer writes a third path of its own. It defaulted to
  `~/.remind_me/remind_me.db` — underscore, and a filename neither the runtime
  default nor the reference used — so a configured client and a bare
  `rusty-remind-me` opened different databases. Both now call one resolver.
- A leading `~` is expanded in both variables, as the reference's `expanduser`
  does. Not cosmetic: `configure` writes these into MCP client JSON, where no
  shell expands anything, and a literal `~` would create a directory named `~`.
- A blank variable counts as unset, which is how "unset" arrives from many
  process managers. Previously `REMIND_ME_MCP_DIR=""` would have resolved to the
  relative path `memory.db` — a store in the working directory that looks empty
  rather than misplaced.

### Why this was worth a breaking default
Tenet 3 promises drop-in interoperability, and the schema delivered it — both
sides already read and write each other's rows in one v29 file without either
migrating it. Locating the file was the part that did not work, and it failed
*silently*: setting the port's variable against the reference is ignored, so
both commands succeed, print sensible output, and operate on different
databases. That is how a test write landed in a real memory store while this was
being investigated.

### Verified
Not by comparing resolved paths. The reference wrote a memory with only
`REMIND_ME_MCP_DIR` set; the port listed it back through the same variable, wrote
its own row, and the reference read both — schema still 29. Separately, the same
unconfigured command run from two different directories now reaches one store and
leaves no stray database in either.

Each guard was checked against the pre-fix behaviour: dropping `MCP_DIR` support,
restoring the underscore directory, reversing the precedence, treating blank as
set, and removing tilde expansion each fail the suite (exit 101), with every
sabotage asserting its own substitution count so a regex that matched nothing
could not pass as a verified guard.

### Also
`cloud_backup_test.rs` set `REMIND_ME_MCP_DIR` against code that never read it —
`backup::backup_dir` derives from the open database's own path. Removed rather
than left decorative, now that the variable means something.

## 2026-08-07 — The event test stops asserting an order nothing promises

### Fixed
- **`each_mutation_kind_emits_its_own_event` compares a multiset, not a
  sequence** (#210). `events::emit` posts each event on its own thread, so
  three mutations in a row race to the socket; the test read three messages
  and asserted they arrived `created, updated, deleted`. That held almost
  always — each thread is spawned a little after the last — and stopped
  holding on a loaded machine, which is exactly when a test suite should be
  trusted least. Sorting before the comparison drops the ordering claim and
  keeps every claim the test was actually there to make: each mutation emits
  one event, of the right kind, with no extras.

### Not changed
- **Delivery is still unordered.** Serialising it behind a single queue would
  make the old assertion true, but ordered webhook delivery is a promise no
  documentation makes and no caller was told it could rely on. Adding the
  guarantee is a separate decision from fixing a test that assumed one.

## 2026-08-07 — The Rust toolchain is pinned, so local and CI lint identically

### Added
- **`rust-toolchain.toml` pinning 1.97.0** with `clippy` and `rustfmt`. CI
  resolved Rust with `dtolnay/rust-toolchain@stable` and a developer used
  whatever they had; those drift, and the drift is invisible until CI fails.
  In the container that produced #211, clippy **0.1.94** locally and **1.97.0**
  in CI disagreed about `useless_borrows_in_formatting`, which does not exist
  in 1.94 — a clean local run and a red CI run were both accurate reports of
  different compilers (#213).
- `rust-version = "1.94"` on the workspace. Deliberately the oldest toolchain
  this workspace has been *observed* to build and test with, not a bisected
  minimum; the true floor is probably lower, and claiming a number nobody has
  run would be worse than a slightly conservative one. Distinct from
  `rust-toolchain.toml`, which says what we build with rather than what a
  consumer needs.

### Changed
- Both CI jobs install via `rustup toolchain install`, which reads the
  toolchain file, replacing `dtolnay/rust-toolchain@stable`. One source of
  truth rather than a workflow and a developer's machine guessing separately.

### Verified
The pin was checked by demonstrating it changes the verdict, not merely that
it installs: a probe containing exactly #211's redundant borrow **passes**
clippy with the file removed (1.94) and **fails** with it restored (1.97).
That is the blind spot, reproduced and closed.

The whole gate — fmt, build, test, clippy, `--features pdf`,
`--features cloud-backup`, schema-drift — passes under 1.97, so the pin
uncovered no latent lint debt.

Upgrades are now deliberate: bump `channel`, open a PR, and its CI run is the
test. That is the point — a toolchain change becomes something visible in a
diff and revertible, rather than arriving on whoever opens the next PR.

## 2026-08-07 — Markdown is available from twelve more tools, JSON stays the default

### Added
- **`response_format` on twelve tools that previously had no choice** (#206):
  `add`, `update`, `revert`, `set_reminder`, `save_search`,
  `list_saved_searches`, `server_status`, `check_update`, `reindex`,
  `auto_capture`, `wiki_compile`, `wiki_read`. The reference returns Markdown
  from these and offers no JSON — ten have no `response_format` field at all
  and four take no parameters whatsoever. This port returned JSON and offered
  no Markdown. Both were half a surface.
- A `render` module holding the Markdown formatters. Presentation only: each
  takes an already-computed response, so a rendering bug can misreport but
  cannot corrupt.

### Changed
- **Nothing, for existing callers.** `response_format` defaults to `json`,
  which is what these twelve already returned. Markdown is purely additive.
  The reference's own default is Markdown, so the *defaults* still differ —
  flipping this would break every current caller to imitate a limitation.
- `remind_me_history` is deliberately untouched: it already offered both and
  already defaulted to Markdown, so a JSON default would be the one regression
  in a change that is otherwise a pure addition.
- `render::server_status` takes the **enriched** status value rather than the
  bare `ServerStatus`. The dispatch layer overwrites `webhook`, `sync_peer`,
  `sync` and `remote` with live state the core crate cannot see, so rendering
  from the struct would have made Markdown report less than JSON for the same
  call.
- Two existing tests asserted these tools' schemas had *no* properties. Updated
  to assert the properties are exactly `["response_format"]` — the original
  intent was "takes no arguments", and naming the key keeps the guard as strict
  rather than loosening it to "some properties".

## 2026-08-06 — The folder watcher actually runs

### Fixed
- **`Watcher::scan_once` now has a driver** (#203). It was implemented and
  covered by tests, and nothing in the binary called it — no loop, no thread.
  Watched directories were configured, reported as `enabled`, and never
  scanned. `remind_me_watch_status` compounded it by building a *fresh*
  `Watcher::from_env()` to report on, so `scans` and every file counter read
  zero from an object created microseconds earlier.

### Added
- `watcher::start_watcher_for`, returning a `WatcherHandle` whose `stop()`
  joins — the same shape as `scheduler::SchedulerHandle`, deliberately, so two
  background loops in one process do not have two different lifecycles. Started
  in `main` beside the scheduler and stopped before the database is torn down,
  so an in-flight scan cannot still be writing.
- `watcher::live_status`, which both status surfaces now consult **before**
  falling back to a freshly built watcher. This is what makes `running` mean
  something rather than being a constant.

### Notes
- Conditional, unlike the scheduler: the watcher has an explicit enable switch,
  so no directories means no thread. An in-memory database also declines — the
  loop opens its own connection by path, and `:memory:` would hand it a
  different, empty store.
- `Stop` moved to `pub(crate)` and is shared with the scheduler rather than
  duplicated; both need "sleep for an interval, wake immediately on shutdown".
- The registry is cleared **after** the join, not before: until the thread has
  finished it really is still running, and a `running: true` outliving its
  thread would be the same misreport in a new place.

## 2026-08-06 — Response envelopes match the reference across six tools

### Fixed
- **`remind_me_list` reports `count`** (#201) — this page's size, alongside
  `total`, which is how many exist behind it. The reference's shared list
  envelope is `{count, memories, total}` and a client written against it reads
  `count`.
- **`remind_me_annotate` reports `annotated`**, so "did that work?" does not
  require measuring an array.
- **`remind_me_export_memories` reports `status`** (`"ok"` on the success path).
- **`remind_me_sync_reconcile` emits `hint` rather than `reason`** on the
  unavailable branch. A wire rename only — the field keeps the name that
  describes what it holds.
- **`remind_me_watch_status` reports `running` and `pending_wiki_compile`.**

### Known limitation, now visible rather than implied
`running` is **always `false`**, and that is the truth rather than a
placeholder: `Watcher::scan_once` is implemented and tested but nothing in the
binary drives it, so `enabled: true` meant "directories are configured", never
"files are being ingested". Until #203 lands, `scans` and the file counters are
structurally zero. Reporting that plainly is the point.

### Also noted
`MemoryListInput::default()` derives `limit: 0`, which `list_memories` clamps to
`LIST_LIMIT_MIN`, while serde's default for an omitted `limit` is 20 — the same
struct answers "what is the default limit?" two different ways depending on how
it was constructed. Out of scope here; recorded so it is not rediscovered as a
mystery.

## 2026-08-06 — Search reports its token budget instead of trimming in silence

### Fixed
- **`remind_me_search` now returns `total_candidates`, `returned`, `trimmed`,
  `tokens_used` and `budget`** (#200). The port already implemented token
  budgeting — `MemorySearchInput::token_budget` and `trim_by_token_budget` —
  and then discarded every number it computed, so a search that dropped half
  its results was indistinguishable from one that returned everything. A caller
  inferring "this is everything that matched" was silently wrong, with no
  signal available to tell it otherwise. That is worse than not having the
  feature: an absent feature is visible, a silent one is not.
- `trimmed` is a **count**, matching the reference, not a boolean. "Three were
  cut" and "something was cut" are different answers, and only one tells a
  caller whether raising the budget is worth it.

### Changed
- `trim_by_token_budget` returns a `TrimOutcome` carrying the counts.
  `search_memories_with_embedder` became a thin wrapper that drops them, so the
  ten existing call sites that want a plain `Vec` are untouched.

### Not ported, deliberately
- `tier_breakdown` needs the reference's hybrid-search tier model, which this
  crate does not have, and `dormant_excluded` would need a second count query
  on every search — the dormancy filter is a SQL predicate here, so the
  excluded rows are never materialised. Both are recorded in #200 rather than
  approximated.
- The token estimate keeps this crate's `.max(1)` per result. The reference
  uses a bare `len / 4`, which estimates **zero** for content under four
  characters, so an unbounded number of very short memories can enter a
  budgeted response there. That divergence changes which memories come back
  rather than only the reported number, so it was left alone rather than folded
  into a reporting fix.

## 2026-08-06 — Memory JSON carries the six fields it was dropping

### Fixed
- **`memory_type`, `status`, `node_id`, `client`, `source_capture_id` and
  `deleted_at` now reach a client** (#198). All six were already stored in this
  crate's own database and then dropped on the way out, so the serialised
  memory carried 22 fields where the reference's carries 28.
- `memory_type` was the sharp end. `reference` had just been added as an eighth
  type, and a client talking to this port could not see *any* memory's type —
  `remind_me_reclassify` wrote a value nothing could read back.

### Added
- **`memory_json_test.rs`, which derives the expected key set from the live
  schema** rather than restating it. The reference builds its payload as
  `dict(row)` over a `SELECT *`, so it tracks the schema automatically; a fixed
  Rust struct cannot, which is why six columns went missing with no single
  change causing it and no test noticing — every existing test compared this
  crate against itself. The guard runs both directions: a column with no field
  fails, and a field with no column fails too.

Worth recording, because it made the earlier gate misleading: `cargo build
--workspace` passed the whole time. Five `Memory` struct literals live in
`#[cfg(test)]` code and test files, which `build` does not compile, so the
first honest signal came only from `cargo test`.

## 2026-08-06 — Contradiction candidates report their shared entities

### Added
- **`shared_entities` on each candidate pair** (#196), matching the reference.
  The field is the answer to "why am I being shown these two?" — the candidate
  query joins on `memory_entities`, so the entity overlap *is* the reason the
  pair surfaced. Without it a caller saw two memories and no indication of what
  connected them, and had to re-derive the join the producer had already done.
  Which entity is shared changes how the conflict reads.

Not part of the 27 → 29 drift: this came in with the reference's FT-30 and was
missed at the time, because the parity sweep compared tool *names* and route
lists rather than response field sets. Nothing has yet diffed response fields
between the two implementations, which is why it sat unnoticed — that sweep is
a larger piece of work and is recorded in #196 rather than done here.

## 2026-08-06 — CI fails when the schema version drifts from the reference

### Added
- **`scripts/check_schema_drift.sh`**, run by a new `schema-drift` CI job.
  Compares this repo's `SCHEMA_VERSION` against `remind_me`'s
  `_SCHEMA_VERSION` on its default branch. Nothing previously failed when the
  reference bumped and the port did not: every test here compared the port
  against *itself*, so the 27 → 29 drift was found by hand, a day late.
- **A daily schedule**, plus `workflow_dispatch`. The job compares against
  another repository, so unlike every other job here it can go red with
  nothing in this repo changing — which is precisely how the drift opened, and
  a PR-only trigger would only notice the next time someone happened to open
  one.

### Changed
- The check distinguishes **"the versions differ" (exit 1)** from **"the check
  could not determine them" (exit 2)**, and never treats a failed extraction as
  agreement. Both constants are matched with line-anchored patterns, and it
  refuses to proceed unless each matched *exactly one* line — a renamed or
  reformatted constant fails loudly rather than comparing two empty strings,
  finding them equal, and reporting parity. All six paths are verified: in
  parity, drifted, constant renamed on either side, two definitions, and
  reference file missing.

Two bugs were caught in the check itself before it landed, both of which would
have made it report the wrong answer: the version extraction pulled the `32`
out of `i32` rather than the value after the `=`, and the `cleanup` EXIT trap's
`&&` chain returned 1 when there was nothing to clean, overwriting the script's
exit status — so it failed CI on the *in-parity* path.

## 2026-08-06 — Schema 29: the `reference` memory_type and the client sequence cursor

Closes the parity drift that opened when `remind_me` merged its issues #167
and #220. `SCHEMA_VERSION` moves 27 → 29; the schema SQL is regenerated from
the reference rather than hand-edited, per ADR-0007.

### Added
- **A `reference` memory_type**, with `get_decay_rate("reference") = 0.03` and
  `get_type_prior("reference") = 0.95`. This mattered more here than upstream:
  the two implementations share a database by design (ARCHITECTURE.md Tenet
  3), so before this a `reference` row written by `remind_me` and read by this
  crate fell through the decay table's catch-all and aged at 0.10 — over three
  times the intended rate — silently, in a store both sides are supposed to
  read identically.
- **The v28 → v29 refiling**, moving memory-palace imports off `fact`. It is
  the one step in the reconciler that is version-gated rather than idempotent,
  and deliberately so: every other phase converges on re-run by construction,
  but this is a *reclassification*, and a user who moves one of these rows
  back to `fact` must not have it silently refiled on the next open. The
  reference gets that for free by replaying a ladder once; this crate
  reconciles on every open, so the guard is explicit.
- **The client half of the hub-sequence pull cursor** (`sync_log.last_pull_seq`,
  schema v28). The hub has served `since_seq` since the sequence column
  existed, but nothing sent it, so the bug it exists for stayed live: a node
  back online after a fortnight pushes records still stamped with old
  `updated_at` values, which sort *behind* every other node's already-advanced
  cursor and are permanently invisible. `pull_remote` now probes each remote
  once and then pulls by sequence. `sync_repair` clears the verdict, which is
  the documented path after upgrading a hub.

### Changed
- One deliberate divergence from the reference: only records that **actually
  applied** may advance the sequence cursor. The reference advances over every
  record received, stored or not. Advancing past a record that failed to apply
  strands it precisely the way a legacy cursor strands a late push — the bug
  this cursor exists to fix — and this crate's legacy path already had the
  stricter rule.
- `REFERENCE_DECAY_RATE` has a single definition. The reference must duplicate
  the constant, because its `vitality` imports `db` and importing back is a
  cycle, and it guards the copy with a drift test; between modules of one
  crate there is nothing to guard.
- **`remind_me_contradiction_candidates` can page past the first result.** The
  query ordered by `(id_a, id_b)` but took no cursor, so every call returned
  the same first page and a queue of tens of thousands of pairs had exactly
  `limit` reachable rows. It now accepts an `(after_a, after_b)` keyset and
  returns `next_after_a`/`next_after_b`/`has_more`. A keyset rather than an
  offset because the pair set is derived from live memories, so an edit between
  calls shifts an offset's window and silently skips or repeats rows. Half a
  cursor is refused rather than ignored — silently paging from the start while
  the caller believes it is resuming is the same invisible no-progress failure,
  only harder to spot.
- `gap-analysis.md`'s headline table said the schema versions matched at 27.
  They did when it was written; they had not since the reference merged its
  #167. The row now reads 29/29 and a new section records the drift and how it
  was closed.

## 2026-08-06 — OAuth state is written atomically, and failures are reported

### Fixed
- **`OAuthStateStore` writes atomically** (#160). It truncated the real path
  in place, so a concurrent reader could observe an empty or half-written
  file — which is how a just-issued token could read back as absent. Now it
  writes a sibling temp file, fsyncs, and renames: a reader sees the complete
  old file or the complete new one.
- **Write failures propagate instead of being swallowed.** Every mutator
  returns `io::Result`, and `issue_tokens` refuses to hand back a token pair
  it could not persist. A client holding a bearer token the server will reject
  is a worse failure than a refused issuance, and far harder to diagnose.
- **A test was running `remove_dir_all("/tmp")` on every run.** This is what
  actually caused #160's reported ~1-in-8 flake: `cleanup()` takes
  `store.path().parent()`, and one caller passed a store built *at* the test
  directory, so the parent resolved to the temp root and the test deleted
  every concurrently-running test's state directory. `cleanup` now refuses to
  remove the temp root.

### Changed
- Permissions are set on the temp file **before** the rename, so the state
  file never exists at its real path with default permissions, not even
  briefly. The old write-then-chmod order left that window on every write.
- The read path's eight-attempt retry loop and the write path's ten-attempt
  retry-and-verify loop are **gone**. Both existed to paper over the torn
  writes above; with an atomic rename there is nothing left to wait out.

### Notes
- Verified rather than assumed. The torn-write test fails with
  `observed a state file without the anchor token` when the write is reverted
  to truncate-in-place, and the previously-flaky suite now passes **30 of 30**
  consecutive runs against a reported 1-in-8.

## 2026-08-05 — `configure` writes the sync environment

### Added
- **`rusty-remind-me configure --node-id ID --hub-url URL`** now writes the
  full sync environment into every client config it manages, not just the
  database path. `--peer-port`, `--sync-interval` and `--db-path` too.
- **`REMIND_ME_CLIENT` is now set per client** — `claude-desktop`, `cursor`,
  `antigravity`, `mcp`, `claude-code`. It was never set at all, so the hub
  recorded every memory as written by `unknown`; `/stats` can now answer which
  app a memory was typed into.

### Changed
- **`client-setup.sh` delegates to `configure`** instead of building its own
  entry. It keeps only what genuinely needs a shell — prompting for the secret
  without echo, the SSH tunnel, and Claude Code's `~/.claude.json` (merged with
  a backup, since it holds unrelated state). The Claude Code entry is **read
  back** from what `configure` wrote rather than constructed a second time, so
  the two cannot drift; only `REMIND_ME_CLIENT` differs.

### Security
- **There is deliberately no `--secret` flag.** The secret comes from
  `REMIND_ME_SYNC_SECRET` in the environment, because argv is world-readable
  through `/proc` and is kept in shell history. Passing `--secret` produces an
  error that explains this rather than an "unknown flag". `client-setup.sh`
  keeps its documented `--secret` for compatibility but warns when it is used.
- Without `--apply-code`, the printed Claude Code entry has the secret
  **redacted** — the written files need it, a terminal scrollback does not.

### Notes
- A partial sync triple is now an **error**, not a config that looks written
  and never syncs. That includes a lone `REMIND_ME_SYNC_SECRET` in the
  environment, and a whitespace-only secret.
- Verified by differential rather than inspection: a node started with exactly
  the environment `configure` wrote reports `sync_enabled: true`, and the same
  binary without it reports `false`.

## 2026-08-05 — Hub deployment packaging

### Added
- **`Containerfile`** — a multi-stage Rust build producing a **~30 MB**
  non-root image (the Python hub's is `python:3.12-slim` plus fastapi,
  uvicorn and psycopg). Dependencies build in a cached layer, so editing hub
  code rebuilds in seconds.
- **`setup.sh`** — `install` / `restore` / `status` / `update` for rootless
  Podman, plus `--sqlite` for a hub with no database server at all.
- **`client-setup.sh`** — node id, hub URL, secret, optional SSH tunnel with a
  dedicated key and systemd user service, and the Claude Code MCP entry.
- **`deploy/`** — Podman Quadlets, Docker Compose, Fly and Railway templates,
  each in both Postgres and SQLite flavours where that makes sense, plus env
  examples and a README.
- **`rusty-remind-me-hub --health-check`** — a loopback `/health` probe that
  exits 0/1, so the image can carry a `HEALTHCHECK` without installing curl
  into the runtime layer purely to make one request.
- **`crates/remind_me_hub/README.md`** — configuration, routes, cursors, the
  `origin_node` rule, operating commands and the security posture.

### Changed
- **CI sets `REMIND_ME_HUB_REQUIRE_POSTGRES=1`** on the Postgres test step. A
  skipped Postgres test reports as *passed* and cargo hides the `SKIP` line, so
  losing the service container would have looked identical to a clean run. That
  is now a hard failure.

### Notes
- **The image build context is the workspace root**, not the crate directory —
  the hub is one crate in a Cargo workspace and the build needs the root
  `Cargo.toml`/`Cargo.lock`. Every template passes the right context; it is
  documented because a hand-run `podman build crates/remind_me_hub` fails in a
  way that does not explain itself.
- The image was **built and run for real**, both backends, including a
  push/pull round-trip and a row verified in Postgres — not merely written.
  Two bugs surfaced that way: a missing stub for the `watchdog_stack_probe`
  bin, and cargo linking the stub `remind_me_hub` lib because `COPY` preserves
  source mtimes.
- SQLite deployments use a named volume or `:U`, because the image runs as uid
  10001 and a plain host bind mount arrives owned by the host user, leaving the
  hub unable to create its database.

## 2026-08-05 — The sync hub, ported (E1)

### Added
- **`remind_me_hub` and the `rusty-remind-me-hub` binary** — a port of the
  reference's `hub/main.py`, all ten routes: `/health`, `/stats`, `/count`,
  `/metrics`, `/admin/compact_tombstones`, `/sync/push`, and the four
  `/sync/pull*` routes.
- **Two storage backends behind a `HubStore` trait.** Postgres (default) is a
  drop-in for an existing deployment, schema and legacy migration included.
  SQLite is for a self-hosted hub that wants one file and no server; it is
  wire-identical and not schema-identical, and says so.
- A differential test that runs the same script through both backends and
  asserts the pulled records, `/stats` and `/count` match.

### Fixed
- **A bug in the reference's legacy-schema migration.** Its
  `regexp_replace(..., '\.?0+$', '')` strips *all* trailing zeros, turning
  `.500000` into `.5` — which `datetime.isoformat()` never produces, despite
  the reference's own comment saying the goal is to match it exactly. Under
  `COLLATE "C"` that sorts *before* the client's own value, so a migrated row
  compares as older than the identical instant on the node that wrote it,
  corrupting both the pull cursor and LWW conflict resolution. This strips only
  a wholly-zero fraction. Found by running the migration against a real
  Postgres, not by reading the regex.

### Notes
- **This closes E1**, the last item in `gap-analysis.md` and the only one
  deliberately never filed as an issue, because it was a scope decision rather
  than an implementation gap.
- `origin_node` remains hub-only and never reaches the wire; pull's
  `exclude_node` filters on it rather than the record's `node_id`, matching the
  reference's one deliberate divergence from the peer protocol.
- `/count?approx=1` degrades honestly on SQLite: there is no planner estimate,
  so it falls back to exact counts and reports `approximate: false` rather than
  labelling a scan approximate.
- A hub with no `SYNC_SECRET` refuses to start, and an unconfigured secret
  rejects every request rather than accepting an empty bearer.
- CI gains a `hub` job with a Postgres service container, and builds the
  `--no-default-features` (SQLite-only) configuration so a `postgres::`
  reference cannot leak outside the feature gate.

## 2026-08-05 — Thread-stack dumps for the slow-call watchdog

### Added
- **`stack-dumps`, an optional Linux-only feature** that makes the slow-call
  watchdog dump *every thread's stack* when a call runs past the threshold —
  the reference's `faulthandler.dump_traceback_later` guarantee, including for
  a thread wedged in synchronous CPU-bound code.
- `watchdog::install_stack_dump_hook()`, which a binary must call first thing
  in `main`, and `watchdog::stack_dumps_available()`, which reports whether all
  three preconditions (feature, platform, hook) actually hold.
- `StuckCall::stacks`, carrying the dump when there is one.

### Changed
- Nothing, with the feature off — which is the default, and every non-Linux
  build. The watchdog still reports the stuck call's identity and duration.

### Notes
- **This costs a system library**, `libunwind-ptrace` (`libunwind-dev`), plus
  permission to `ptrace`. That is the first exception to this crate's
  "no system binary" rule for optional features, which is why it is off by
  default and why `docs/adr/0014` exists.
- **Out-of-process by design.** Capture spawns a short-lived child that
  `ptrace`s this process. The cheaper-looking alternative — unwinding the stuck
  thread from a signal handler — can deadlock, because capturing a backtrace is
  not async-signal-safe, and it would deadlock exactly when the diagnostic is
  needed. The reference's rule that the watchdog must never be why a call fails
  ruled it out.
- **The hook is a safety interlock, not a formality.** Capture re-executes the
  binary; without the hook that child would run the *program*, starting a
  second server. Nothing is spawned unless the hook has announced itself, so
  forgetting it degrades to the feature-off behaviour rather than misfiring.
- **A refused `ptrace` is survivable.** Hardened hosts (`ptrace_scope` 2/3,
  seccomp, no `CAP_SYS_PTRACE`) log once and still get the identity-and-duration
  report.
- Tested by actually wedging a thread in CPU-bound code and asserting the dump
  names that frame with a source location — not by compiling the feature and
  hoping. CI runs those tests.

## 2026-08-05 — Windows Job object for sidecars (#186)

### Added
- **Sidecars are assigned to a Windows Job object** created with
  `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`, matching the reference. When the
  server dies abnormally on Windows — `TerminateProcess`, a hard crash, a
  power cut — the OS now reaps the SSH tunnel and the dashboard UI instead of
  leaving them orphaned holding their ports. No exit hook is involved, which
  is what makes it hold where `Drop` cannot.
- `windows-sys` as the workspace's **first and only FFI dependency**, declared
  under `[target.'cfg(windows)'.dependencies]` so it is absent from the
  dependency graph on Linux and macOS entirely.

### Changed
- `sidecars`' teardown table now reads **all four cells matching** the
  reference, where it previously documented one divergent cell. The Unix
  abnormal-exit row still orphans — in both implementations.
- All three Win32 calls report `GetLastError()` on failure, matching the
  reference (whose issue #138 was precisely about these having been silent).
  None is fatal: a failure costs the abnormal-exit guarantee, not the sidecar.

### Notes
- **The Windows path is type-checked, not runtime-tested.** CI is
  `ubuntu-latest` only. Verification is `cargo check --target
  x86_64-pc-windows-gnu -p remind_me_core` plus a line-by-line read against the
  reference's `ctypes` calls. Runtime-testing it needs a Windows runner.
- **This reverses the "no FFI" half of ADR-0013**, which is amended in place
  rather than quietly contradicted. ADR-0012's refusal of `libc` stands: that
  probe has a pure-`std` alternative, and `CreateJobObjectW` does not.
- One deliberate divergence: when `SetInformationJobObject` fails, the
  reference keeps the now-useless handle and still assigns children to it;
  this closes it and skips assignment. Identical sidecar behaviour, minus a
  leaked handle.

## 2026-08-05 — `remind_me_history` defaults `limit` to 10 (#183)

### Changed
- **`limit` now defaults to 10**, matching the reference's
  `RevisionHistoryInput.limit` (`models.py:504`). It defaulted to 20 here.

### Notes
- **A caller who omits `limit` now gets 10 revisions instead of 20.** Callers
  that pass it explicitly are unaffected.
- The bounds already matched (`1..=100`); only the default had drifted, so
  this is the narrowest possible fix.
- Unlike the other signature gaps found this run, nothing here was rejected,
  created, or lost — the extra revisions were real. What it broke was the
  "same call, same answer" property: a session summarising "your last N edits"
  got a different N depending on which implementation it was talking to.
- A test pins both the struct default and the declared schema, so the next
  drift is caught rather than re-derived.

## 2026-08-05 — `response_format` on `remind_me_history` and `remind_me_stats` (#176)

### Added
- **`response_format` on both tools**, defaulting to **markdown** — the
  reference's default for `RevisionHistoryInput` (`models.py:510`) and
  `MemoryStatsInput` (`models.py:754`).
- `history::render_revisions_markdown` and `stats::render_markdown`, kept
  byte-compatible with the reference's `_fmt_revisions` and the markdown
  branch of its `remind_me_stats` — including the empty-history sentence
  (`_No revision history for memory ..._`) and the 200-character revision
  preview.

### Notes
- **This changes what both tools return by default.** They emitted JSON
  unconditionally; they now emit markdown unless asked for JSON. Deliberate:
  the point of the field is that the same call gets the same answer from
  either implementation, and defaulting to JSON here would have kept the
  divergence while merely adding a knob.
- **`remind_me_history`'s JSON branch is now an envelope**, matching the
  reference: `{memory_id, count, revisions}` rather than the bare array it
  returned before. `count` saves a caller re-deriving what the producer
  already knew.
- **This is not the case the decision log already covers.** It records
  refusing `response_format` twice — for `remind_me_recalibrate_candidates`
  (#102) and the four saved-search tools (#117) — both times because the
  *reference's* models lack the field, so adding it would diverge in the
  direction that breaks drop-in interoperability quietly. These two are the
  opposite: the reference has it, and its absence here was the divergence.
- The revision preview truncates by characters, not bytes — slicing a
  multi-byte codepoint would panic on arbitrary user content.
- **Neither tool had any MCP-level test coverage**, which is why changing
  their default output broke nothing. Four tests now cover both formats for
  both tools, the empty-history sentence, and the declared defaults.
- Found while here and filed separately rather than folded in: `limit`
  defaults to 20 on `remind_me_history` where the reference uses 10 (#183).

## 2026-08-05 — `remind_me_entity` is read-only, matching the reference (#177)

### Changed
- **`remind_me_entity` no longer writes.** It was an upsert taking
  `{name, kind}`; the reference's is a lookup taking `{name, limit}` with
  `readOnlyHint: True`. Same tool name, opposite effect — a mistyped name
  returned `found=false` from `remind_me` while silently *creating* a junk
  entity here. It now returns `{found: true, ...profile}` or
  `{found: false, query, message}`.

### Added
- **`remind_me_entity_upsert`** — target-only, and where the old write
  behaviour lives. The capability is kept; it is just no longer reachable by a
  call that meant to read.

### Notes
- **Breaking for callers that relied on `remind_me_entity` to create.** They
  move to `remind_me_entity_upsert`. This was chosen deliberately over keeping
  the superset: a silent write on a read-shaped tool is the kind of divergence
  that shows up as data drift rather than an error.
- The lookup reuses `entity::entity_profile`, already shared with
  `GET /api/entity`, so a dashboard and an LLM client see identical data.
- `found` is spread alongside the profile's fields rather than wrapping them,
  matching the reference's `{"found": True, **profile}`.
- A miss is **not** `isError` — an unknown name is a valid answer, and
  flagging it would make clients retry a question already answered.
- `remind_me_entity_upsert` is in the `core` tool profile. `remind_me_entity`
  was already there and could write, so omitting it would have cost a trimmed
  profile the ability to create an entity at all.
- The CLI's `entity` subcommand still upserts — it calls
  `entity::upsert_entity` directly, and the reference's CLI has no `entity`
  subcommand, so nothing pulls either way. Left as-is deliberately.
- The old tool had **no test coverage at all**, which is why nothing broke
  when its behaviour was replaced. Five tests now cover both halves.

## 2026-08-05 — Export no longer resurrects deleted and superseded memories (#175)

### Fixed
- **`remind_me_export_memories` was exporting soft-deleted and superseded
  memories, with no way to exclude them.** `export::filters` had neither a
  `deleted_at IS NULL` nor a `superseded_by IS NULL` condition, so it behaved
  as a permanent `include_deleted=true`. Since every exported record is
  stamped `role: "assistant"` so the importer reads it as live content, an
  export → import round-trip **brought back everything the user had deleted or
  superseded, as fresh live memories.**

### Added
- **`ExportInput.include_deleted`**, defaulting to `false` and gating both
  conditions together, matching `exporter.py:163`. The escape hatch for a
  genuine full-backup or audit export.
- The same flag as an `include_deleted` query parameter on `GET /api/export`,
  because the reference exposes it over HTTP too (`api.py:1383`) — unlike
  `clear_superseded` (#174), which is MCP-only upstream and stayed that way.

### Notes
- **This changes what an export returns by default.** Anyone relying on the
  current output gets a smaller file. That is deliberate: defaulting to `true`
  to preserve today's behaviour would keep both the interoperability gap and
  the data-resurrection path open, and the reference is unambiguous about
  which default is correct.
- **Superseded memories leaked regardless of sync; tombstones only with sync
  on.** `delete_memory` hard-deletes when sync is disabled and tombstones when
  it is enabled, so a synced vault — the deployment this crate is built for —
  accumulated tombstones the export then carried.
- The tool description previously claimed "a complete logical backup"; it now
  says what the default actually does and points at the flag for the rest.
- `Request::query_bool_default_false` is deliberately not the negation of
  `query_bool_default_true`: a bare `?include_deleted` with no value reads as
  *on*, which is how a query-string flag is normally written.
## 2026-08-05 — `clear_superseded` on `remind_me_update` (#174)

### Added
- **`MemoryUpdateInput.clear_superseded`** — clears a memory's `superseded_by`
  pointer, un-hiding it from search, entity and subject/predicate lookups. The
  recovery path for a false-positive contradiction-supersession, matching
  `models.py:391` and `crud.py:410`.

### Notes
- **The two sides disagreed about a caller who sent this field, and not
  symmetrically.** `remind_me`'s models are `extra="forbid"`, so it *rejects*
  an unknown field loudly; serde here *ignores* one. A client sending
  `clear_superseded: true` was getting a success response and no un-hiding,
  with nothing saying why. A silently-ignored flag is a worse failure than a
  rejected one because it is invisible from the caller's side.
- **A plain `bool`, not `Option<bool>`** — unlike `sensitive`, there is no
  "set it back on" direction to express. Re-superseding is something
  `remind_me_add` does on detecting a contradiction, never something an update
  asserts directly. The reference types it the same way.
- **Deliberately not exposed on the HTTP `PATCH` route.** The reference's own
  `api_update` (`api.py:1047`) handles content/category/source/tags/metadata/
  sensitive and nothing else, so this is an MCP-tool affordance upstream, not
  an HTTP one. Adding it to the route would be a surface this crate has and
  `remind_me` does not.
- Clearing does **not** cascade to the memory that did the superseding, which
  the reference states explicitly and a test asserts.
- **How this was found.** The 2026-08-05 assessment compared MCP tools by
  *name* and reported 61/61. A follow-up pass comparing every reference
  `*Input` model's fields against this crate's structs found this and three
  siblings (#175, #176, #177). Name-matching alone is not a parity check.
## 2026-08-05 — Sidecar processes (#169)

### Added
- **`sidecars`** — child processes kept alive alongside the server: the hub
  SSH tunnel, and optionally the dashboard UI. `Sidecars::ensure` is
  idempotent and runs at the top of each sync cycle, so a sidecar lost to a
  sibling server's exit returns within one interval.
- **`REMIND_ME_TUNNEL`** — full command line for the tunnel. Unset = no
  sidecar management at all.
- **`REMIND_ME_SIDECAR_UI`** — `1`/`true`/`yes` to also keep the dashboard
  alive, on `REMIND_ME_MCP_UI_PORT` (default `5199`, the reference's).

### Notes
- **Teardown is guaranteed on graceful exit, not on abnormal exit — and that
  is one cell short of the reference, not four.** Children are killed on
  `Drop`, and unwinding runs `Drop`, so a normal return *and* a panic both
  tear them down. What is missing is the reference's Windows Job object with
  `KILL_ON_JOB_CLOSE`, which survives `TerminateProcess`. Its `_job()` returns
  `None` immediately on non-Windows, so on Linux and macOS the reference
  orphans its sidecars on abnormal exit exactly as this does. See
  `docs/adr/0013` and the table in the module docs.
- **No new dependency.** Matching the Windows cell needs `windows-sys`; this
  workspace has deliberately had no FFI dependency at all (`docs/adr/0012`
  took the same decision against `libc`). ADR-0013 records the trade and how
  to revisit it, rather than leaving a silent gap.
- **Backslash handling in the tunnel command is platform-dependent, and has
  to be.** On Windows `\` is a path separator, so `"C:\Program Files\ssh.exe"`
  must survive intact; on Unix it escapes. The reference makes the same split
  via `shlex.split(..., posix=sys.platform != "win32")`. Treating `\` as an
  escape everywhere would mangle every Windows tunnel command into an
  unrunnable path — there is a test for exactly that.
- **The port, not the process handle, decides whether to start.** Several
  servers share one database, so a tunnel started by a sibling is a perfectly
  good tunnel; keying off `self.procs` would start a second one.
- **A dead sidecar is reaped before respawning.** Without that, a
  persistently-failing sidecar (bad key, unreachable host) leaks one zombie
  per tick for as long as the misconfiguration lasts — the reference hit
  exactly this as its issue #139.
- Sidecar stdio is detached. A child writing to the MCP server's stdout would
  corrupt the JSON-RPC stream, which is the one unrecoverable failure here.
## 2026-08-05 — Fix a ~50% flake in the recalibration boundary test (#180)

### Fixed
- **`recalibrate_test::the_boundary_day_qualifies` was a coin flip**, failing
  about half of all CI runs on unrelated changes. It planted a memory at
  *exactly* the stale threshold using a sub-second timestamp, then compared it
  against `julianday('now')` — which SQLite evaluates at coarser precision, so
  the difference landed just *below* the threshold roughly half the time.
  Measured over 2000 samples of the same arithmetic: `diff < 90` in 993, with a
  typical shortfall of `-1.16e-08` days.

### Notes
- **The exact-boundary form could not be made to work, only made to look like
  it worked.** Its stated purpose was to distinguish the predicate's `>=` from
  a `>`, which needs a difference of exactly `90.0` — unreachable against a
  wall clock read by `julianday('now')`. It caught nothing reliably; a `>=` →
  `>` regression would have moved it from "fails half the time" to "fails half
  the time".
- Replaced with `the_stale_window_is_bracketed_on_both_sides`, which pins the
  threshold from both directions with a margin: `+2s` past the window must
  qualify, `-1h` inside it must not. Two seconds far exceeds any plausible
  clock or precision skew and is far below the day granularity the window is
  expressed in. 25 consecutive runs, zero failures.
- The reasoning is recorded in the test itself, so the exact-boundary version
  is not "restored" later as an apparent improvement.

## 2026-08-05 — A stuck-call watchdog (#168)

### Added
- **`watchdog`** — a call running past a threshold announces itself. Previously
  the only symptom of a hung tool call, from outside the process, was the
  client reporting a timeout; nothing said *which* call or for how long.
- **`REMIND_ME_SLOW_CALL_SECONDS`** — threshold in seconds, default `30`,
  `0` disables. Both match the reference.
- **`watchdog` on `remind_me_server_status`** — `enabled`,
  `threshold_seconds`, `calls_in_flight`, the same three fields the
  reference's `watchdog.status()` reports.

### Notes
- **This is a weaker signal than the reference's, deliberately.** The reference
  arms `faulthandler.dump_traceback_later`, which dumps every thread's stack
  including one blocked in synchronous CPU-bound code. Rust has no stdlib
  equivalent, and pulling in a stack-unwinding crate for a diagnostic would be
  a new third-party dependency. So this reports *identity and duration* — which
  call, how long — rather than a stack. The property that mattered survives: a
  stuck call names itself without a debugger attached. The module docs say this
  outright rather than leaving it to be discovered.
- **Reference-counting is `CallGuard`'s job, not a counter's.** Calls overlap,
  so a watchdog tied to one would disarm while others still run. Dropping the
  guard is what disarms — which means an early return, a `?`, or a panic cannot
  leak a permanently-armed watchdog the way an unbalanced manual `disarm()`
  can. A test asserts the panic path specifically.
- **One report per stuck call, not one per monitor wake-up.** The reference
  passes `repeat=True` because a *later stack dump* can show something the first
  did not. Here the payload is "call X has been running Ys", which does not
  change qualitatively, so repeating it would be noise.
- **A malformed threshold falls back to the default rather than disabling.**
  `0` is the off switch; a typo in a tuning knob should not silently turn the
  diagnostic off.
- **The monitor thread starts lazily, on the first armed call.** The CLI's
  one-shot subcommands and every test that only builds a server never pay for a
  thread they will not use.
- The report sink is injectable, so the firing behaviour is tested against a
  120 ms threshold and a channel rather than by capturing stderr and waiting 30
  seconds.
- `server_status` counts the status call itself in `calls_in_flight`; the
  reference does the same, since its own `arm()` is active during the call.
## 2026-08-05 — The `list` CLI subcommand (#167)

### Added
- **`rusty-remind-me list [--limit N] [--category CATEGORY] [--json]`** — browse
  memories by filter, the counterpart to `search`. The reference has exposed
  `add`/`search`/`list` since its issue #189; this crate had only the first two,
  so the one subcommand for enumerating a known slice was missing.

### Notes
- **The flag set is the reference's, not this crate's tool input's.**
  `MemoryListInput` also carries `tags`, `source`, `offset` and
  `include_sensitive`, but `remind_me_mcp/cli.py`'s `list_p` exposes only
  `--limit`, `--category` and `--json`. Accepting flags the reference rejects
  would be the same drop-in divergence as missing ones, just in the other
  direction, so the extra fields stay at their defaults.
- **An out-of-range `--limit` is refused rather than clamped.** `list_memories`
  clamps into `LIST_LIMIT_MIN..=LIST_LIMIT_MAX` silently, which would hand
  someone who asked for 500 a page of 100 with no indication why. The reference
  bounds `limit` on its pydantic model and so rejects it; this matches that at
  the CLI boundary instead of inheriting the clamp.
- **Markdown by default, JSON on `--json`,** matching the reference's
  `ResponseFormat` default. The renderer is the existing
  `reminders::render_memories_markdown`, already kept byte-compatible with the
  reference's `_fmt_memory_md` — a second renderer would be a second thing to
  keep in step.
- The JSON branch serializes `MemoryListResult` whole. The reference's payload
  is `count`/`memories`/`total`; this additionally carries the pagination
  cursor rather than reshaping into a strictly smaller object.
- Parsing is factored into `parse_list_args` returning `Result` rather than
  exiting inline, so it is testable without a process boundary. Six end-to-end
  tests still drive the real binary, since a parser wired to nothing would pass
  the unit tests.

## 2026-08-05 — Cross-encoder reranking (#155, part 2 of 2)

### Added
- **Optional `rerank` feature** (`rten`/`tokenizers`) adding a cross-encoder
  stage that re-scores the head of the RRF-ranked list. RRF fuses *independent*
  rank lists and so never reads the query and a candidate together; a
  cross-encoder does, which is far more precise at ordering the few candidates
  that matter.
- `MemorySearchResult.rerank_score`, the logit each rescored pair got. It is a
  diagnostic, **not** a component of `score` — reranking permutes the head
  rather than contributing to the fused total.

### Notes
- **Reranking may never break search.** A missing feature, an unconfigured
  model, an unreadable one, a tokenizer mismatch, an inference failure, a
  scorer returning the wrong number of scores — every one returns the incoming
  order untouched. None is an error. Search already worked without this.
- **The head is reordered; the tail is preserved.** Only the first
  `REMIND_ME_RERANK_TOP_K` (default 20) are rescored, and the rest keep their
  places. Reranking never drops a candidate and never changes how many results
  come back — it permutes a prefix. Ties keep their RRF order.
- **The pool is wider than the response limit, and truncation happens after.**
  Rescoring only what was already going to be returned would discard the most
  useful thing a cross-encoder does: promote a candidate from just past the
  cutoff. Feedback adjustment still runs first, so it perturbs the order
  feeding the cross-encoder and the cross-encoder keeps the final say.
- **On by default, but "on" never means "downloads a model".** `REMIND_ME_RERANK`
  defaults to enabled, matching the reference. What differs is the cost: the
  reference fetches a cross-encoder from HuggingFace on first use, whereas
  `REMIND_ME_RERANK_MODEL_PATH` and `REMIND_ME_RERANK_TOKENIZER_PATH` must
  point at files that already exist. Unconfigured, reranking is a no-op — which
  is the default state of every build.
- **`rten` again rather than a second runtime.** It is already the optional
  dependency behind `ocr`, is pure Rust, and takes explicit model paths.
- A malformed `REMIND_ME_RERANK_TOP_K` falls back to the default rather than
  disabling reranking: `REMIND_ME_RERANK` is the switch, and a typo in a tuning
  knob should not silently turn a feature off.
- **Unlike `ocr`/`audio`, CI runs this feature's tests.** The whole ordering
  contract is testable with an injected scorer — no model, no runtime — and the
  feature-on tests additionally prove that compiling the reranker in does not
  make a search download anything. What is *not* verified is the quality of a
  real cross-encoder's ordering, which needs real weights.

## 2026-08-05 — Image (OCR) and audio (transcription) import (#156)

### Added
- **Optional `ocr` feature** (`ocrs`/`rten`) importing `.png`, `.jpg` and
  `.jpeg` by recognising the text in them. One memory per image, matching the
  reference's deliberate choice not to make one per detected text region.
- **Optional `audio` feature** (`whisper-rs`/`symphonia`) importing `.mp3`,
  `.m4a`, `.wav` and `.ogg` by transcribing them. One chunk per Whisper
  segment, each carrying `{"start", "end"}` in seconds — the positional anchor
  that lets a search hit be found again in the recording, exactly as a PDF
  chunk carries its page.
- `image` and `audio` import kinds, picked automatically from the extension.

### Fixed
- **PDF imports recorded `source = "document_import"`; they now record
  `"pdf_import"`, as the reference does.** These are not interchangeable:
  `normalize` selects on `source IN ('document_import', 'chat_import')`, so
  extracted PDF text was silently enrolled in a rewriting pass the reference
  deliberately keeps it out of.

### Notes
- **Neither feature downloads a model, ever.** `REMIND_ME_OCR_DET_MODEL_PATH`
  and `REMIND_ME_OCR_REC_MODEL_PATH` point at the two `ocrs` models;
  `REMIND_ME_AUDIO_MODEL_PATH` points at a Whisper GGML file. Unset, an import
  fails with a message naming the variables and saying where the files come
  from. This is stricter than the reference, which fetches from HuggingFace on
  first use — importing a voice memo should not quietly pull several hundred
  megabytes.
- **This is the one place the port needs configuration the reference does
  not.** RapidOCR's models ship inside its Python wheel, so the reference needs
  none at all; the Rust models are separate files.
- **A textless image and a silent recording are refused, not imported as zero
  memories.** A successful import of nothing is indistinguishable from an empty
  file — the failure #147 fixed for JSONL transcripts and #153 for scanned
  PDFs.
- **`ocrs`/`rten` rather than an ONNX Runtime binding.** The reference picked
  RapidOCR because it already had ONNX Runtime present for its embedder; that
  reasoning does not transfer, because the Rust ONNX binding does not carry a
  runtime — it downloads one at run time. A runtime whose install strategy is
  an implicit download is the wrong shape for a feature required not to
  download anything. `ocrs` is pure Rust and takes explicit model paths.
- **No system `ffmpeg`.** whisper.cpp decodes nothing, so `symphonia` handles
  all four containers in-process — the same "no system binary" rule that made
  the reference reject `pywhispercpp` in favour of faster-whisper.
- **Resampling to 16 kHz low-passes first.** Dropping samples would fold
  everything above 8 kHz down into the speech band as a tone that was never in
  the recording, degrading transcription in a way that looks like a bad model
  rather than a bad resampler.
- **A real recognition or transcription is not verified at all yet**, and
  cannot be in CI without a model. CI compiles both features; the feature-off
  refusals, the model-configuration errors, and the audio decode/resample
  arithmetic are tested unconditionally. That an actual image OCRs to the right
  text, or an actual recording transcribes to it, has **not** been run against
  a real model — do that by hand before relying on the output.
- Images and recordings are now *supported* formats, so a directory sweep or
  watcher picks them up instead of passing over them. Feature-off, each is
  reported as a failed file rather than skipped — the same as the reference.

## 2026-08-04 — ANN vector index (#155, part 1 of 2)

### Added
- **Optional `ann` feature** (`usearch`) putting an approximate-nearest-
  neighbour index in front of vector recall, so it stops being a full scan of
  every chunk. `ann_index::build` creates and persists it; search uses it
  automatically when it is present and current.

### Notes
- **The index narrows candidates; it never scores them.** It over-fetches, and
  the caller then computes the **exact** dot product over that much smaller
  set. Scores are therefore identical to brute force, so nothing downstream —
  RRF fusion in particular — has to know which path ran, and a category filter
  can still be applied during exact scoring, which the index cannot express.
- **Every failure resolves to brute force.** No index, a stale one, an
  unreadable one, a dimension mismatch, an empty candidate set: all fall back.
  A search must never fail, or change its answers, because an optimisation was
  unavailable.
- **A short list after filtering falls back rather than being returned.** A
  category filter can remove most of what the index proposed, and silently
  returning fewer results than a full scan would is a retrieval regression
  nobody would notice.
- **Staleness is detected, not assumed away.** The vector count and dimension
  are recorded at build time and checked at search time. A stale index quietly
  returning deleted memories is worse than no index, because the results still
  look plausible.
- **The position → rowid mapping is persisted alongside the index**, not held
  in a process-local map. In memory it would make the index work only in the
  process that built it and fall back silently everywhere else — a feature that
  looks enabled and never runs.
- **Building is always explicit.** A search must not silently pay for an index
  build, which would turn one slow query into a pathological one at exactly the
  moment someone is waiting.
- CI **runs the tests** for this feature rather than only clippy: the
  equivalence check — that narrowing never drops a row brute force would rank —
  is the reason the feature is safe to enable, so it has to actually run.
- The reranker half of #155 is **not** included. It needs a model downloaded at
  runtime and cannot be verified in CI, so it is left as its own change rather
  than blocking the half that can be.

## 2026-08-04 — Cloud backup upload (#154)

### Added
- **Optional `cloud-backup` feature** (`aws-sdk-s3`) uploading a finished local
  backup to S3 or any S3-compatible endpoint. Reported on `BackupOutcome` as
  `upload`.

### Notes
- **The plaintext gate is the point of this module, and my issue missed it
  entirely.** When `REMIND_ME_DB_ENCRYPTION_KEY` is unset the backup file is
  **plaintext personal data** — every memory the vault holds, in the clear.
  Uploading it requires the explicit
  `REMIND_ME_BACKUP_S3_ALLOW_PLAINTEXT_UPLOAD` opt-in, checked **before any
  client is built or any byte leaves the machine**. Without it, "enable cloud
  backup" would silently mean "ship an unencrypted copy of everything to a
  third party" — a materially different decision from the one being made.
  Uploading plaintext personal data to third-party storage needs explicit
  consent, not silent default behaviour.
- **No bespoke credential environment variables**, and my issue had this
  backwards too. The AWS SDK's own credential chain is used; a parallel
  secret-storage convention would be one more thing to get right with none of
  the existing hardening. Only bucket, prefix, endpoint and region are read
  here. A test pins that none of those names looks like a credential, so a
  future `..._SECRET_KEY` reads as the regression it would be.
- **The local backup always wins.** Upload runs strictly after the local file
  is finalised, and a refused, failed or unconfigured upload is reported
  *alongside* the backup rather than instead of it. `upload_backup` cannot
  return an error into the backup path.
- **The gate is a pure function of the environment**, so it is tested without
  a bucket, a network, or the optional feature compiled in — gating its
  coverage behind a feature flag would mean the default build never checks the
  control protecting the default build. Only a truthy opt-in counts; `0`,
  `false`, `off` and blank all still refuse.
- Prefix slashes are normalised, so `/host/backups/` and `host/backups` are the
  same key and a blank prefix uploads at the root.
- CI clippy-checks the feature-on build. It is a check rather than a second
  full test run because the SDK is a 233-crate tree and the decision that
  matters is already covered unconditionally.

## 2026-08-04 — PDF import (#153)

### Added
- **`pdf` import kind**, behind an **optional `pdf` Cargo feature**
  (`pdf-extract`). Per-page text extraction feeding the existing chunker, each
  chunk tagged `{"page": N}`.
- `.pdf` joins the supported extensions and is picked automatically by `auto`
  — unlike `readwise`, a `.pdf` is unambiguous, so there is nothing to
  misroute it as.
- **CI now builds and tests the feature-on configuration**, so an optional
  feature cannot rot untested and break only for whoever enabled it.

### Notes
- **The dependency was verified to build here before any code was written.**
  `pdf-extract` is pure Rust, 71 transitive crates, ~19s. Optional because most
  builds do not want a PDF parser, mirroring the reference's lazily-imported
  extra.
- **Feature-off is a clear refusal naming the flag to rebuild with** — not a
  crash, and not a silent success. "unsupported format" would send someone
  looking at their file instead of their build.
- **A PDF with no extractable text is refused, not imported as nothing.** A
  pure scan parses fine and yields empty text on every page; recorded as a
  successful import of zero memories, that is indistinguishable from importing
  an empty file — the silent failure #147 fixed for JSONL. It says what
  happened and points at OCR.
- **Per page, not per document.** A page is the only positional anchor a PDF
  reliably has, and it is what lets a search hit be found again in the
  original.
- `raw_bytes` is now threaded through `import_content`. A PDF is binary, and
  the lossy UTF-8 decode every text connector receives has already destroyed
  it by then.
- Extraction is wrapped in `catch_unwind`: the parser can panic on some
  malformed files, and a corrupt attachment must not take down the process
  that was merely asked to read it.
- `raw_entries` counts **pages that carried text**, not chunks produced — the
  honest answer to "how much of this document was readable".

## 2026-08-04 — Automation event stream (#152)

### Added
- **`events::emit`** — POSTs `created` / `updated` / `deleted` to
  `REMIND_ME_EVENT_WEBHOOK_URL` as memories are mutated locally, for a relay,
  a second indexer, or an audit log.

### Notes
- **The payload is metadata only** — `event`, `memory_id`, `category`,
  `timestamp` — and carries **no memory content, tags or metadata**. This is an
  event-notification stream, not a content-sync mechanism; a consumer that
  wants the memory calls back with the id, where the ordinary sensitive-memory
  rules apply. Content on the wire here would silently turn every configured
  webhook into an egress path for the whole vault. My issue said the opposite
  ("carry enough to act on without a follow-up read") and was corrected first.
  A test asserts the payload has exactly four keys, because a fifth added
  carelessly is how content leaks in.
- **Sync-applied writes emit nothing.** Only local mutations do. Emitting on a
  record arriving from a peer is how two synced nodes would echo each other's
  mutations forever.
- **A separate config and delivery path from notifications, not a second use
  of it.** Notifications are human-facing and deliberately throttled; this has
  **no throttling at all**, because suppressing a "repeat" would silently drop
  a real mutation. Same transport, opposite requirements.
- **Unconfigured is a true no-op** — no thread started, not one that discovers
  it has nowhere to go. This runs on every write. A blank URL counts as unset,
  which is how it arrives from many process managers.
- **A dead endpoint cannot fail the write.** The POST runs on a detached
  thread whose handle is held until it finishes: a write must not wait on a
  webhook, but a handle dropped immediately can also lose the POST mid-flight.
- Tests run against a real listening socket rather than only inspecting the
  payload builder — the no-content guarantee is a property of what is actually
  sent, and a builder-only test would keep passing if the emit path started
  sending the whole memory.

## 2026-08-04 — Maintenance nudges and capture health (#151)

### Added
- **`maintenance::pending_counts`** — depth of every maintenance queue:
  undecomposed captures, unannotated memories, unnormalized imports,
  unclassified memories, contradiction candidates, recalibration candidates.
- **`maintenance::capture_health`** — whether conversation capture is actually
  happening, counted by distinct `capture_id` so the dialog/summary pair one
  capture writes counts once rather than twice.
- **A throttled nudge** naming the three deepest backlogs and the prompt that
  drains each.

### Notes
- **The throttle slot is claimed before the counts run, not after.** The
  obvious ordering — count, then decide whether to emit — pays six `COUNT(*)`s
  on every search even when nothing is pending. Claiming first bounds the
  *work*, not just the output, so a quiet vault costs the same as a busy one.
  There is a test asserting the slot is claimed even when no notice is
  produced, because that is the case the natural implementation gets wrong.
- **Timers are keyed, not global.** Two independent advisories with different
  cadences competing for one slot means whichever fires first silences the
  other.
- **A queue whose query fails reports 0 rather than propagating.** These are
  status helpers; on a partially-migrated database, letting one make an
  advisory the thing that breaks a search is an absurd trade.
- Contradiction and recalibration counts go through
  `candidate_count`, which reuses each tool's own predicate — so the nudge
  cannot claim a backlog that draining it does not find.
- **`ever_captured` exists to make "never configured" visible.** A client where
  auto-capture was never set up is indistinguishable from one where it was but
  nothing was worth capturing — both are silent.
- Only the three deepest backlogs are named; equal counts break ties by key so
  a nudge does not reshuffle between calls and read as new information.

## 2026-08-04 — Readwise highlight import (#150)

### Added
- **`readwise` import kind** — turns a saved Readwise export into one memory
  per highlight. Accepts both the documented `{"count", "nextPageCursor",
  "results"}` object and a bare top-level array of the same entries.
- Both new import kinds are now advertised in the tool schema's `kind` enum
  (`auto`, `chat`, `document`, `obsidian`, `readwise`), with a test asserting
  every advertised string actually deserializes — the advertised-but-
  unreachable failure the tool cross-check exists to catch.

### Notes
- **This is a file import, not an API client.** My issue described an endpoint,
  auth header, pagination and `updated__gt`; the reference makes **no live call
  against Readwise at all**. The user exports once and hands over the file,
  which keeps an access token out of this crate entirely. Corrected on the
  issue before implementing.
- **One memory per highlight, not per book.** A highlight is Readwise's own
  atomic unit of meaning. Grouped, every search hit for one highlight would
  compete for ranking and embedding budget against every other highlight in the
  same book — diluting exactly the retrieval precision the store exists for.
  The book is not lost, only demoted: title, author, category, source URL and
  id ride as metadata on every highlight it produced.
- **A note is appended to content**, as `"{text}\n\nNote: {note}"`, never
  metadata-only. It is often *why* the highlight was made, and FTS indexes
  `content`, not `metadata`.
- **Deliberately excluded from `auto`.** A Readwise export and a chat export
  are both an unadorned `.json`. Sniffing for a `highlights` key would misroute
  a chat export that merely discusses Readwise — silently corrupting working
  chat-import behaviour, which is strictly worse than requiring one keyword.
- **Malformed parts are skipped; a malformed whole is refused.** A bad entry or
  highlight is dropped, matching the tolerance the chat connector shows a bad
  JSONL line. A file that is not a Readwise export fails the import outright
  rather than succeeding with zero memories — the silent-success mode #147
  fixed.
- Metadata is sparse: only keys actually present, so a reader can tell
  "Readwise did not have this" from "this is empty".

## 2026-08-04 — Obsidian vault import (#149)

### Added
- **`obsidian` import kind** — a vault note's own conventions, which a generic
  document import treats as opaque prose:
  - **YAML frontmatter**, parsed into fields, with `tags` folded into the
    memory's tags exactly like an inline `#tag`.
  - **`[[Wikilinks]]`**, each resolving to an **entity** for the linked note's
    title, with the mentioning memory linked to it — so the vault's own link
    graph becomes traversable through `remind_me_entity` /
    `remind_me_entity_traverse` instead of being flattened into text.
  - **Inline `#tag`**, deduplicated case-insensitively against the frontmatter
    ones.
- Its own `source` and `category`, so a search can filter specifically on
  notes ingested from a vault.

### Notes
- **This is the entity graph, not `wiki_links`.** The issue's original
  criteria said otherwise; `wiki_links` belongs to the separate LLM Wiki layer
  and is untouched. Corrected on the issue before implementing.
- **Chunking is not reimplemented** — the connector strips frontmatter and
  hands the body to the same per-section Markdown chunker the document kind
  uses. Only the per-note extraction is new.
- **Frontmatter parsing is hand-rolled and deliberately partial**: flat
  `key: value`, `key: [a, b]`, and `key:` + indented `- item`. Real vault
  frontmatter is overwhelmingly that shape, and a YAML crate is a large
  dependency for this bounded a need — the same call the reference made.
  Anything unrecognised degrades the whole block to "no fields" rather than
  erroring, and the delimiters are stripped either way, so the prose always
  imports.
- **Mentions attach per chunk**, not per note — only the wikilinks whose
  literal `[[…]]` text landed in a chunk. Smeared across the file, every
  section would claim every mention and the graph would say each section is
  about everything the note touches.
- **A note's tags merge with the caller's rather than replacing them.** The
  caller asked for these memories to be tagged a certain way; the note's own
  tags are additional information, not a correction.
- Four `#` shapes are deliberately **not** tags: `# Heading` (the space),
  `[[Note#Heading]]` (wikilink spans are masked), a `#` in fenced or inline
  code, and a purely numeric `#123`. `#2024/review` **is** a tag — only wholly
  numeric ones are dropped, or the commonest dated-note scheme would vanish.
- **v1 limitation, stated rather than hidden**: a heading or block anchor is
  stripped, so `[[Note#Heading]]` resolves to `Note` as a whole rather than
  forking a second entity.

## 2026-08-04 — Two defects found by reference movement (#147, #148)

Both come from `remind_me` commits landed past the pinned `935eb98`, and both
were present here as well.

### Fixed
- **Importing a Claude Code `.jsonl` session transcript created zero
  memories** (#147). Claude Code wraps each line in an envelope
  (`{"type": …, "message": {"role": …, "content": […]}}`), which matched none
  of `extract_messages`' branches, so extraction returned nothing. The import
  was still recorded as a **success** with zero memories created — nothing
  errored and nothing warned, so a whole session import looked exactly like
  importing an empty file.
- **Content blocks were flattened type-blind.** `text_of` took `block["text"]`
  from every object block regardless of `type`, so a `tool_use` block carrying
  a `text` field inside its input was imported as conversation, and blocks
  without a `text` key contributed blank lines. Now only `text` blocks are
  kept — plus blocks with **no `type` but a `text` key**, which older exports
  produce and which would otherwise be silently dropped.
- **`remind_me_server_status` kept reporting a sync error after sync had
  recovered** (#148). `SyncWorkerStatus.last_error` is one process's memory
  while the `sync_log` watermarks are shared, and the normal deployment runs
  one MCP server process per connected client against the same database. A
  process that failed while the hub was unreachable reported that error
  indefinitely, even as the same report showed the watermarks advancing.

### Notes
- The error is now compared against the watermarks, which only ever advance on
  success. A superseded error moves to `superseded_error` rather than being
  discarded — the evidence of what happened is worth keeping, the same reason
  `sync_repair` resets only the cursors.
- **Every** remote must have succeeded since the failed cycle, not just one.
  The error is cycle-level, so the remote that produced it is not identifiable
  from the message; requiring all of them is the only reading that cannot
  quietly declare a still-stuck remote healthy.
- Reporting fails **closed** in every ambiguous case — unparseable timestamp,
  missing timestamp, no remotes, or a remote still at the epoch default.
  Failing open would hide a real outage behind a formatting problem.

## 2026-08-04 — Tool profiles (#122)

### Added
- **`REMIND_ME_TOOL_PROFILE`** — `full` (default), `standard`, or `core`,
  narrowing which tools the MCP server advertises.
- `full` changes nothing, so upgrading is a no-op for existing installs.
  `standard` drops the admin/ops tier. `core` keeps only the conversational
  surface and hides the maintenance prompts with it.

### Notes
- **This buys context, nothing else.** It is not a fix for tool-selection
  accuracy: the tools that genuinely compete — `search`, `list`, `get`,
  `entity`, all of which read as "find things" — are every one of them in
  `core`, so no profile separates them.
- **Hidden means gone**: absent from `tools/list` *and* refused on
  `tools/call`, with the refusal naming the env var that restores it.
- **An unlisted tool defaults to admin/ops**, so a tool added later starts
  hidden under a narrowed profile rather than smuggling itself onto a trimmed
  surface.
- An unknown profile falls back to `full` — refusing to start over a
  misspelled optimisation would be worse than the misspelling.
- `remind_me_server_status` stays visible in every profile: it is what reports
  which profile is active.

## 2026-08-04 — Rate limiting on the webhook and remote MCP endpoints (#121)

### Added
- **A fixed-window, in-memory request limiter** (`remind_me_core::rate_limit`)
  applied to the webhook ingest endpoint and the remote MCP connector — the two
  surfaces exposed to the internet when tunnelled.
- Defaults match the reference: **60 requests per 60 seconds**, on by default,
  `REMIND_ME_RATE_LIMIT_ENABLED=""` to opt out. Over-limit returns **429** with
  a whole-second `Retry-After`.
- No new dependency: a map behind a `Mutex`.

### Notes
- **The limiter runs before authentication on both surfaces.** One that only
  engaged after a valid credential would leave an unauthenticated flood
  unbounded, which is the flood that matters here.
- `resolve_key` compares the secret in **constant time** even though it only
  picks a bucket — a fast-path `==` would make the limiter the timing oracle
  the auth check avoids being.
- **A rejected call does not extend the window it was rejected by**, so a
  client that backs off meets a clean window rather than one its own retries
  primed.
- One shared limiter across both endpoints: the limit is a property of the
  caller, not of the route.
- A correct secret shares one `auth:known` bucket; everyone else is bucketed by
  address, and an unknown address shares `ip:unknown` rather than bypassing the
  limit.
- **Single-process only** — counters are per process with no shared store, so
  two nodes behind one tunnel each enforce separately.
- Expired buckets are pruned lazily during ordinary calls, so a long-running
  server seeing many addresses does not leak.

## 2026-08-04 — Named, scope-limited API keys (#120)

### Added
- **`remind_me_api_key`** — issue, list and revoke named dashboard API keys
  with a `read` or `read-write` scope.
- Scope enforcement in the HTTP auth gate: a `read` key is refused **403** on
  every mutating method.
- `remind_me_core::api_keys` — a `0600` JSON store written by atomic replace,
  holding SHA-256 hashes only.

### Notes
- **Tool coverage: 60 → 61 of 61.** Every tool the reference exposes is now
  covered, plus the target-only `remind_me_wiki_import` (62 advertised).
- **The enforcement is the feature.** A read-scoped key that could still write
  would be worse than no feature at all, because it gets handed out on the
  understanding that it is safe — so the test checks every mutating route
  rather than one representative.
- **Not multi-tenancy.** Every key reads and writes the same vault; only the
  permitted methods differ.
- The plaintext is shown **exactly once**, at issuance. Only its hash is
  stored, so a key can be revoked and replaced but never recovered.
- **Unknown scopes fail closed** — a hand-edited or future-versioned file is
  treated as read-only, because the alternative grants write access on a typo.
- **A corrupt store authorises nothing** rather than everything.
- The store is **re-read on every request**, so a key revoked in another
  process stops working on the next call rather than at the next restart.
- Written by atomic replace with permissions tightened *before* the rename —
  between a world-readable create and a later chmod, the hashes are exposed.
- **401 and 403 stay distinct**: 401 means "I do not know this credential",
  403 means "I know it and it may not do that". Collapsing them sends a
  read-key holder hunting an auth problem they do not have.
- The flat `REMIND_ME_API_KEY` stays implicitly read-write, so adding scopes
  cannot retroactively restrict a deployment already relying on it.

## 2026-08-04 — Prometheus metrics and the PWA manifest (#119)

### Added
- **`GET /metrics`** — Prometheus text exposition, gated on
  `REMIND_ME_METRICS_ENABLED` and a plain 404 while off.
- **`GET /manifest.json`** — the dashboard's Web App Manifest.
- `remind_me_core::metrics` — counters for tool calls, their durations, search
  tiers and rate-limit rejections, plus `remind_me_build_info` and ad-hoc
  gauges computed per scrape.
- Tool-call timing wired into the MCP dispatch, so the tool families carry
  real samples rather than headers with nothing under them.

### Notes
- **404 while disabled, not 403 or an empty 200.** "Off" must be
  indistinguishable from "this build does not have it", so a scrape pointed at
  a metrics-disabled server fails loudly instead of silently recording nothing.
- **Unauthenticated, gated on the enable flag** — same posture as `/health`,
  and the reference's. Prometheus scrape configs typically send no headers.
  While enabled this reveals usage *patterns* (tool call counts, search volume,
  memory and outbox totals) to anyone who can reach the port; it exposes no
  memory content.
- **Gauges are computed per scrape, never shadowed as counters**, so
  `remind_me_memories_total` and `remind_me_sync_outbox_pending` cannot drift
  from the tables they describe.
- `remind_me_build_info` is emitted unconditionally, including on a server that
  has served nothing — an absent series reads as "scrape target down", not
  "idle".
- Search tiers are zero-filled, so a dashboard query renders a flat line at
  zero rather than a gap.
- HTTP routes: 23 → **25 of 25**.

## 2026-08-04 — Reminders calendar feed (#118)

### Added
- **`GET /api/reminders/{token}.ics`** — a subscribable RFC 5545 calendar feed
  carrying the same `all` window `remind_me_list_reminders` returns.
- **`remind_me_reminders_ics_url`** — hands back the subscribe URL, or the feed
  path plus how to start the dashboard when there is no HTTP surface yet.
- `remind_me_core::ics` — dependency-free ICS generation with RFC 5545 line
  folding (§3.1) and TEXT escaping (§3.3.11), plus the feed token's
  resolution, `0600` persistence, and rotation.

### Notes
- **The token in the path is the whole credential.** The route is exempt from
  the `Authorization` gate every other `/api/*` route sits behind, because a
  calendar app polls this URL from its provider's servers with no way to
  attach a header. Nothing else is exempt, and the near-misses are tested.
- A wrong token gets a **bare 404**, not a 401 — a 401 confirms the route
  exists and a token was checked. Compared with `constant_time_eq`. Never
  logged.
- **No "disabled" opt-out**, unlike the API key: the token *is* the path, so
  falling open would publish every reminder. An unwritable token file yields
  an ephemeral per-process token rather than none.
- **UIDs are deterministic** (`{memory_id}-{remind_at}@remind-me`). A
  subscribing calendar re-fetches on its own schedule, and a random UID would
  create a duplicate event on every poll. Rescheduling mints a new UID,
  because that is a different occurrence.
- Folding splits on UTF-8 character boundaries, so non-ASCII reminders survive
  the round trip. Escaping matters more than it looks: an unescaped comma
  corrupts every VEVENT *after* the one containing it.
- **Tool coverage: 59 → 60 of 61.** HTTP routes 22 → 23 of 25.
  (An earlier version of this entry said 61 of 61. That counted the
  target-only `remind_me_wiki_import` toward the reference's 61;
  `remind_me_api_key` was still missing and lands in #120.)

### Known limitations
- **Rotation, not revocation** — matching the reference. Deleting the token
  file mints a fresh token and invalidates every existing subscription at
  once; there is no way to revoke one calendar's access alone.
- **No all-day events.** The reference emits only timed `DTSTART` values in
  UTC and `remind_at` is a timestamp, so an all-day reminder is not
  representable upstream either.

## 2026-08-04 — Reminder delivery scheduler and webhook notifications (#117)

### Added
- **Reminder scheduler** (`remind_me_core::scheduler`) — a background loop that
  delivers every due, not-yet-delivered reminder exactly once, every
  `REMIND_ME_REMINDER_POLL_INTERVAL` seconds (default 60). Started with
  `start_scheduler(db_path)`, stopped with a handle that joins.
- **Webhook notification channel** (`remind_me_core::notifications`) — POSTs
  `{"subject", "body", "source": "remind-me"}` to
  `REMIND_ME_NOTIFY_WEBHOOK_URL`, timeout `REMIND_ME_NOTIFY_WEBHOOK_TIMEOUT`
  (default 5s). The URL being set *is* the opt-in; there is no separate switch.
- `sync::http` gained a default port 80 and unauthenticated POST, both
  additive — `post_json`/`get` still send the bearer token unchanged.

### Notes
- **Exactly-once comes from `reminder_deliveries`, not from a past-timestamp
  check.** A bare "`remind_at` is in the past" test cannot remember that it
  already fired, leaving only two behaviours, both wrong: deliver forever, or
  skip anything already past and lose it. The delivery table is what makes the
  third possible — a reminder that came due while nothing was running fires
  once on the next pass, then never again. Confirmed against the reference,
  whose due query has no lower bound.
- **A failed channel does not hold the reminder back.** The delivery row is
  written whether or not a webhook accepted it, matching the reference. The log
  line is the channel that cannot fail; retrying would re-log the same reminder
  every 60 seconds for as long as the webhook stayed down. The issue's
  acceptance criteria said "retried per the reference" — the reference does not
  retry.
- **With no channel configured a reminder is still logged and still recorded.**
  Opt-in governs whether a *notification* is attempted, not whether the
  reminder is handled.
- The delivery row is written **after** the hook, so a hook that panics leaves
  the reminder pending. `INSERT OR IGNORE` keeps the unique index as the real
  guarantee, so racing pollers produce one delivery rather than an error that
  strands the rest of the batch.
- The scheduler reads the same overdue window `remind_me_list_reminders` shows,
  so a reminder cannot sit visibly overdue while the loop considers it handled.

### Known limitations
- **The webhook is `http://` only.** This crate's HTTP client has no TLS, the
  same choice `sync::http` and `embedder` already made. That is a sharper
  constraint here: the endpoints people actually configure (Slack, Discord,
  ntfy) are public HTTPS, so this channel needs a local relay in front to be
  useful. Reaching them directly needs a TLS-capable client.
- **No SMTP channel.** The reference gets it free from `smtplib`; Rust needs
  `lettre` plus a TLS backend. Both this and TLS are dependency decisions left
  for their own issue.
- The loop carries reminders only. The reference also piggybacks scheduled
  digests, watched-search polling, revision compaction and analytics capture on
  the same thread — a follow-up.

## 2026-08-03 — Reminders: set, clear and list (#116)

### Added
- **`remind_me_set_reminder`** — sets `memories.remind_at` on an existing
  memory, or clears it. Omitted, null and blank all mean "clear".
- **`remind_me_list_reminders`** — memories with a reminder, soonest first, in
  one of three windows: `upcoming` (still in the future), `overdue` (came due
  with no matching `reminder_deliveries` row), `all`. Both `markdown` and
  `json` response formats.
- `Memory` now carries `remind_at` and `sensitive`, so every memory-returning
  tool reports both. The markdown renderer mirrors the reference's
  `_fmt_memory_md`, lock marker and 2000-char truncation included.
- The digest's **Reminders** and **Sync health** sections are now populated.
  Both were omitted while their subsystems did not exist; #114 and #116 supply
  them, and each reads from the exact function its own tool calls, so the
  digest cannot disagree with `remind_me_list_reminders` or
  `remind_me_sync_status`.

### Notes
- **`remind_at` is applied on the receiving side of sync — the reference drops
  it.** `sync.py`'s `_upsert_one` writes neither `remind_at` nor `sensitive`
  even though its own outbox trigger emits both, so the reference ships a
  payload carrying two fields nobody reads back. A reminder is a property of
  the memory, not of the machine holding it. Deliberate divergence, same call
  as `sensitive` under #105, tested end-to-end in both directions.
- `reminder_deliveries` stays local, so a reminder delivered on one node is
  still pending on another and fires there too. Being told twice on two
  machines beats being told on neither because the machine that fired it was
  the one you weren't at.
- **A past `remind_at` is rejected, not stored.** Stored, it would land in the
  overdue bucket — the one meaning "nothing was running when this came due" —
  making a typo indistinguishable from a genuine missed delivery.
- Delivery is keyed on `(memory_id, remind_at)`, so rescheduling a delivered
  reminder makes it pending again rather than staying suppressed forever.
- Setting a reminder writes **no revision**: the revision log exists to recover
  a value a human replaced, not to record scheduling.
- Naive timestamps are read as UTC and stored canonicalized, because
  `remind_at` is string-compared against a UTC `now` in every window query.
- Tool coverage: 58 → **60 of 61**.

## 2026-08-03 — remind_me_sync_reconcile and _peer (#115)

### Added
- **`remind_me_sync_reconcile`** and **`remind_me_sync_reconcile_peer`** — diff
  this node's record counts against the hub's or a discovered peer's, and
  classify the drift. Both read the `/count` endpoint #113 added.
- Four verdicts: `in-sync`; `pull-lag` (remote ahead, pull recent — the
  ordinary state between cycles); **`node-ahead`** (this node holds records the
  remote does not, so pushes are not landing — the only direction that means
  data is at risk); and `fault` (remote ahead but the pull is stale or never
  ran). Each carries hints explaining what to check.

### Notes
- **One classifier serves both remote kinds.** "Local greater than remote means
  pushes are not landing" does not depend on which machine is on the other end.
- `node-ahead` is checked first and unconditionally. Mixed drift is where
  reading numbers by eye goes wrong: a remote ahead by 38 somewhere is loud,
  and the 3 records at risk are quiet.
- Lag is judged from `last_pull_at` — the wall clock of the last successful
  pull, not the content cursor — for the same reason #114 reports liveness that
  way: a quiet-but-healthy remote advances it every cycle.
- An unreachable remote returns `unavailable` with the reason, not a verdict. A
  verdict computed against counts that could not be fetched would be a guess.
- Tool coverage: 56 → **58 of 61**. **Wave 5 complete.**

## 2026-08-03 — remind_me_sync_status and remind_me_sync_repair (#114)

### Added
- **`remind_me_sync_status`** — outbox depth with a drain verdict
  (`draining`/`stalled`/`growing`/`idle`/`unknown`), tombstone counts split by
  what is compactable now, and per-remote contact state. When sync is off it
  names the specific missing environment variables rather than just saying so.
- **`remind_me_sync_repair`** — resets a remote's pull cursors so the next sync
  re-pulls history.

### Notes
- **Liveness is read from `last_attempt_at`/`last_push_at`/`last_pull_at`,
  never from the `last_pull`/`last_push` cursors.** This is what the v20
  columns exist for: a quiet-but-healthy remote advances its contact clocks
  every cycle while its cursors stand still, so reading liveness off the
  cursors reports that remote as stalled — and reports a genuinely wedged one
  as fine the moment anything happens to move.
- A never-contacted remote sits at the epoch default rather than NULL, so
  "never tried" is recognised by value and stays distinguishable from "tried
  and failing".
- **Repair touches only the cursors.** The contact timestamps record what
  actually happened; rewriting them to force a re-pull would destroy the
  evidence you were reading when you decided to repair.
- The drain verdict reports direction from the delta alone and a per-minute
  rate only when measurable time has passed — gating the verdict on elapsed
  time made back-to-back calls report `unknown` for a backlog that had
  visibly not moved.
- Tool coverage: 54 → **56 of 61**.

## 2026-08-03 — GET /count on the peer server (#113)

### Added
- **`GET /count`** on the sync peer server — record counts, field-for-field
  the shape the hub returns, so one client-side comparator serves both
  remotes. This is the pre-check that makes `remind_me_sync_reconcile` cheap:
  diff counts before pulling anything.
- **`version` on the peer server's `/health`**, which is where a reconcile
  reads the other side's build from.

### Notes
- **The issue's `approx=1`, `since=` and `by=origin_node` parameters belong to
  the hub's `/count`, not the peer server's.** The reference's peer endpoint
  takes no query parameters and always reports `"approximate": false` — a peer
  has no planner estimates to offer, since `?approx=1` is a Postgres
  `reltuples` read and the hub is a Postgres service (E1, out of scope). The
  field is still present rather than omitted, so a caller need not know which
  kind of remote it is talking to.
- **Counts do not filter `deleted_at`.** Both ends of a reconcile must count
  identically; the hub counts every row and reports tombstones separately, so
  filtering here would make a healthy peer look permanently behind by its own
  tombstone count.
- Peer-server route coverage: 6 → **7 of 7**.

## 2026-08-03 — Analytics snapshots and GET /api/analytics/trend (#112)

### Added
- **Daily analytics snapshots** — total memories, vitality buckets and
  category counts, recorded at most once per calendar day. `remind_me_stats`
  and the vitality report answer "what does the vault look like now"; nothing
  could answer "is it getting better or worse", because nothing was recorded to
  compare against.
- **`GET /api/analytics/trend`** — the full series, oldest first, which is what
  the re-copied dashboard (#107) plots. That fetch had been 404ing since #107;
  it now returns data.

### Notes
- **The route captures on read.** The reference captures from its scheduler;
  this crate has no always-on loop yet, so a scheduler-only capture would leave
  the chart permanently empty on exactly the installs most likely to open it.
  Safe only because capture is idempotent per calendar day — there is a route
  test hitting the endpoint three times and asserting one data point.
- Comparison is by **date**, not timestamp: a server restarted three times in a
  day would otherwise show three points and read as a spike that never
  happened.
- A malformed stored value degrades to an empty map rather than failing the
  read — one bad row should not blank the chart.
- HTTP route coverage: 21 → **22 of 25**. **Wave 4 complete.**

## 2026-08-03 — remind_me_digest (#111)

### Added
- **`remind_me_digest`** — memories added in a window plus current vitality,
  in Markdown or JSON. The listing is capped at 20 but the true count is
  carried separately, so a busy week reads as "20 of 340" rather than silently
  looking like a quiet one.

### Notes
- **No `include_sensitive`, deliberately.** Unlike search and list, a digest is
  the ambient, often-scheduled surface the flag exists to protect, and it has
  no per-call caller intent to opt back in against. The exclusion covers the
  count as well as the list.
- **Two of the reference's five sections are omitted rather than stubbed.**
  Reminders and sync status read from subsystems that do not exist yet (#116,
  #114). A "Reminders: none" line would read as "you have nothing due" when the
  truth is "nothing here can tell", so the sections are absent from both the
  Markdown and the JSON until their subsystems land.
- An empty window says so explicitly — "nothing new this week" is information;
  a blank section reads as a bug.
- Tool coverage: 53 → **54 of 61**.

## 2026-08-03 — remind_me_contradiction_candidates (#110)

### Added
- **`remind_me_contradiction_candidates`** — surfaces pairs of memories that
  might assert incompatible things but were never caught by exact-triple
  supersession: two pieces of prose that conflict without either carrying a
  formal subject/predicate/object. Read-only, with no apply half — a confirmed
  contradiction is fixed with the existing `remind_me_update`,
  `remind_me_delete`, or an `remind_me_add` carrying an explicit triple.

### Notes
- **The entity fan-out cap is included, not deferred.** Entities mentioned by
  more than 20 memories are excluded from the pairing join on both sides. The
  join is quadratic in an entity's mention count, and on the reference author's
  vault a single 745-mention project entity produced 277,140 of 372,750
  candidates — 74% of the queue — before the cap existed. This is invisible on
  a small vault and decisive on a real one, which is why it ships with the tool
  rather than after it.
- The exclusion of pairs the triple mechanism already covers is subtler than it
  looks: a pair sharing a subject and predicate but differing in object cannot
  be observed here at all, because the write path would have superseded the
  first the moment the second landed. So the exclusion filters out same-object
  verbatim restatements, not genuine conflicts.
- Tool coverage: 52 → **53 of 61**.

## 2026-08-03 — Edit history and revert (#109)

### Added
- **`remind_me_history`** — a memory's revisions, newest first. Each is a
  snapshot of content, category, tags, metadata and the sensitive flag as they
  were *before* an edit replaced them.
- **`remind_me_revert`** — restores all five together. Reverting is itself an
  edit: it records a revision of the state just before the revert, so a
  mistaken revert is recoverable.

### Notes
- **Revisions are written from the update path alone.** The issue warned that
  "a revision row has to be written by every existing mutation path" and listed
  seven, asking for the list to be audited against the reference. The audit
  answer is one: the reference records from `_apply_memory_field_update` only.
  Reclassify, normalize, annotate, consolidate and decompose record nothing,
  and that is followed here — a revision exists to recover a value a *human*
  replaced, and recording the derived-data paths would bury those under
  machine-generated noise. Pinned by tests in both directions.
- Access tracking never produces a revision: it writes `accessed_at` and no
  tracked column. Without that, a vault would accumulate a revision per read —
  the same shape of bug #100 fixed in the sync outbox.
- A same-value update records nothing, mirroring the outbox trigger's "only on
  genuine change" discipline.
- Reverting to the state a memory already holds reports `no_change` rather than
  writing a no-op revision and an outbox row that says nothing changed.
- Tool coverage: 50 → **52 of 61**.

## 2026-08-03 — Saved and watched searches (#108)

### Added
- **Four tools** — `remind_me_save_search`, `remind_me_list_saved_searches`,
  `remind_me_run_saved_search`, `remind_me_delete_saved_search`. A saved search
  stores a query plus its filters under a unique name; re-saving the same name
  updates it in place, matching the `UNIQUE` constraint and
  `remind_me_wiki_write`'s "one name is one logical thing" convention.
- **Watch polling** — `saved_searches::poll_saved_search` records current
  matches and reports the ones not seen before. The first poll **seeds**:
  turning on `watch` for a search that already matches a hundred memories must
  not read as a hundred new matches.
- Deleting a saved search removes its `saved_search_seen_memories` rows, which
  are unreachable dead weight the moment the parent row goes.

### Notes
- **Running a saved search returns all its matches, watched or not.** Only
  polling diffs. This matches the reference and contradicts the issue's own
  wording — a caller asking for a saved search's results must not get a partial
  list because something polled it earlier.
- `poll_saved_search` returns the new matches rather than dispatching
  notifications; the transport is the scheduler's half (#117). This keeps the
  diff logic complete and testable rather than shipping `watch` inert.
- **`MemorySearchInput` now has a hand-written `Default`.** A derived one gives
  `limit: 0`/`token_budget: 0` — a search that structurally cannot return
  anything. The hand-written impl matches what serde supplies for absent keys.
- Tool coverage: 46 → **50 of 61**.

## 2026-08-03 — GET /api/versions, and the build on /health (#107)

### Added
- **`GET /api/versions`** — reports this node's build, its `node_id`,
  whether sync is configured, and the hub's build when reachable. Auth-gated
  by the `/api/` prefix: this node's build is its own to publish, the hub's is
  another machine's.
- **`version` on `GET /health`**, which is unauthenticated. Not in the issue's
  criteria, but the dashboard header cannot work without it — the reference
  reads the *node's* version from `/health` and only the *hub's* from
  `/api/versions`, because `/health` still answers when the API key is wrong or
  missing, and that is exactly when you want to know which build you are
  talking to.
- **`sync::probe_hub_version`** — a cached, best-effort probe of the hub's
  `/health`. An unreachable hub yields `null` rather than an error, so the
  dashboard omits a line instead of rendering a failure into its own chrome.

### Changed
- **`dashboard/App.jsx` re-copied verbatim from the reference** (it was 114
  lines behind), which is what renders the version in the header. The file is
  vendored under the same convention as the generated `schema_*.sql` —
  regenerate, never patch. The newer copy also calls `/api/analytics/trend`,
  which does not exist here until #112; that fetch is individually caught, so
  the trend panel renders empty rather than breaking the page.

### Fixed
- **Gap A6 was a false positive and is withdrawn.** There is no target-only
  `/api` route: the row came from an extraction that grepped `"/api"` string
  literals and matched a doc comment. `ROUTES` has 20 patterns, all of which
  the reference serves too. The gap analysis's headline row now reads 20
  shared rather than "21 (20 shared + 1 target-only)".

### Notes
- HTTP route coverage: 20 → **21 of 25**.

## 2026-08-03 — Per-call retrieval strategy (#106)

### Added
- **`MemorySearchInput.strategy`**, defaulting to `auto`, with the reference's
  four values (`auto`, `balanced`, `keyword_favored`, `semantic_favored`) and a
  matching MCP tool-schema property. Previously the RRF weight profile was
  reachable only through environment variables, with `search_memories`
  hardcoding `Auto`.

### Notes
- **Nearly all of this already existed.** The enum, the three multiplier
  presets, the `Auto` router and its shape heuristics were all in
  `retrieval.rs` — only the field and one line threading it through were
  missing. The rest of the work was coverage: none of that logic was reachable
  from the test suite, and now 12 tests pin it, including the four `Auto`
  branches and the keyword-wins-over-semantic precedence that an `if`/`else if`
  reordering would silently flip.
- **Precedence against the environment:** `REMIND_ME_RRF_W_*` sets the
  baseline, the strategy scales it. `Balanced` is the identity multiplier, so
  it reproduces the configured baseline exactly rather than resetting to
  built-in defaults — which is what lets an operator zero a signal and have it
  stay zeroed under every strategy.

## 2026-08-03 — The sensitive-memory flag (#105)

### Added
- **`MemoryAddInput.sensitive`**, **`MemorySearchInput.include_sensitive`** and
  **`MemoryListInput.include_sensitive`**, all defaulting to `false`, plus the
  matching MCP tool-schema properties and dashboard `?include_sensitive=1`
  support. A sensitive memory stays out of ordinary search and list results
  unless asked for.
- **`MemoryUpdateInput.sensitive: Option<bool>`** — set or clear the flag after
  creation. Not named by the issue; added because the reference has it
  (`models.py:382`) and because without it a memory marked at creation could
  never be unmarked. `Option` rather than `bool` so an update that does not
  mention the flag cannot silently clear it.
- **`SyncRecord.sensitive`**, so the flag survives a sync. #101 put it into the
  outbox payload (the sending half); without this the receiving peer stored the
  memory unmarked and it surfaced in that node's ordinary search — the flag
  defeated by the first sync rather than by anything visible locally. Same
  reasoning ADR-0007 records for `deleted_at`. `#[serde(default)]`, so a record
  from a pre-v27 peer parses as not-sensitive instead of failing the pull, and
  a custom deserializer that accepts SQLite's integer booleans: the outbox
  trigger's `json_object` emits `0`/`1`, and serde will not read an integer
  into a `bool`. Without it **every memory record in a push batch failed to
  deserialise** — the receiver counted them as failures, `push_outbox` reported
  `pushed: 0`, and nothing looked wrong on the sending node. Sync stopped
  working entirely.

### Notes
- **This is not access control.** It is a single-user store: anyone who can read
  the database file reads every memory in it, marked or not. The flag is a
  "don't surface by default" convenience and nothing more. Said plainly in the
  tool schema, the model doc comments, and the test module docs.
- Filtering is applied in SQL, not after the query, so `COUNT`, `LIMIT` and
  `OFFSET` agree — a total that counted hidden rows would make pagination skip
  a page.
- The search filter covers **both** halves of the RRF fusion. Filtering only the
  keyword SQL would leave a sensitive memory able to arrive through the semantic
  half and rank into the output.
- Adding three fields to widely-constructed input structs touched 80 struct
  literals across 34 files. That part of the diff is mechanical.

## 2026-08-03 — The serving build is reported in server status (#104)

### Added
- **`remind_me_server_status` now reports `version`**, the build actually
  serving the request (`updater::INSTALLED_VERSION`, i.e. `CARGO_PKG_VERSION`).
  A stale install after a failed self-update explains more odd behaviour than
  anything else that report covers, and it is the one fact a calling session
  has no other way to observe. Purely additive — no existing field changes.

### Notes
- **Two of the issue's three acceptance criteria did not match the reference**
  and were not implemented here. Recorded on the issue rather than resolved
  silently:
  - *"Installed version present in **both** tools' output"* — the reference
    reports it in `remind_me_server_status` only (via `pid.py`'s
    `get_server_status`). `remind_me_stats` (`admin.py:408`) contains no
    version field at all, so adding one would be a divergence, not parity.
    The gap analysis's own T10 row said "both"; that was inaccurate and is
    corrected there too.
  - *"Peer version captured during the existing `/health` probe"* — in the
    reference this surfaces through `remind_me_sync_status`, which this crate
    does not have yet. It belongs to #114, which builds that tool.
- Tool coverage unchanged at 46 of 61 — this deepens an existing tool rather
  than adding one.

## 2026-08-03 — remind_me_undo_import (#103)

### Added
- **`remind_me_undo_import`** — rolls back a previous import, removing its
  memories and its tracking rows. Imports are the one bulk write this crate
  makes, and `remind_me_delete` takes a single id, which is unusable at import
  scale. Handles all three ledgers: `chat` (scoped by `chat_imports.import_id`,
  resolved through `memories.doc_id`), `dbs` (by `dbs_source` prefix), and
  `mempalace` (by `drawer_id` prefix).
- **Dry run by default.** Bulk deletion that propagates over sync is opt-in,
  not opt-out. Resumable via `limit` — call until `remaining` reaches 0.
- On a sync-enabled node this soft-deletes, so the removal propagates instead
  of resurrecting on the next pull; the reported `mode` says which happened and
  that disk is not reclaimed until compaction.

### Notes
- Deletion routes through the existing `db::queries::delete_memory` rather than
  a bulk `DELETE`, so chunk vectors, entity links, feedback and associations are
  cleaned up rather than orphaned. Orphaned `vec_chunks` rows are the dangerous
  case: SQLite reuses freed rowids, so a later memory could silently inherit
  another's vectors.
- Tracking rows must go too — every import path treats a tracked id as already
  done, so leaving them would make the same content permanently un-importable.
  `chat_imports` rows are per-file, so one is dropped only once none of its
  chunks survive; a partially-drained import keeps its row and cannot be
  duplicated by a re-import.
- The mempalace resolver unions the tracking table with the `source`/
  `metadata.mempalace_drawer_id` signals, so an undo covers content that
  predates the ledger instead of silently leaving half the batch behind.
- Tool coverage: 45 → 46 of 61.

## 2026-08-03 — remind_me_recalibrate_candidates (#102)

### Added
- **`remind_me_recalibrate_candidates`** — surfaces memories whose importance
  classification may have gone stale: they look important (`base_weight >=
  1.15`, or a durable `memory_type` of `decision`/`fact`), have gone 90+ days
  without access, and have never received feedback. `vitality.rs` seeds
  `base_weight` at write time and adjusts it from explicit feedback, but
  nothing re-examined whether the original classification still held — a
  "decision" later reversed, or a "fact" superseded in spirit but never through
  the formal triple path, kept the importance it was born with.
- Read-only, and deliberately with **no apply half**: `remind_me_reclassify`/
  `_batch` already change `memory_type` (and the `decay_rate` that follows),
  and `remind_me_feedback` already nudges `base_weight` alone. A third writer
  would duplicate both. Matches the reference's own reasoning.

### Notes
- The issue's third acceptance criterion asked for `markdown` and `json`
  `response_format` variants. The reference's `RecalibrateCandidatesInput`
  carries only `limit` and always returns JSON, so adding the field would have
  created exactly the signature divergence this port exists to remove. Built to
  match the reference; noted on the issue rather than silently either way.
- Tool coverage: 44 → 45 of 61.

## 2026-08-03 — Schema regenerated at remind_me v27 (#101)

### Changed
- **`SCHEMA_VERSION` 19 → 27**, with `schema_tables.sql`, `schema_indexes.sql`
  and `schema_triggers.sql` regenerated from `remind_me` v1.54.0. **This is a
  breaking change**: it alters what schema a fresh database is created with.
  Existing databases reconcile on open with rows preserved, and #95's
  pre-migration snapshot fires for the transition (now asserted by a test).
- Previously a v27 database opened by this crate hit the reconciler with 5
  tables and 2 `memories` columns it did not know about. Interop now works in
  both directions rather than only one.

### Added
- **5 tables** — `analytics_snapshots`, `memory_revisions`,
  `reminder_deliveries`, `saved_searches`, `saved_search_seen_memories`.
- **6 indexes** — including `idx_memories_remind_at` and
  `idx_memories_normalized_from`.
- **5 columns** — `memories.remind_at` (v23), `memories.sensitive` (v26),
  `sync_log.last_pull_at`/`.last_push_at`/`.last_attempt_at` (v20). The last
  three split the sync cursor from the liveness clock, so a stalled peer is
  finally distinguishable from an idle one.
- **`remind_at` and `sensitive` in the `memories_outbox_ai`/`_au` payloads.**
  A synced peer rebuilds a memory from the payload alone, so a column missing
  from it is dropped in transit — a failure that is invisible locally and only
  shows up as data loss on the other node.
- **`scripts/regenerate_schema.py`** — ADR-0007's generation method, which was
  previously prose performed by hand, as a repeatable script. It refuses to
  write anything if the generated `user_version` disagrees with the
  reference's `_SCHEMA_VERSION`, so a partial migration ladder cannot produce
  a mislabelled dump.

### Fixed
- **`ARCHITECTURE.md` §5 no longer reproduces the schema DDL.** The inline copy
  had gone stale — it still showed `last_accessed_at`, an `entities` table with
  no `node_id`, cascading foreign keys on `memory_entities`, and a
  `wiki_pages.topic` column, four shapes the schema tests assert are wrong. It
  now points at the generated files and the tests that police them. Tenet 3 and
  the §5 heading both read Version 27.

### Notes
- Nothing was removed by the regeneration. The four graph outbox triggers show
  as changed but differ only in line wrapping.
- Issue #100's hand-added `memories_outbox_au` guard came back identical in the
  v27 dump, so that annotated exception erased itself as predicted. A test now
  pins it rather than trusting the reasoning.
- This unblocks the downstream schema-dependent work: saved searches (#108),
  history/revert (#109), analytics (#112), reminders (#116–#118), and the
  `sensitive` tool fields (#105).

## 2026-08-03 — The sync outbox no longer records every read (#100)

### Fixed
- **`memories_outbox_au` fired on every `UPDATE`**, and this crate records
  access on read (`accessed_at`/`access_count`, PR #42) — so on a node with
  sync configured, a 20-result search enqueued 20 full-payload `sync_outbox`
  rows and pushed 20 no-op updates to every peer. The trigger now carries the
  reference's own second condition, `AND NEW.updated_at IS NOT OLD.updated_at`
  (`db.py`'s `_migrate_v21_to_v22`), so only genuine content changes enter the
  outbox. Nothing that previously synced stops syncing: LWW on the receiving
  side compares `updated_at`, so a row whose `updated_at` did not advance was
  already being discarded on arrival — this removes the round trip, not the
  effect.
- **A changed trigger body never reached an existing database.** Every
  statement in `schema_triggers.sql` is `CREATE TRIGGER IF NOT EXISTS`, and
  reconciliation compared tables only, so a vault created before this change
  would have kept the old trigger forever and gone on flooding its own outbox.
  `db::migrations::reconcile_triggers` now diffs each trigger's stored DDL
  against the generated one and drops the ones that differ, immediately before
  the create pass rebuilds them. This is also the mechanism the schema-v27
  work (#101) will need to get its outbox payload changes onto existing
  databases.

### Notes
- `schema_triggers.sql` is generated verbatim from a `remind_me` dump and
  normally not hand-edited. This guard is one deliberate, annotated exception:
  it is forward-ported from the reference's v22 rather than waiting for the v27
  regeneration (#101), which is a breaking change gated on a separate decision.
  Regenerating at v27 reinstates the identical line, so the exception erases
  itself rather than needing to be reapplied. See ADR-0007's 2026-08-03
  addendum for why this does not reopen the hand-transcription problem that
  ADR rejected.

## 2026-08-01 — Embedding-model versioning and auto-clear on mismatch (#96)

### Added
- **`embedding_meta` is now read and written.** The table already existed in
  the generated schema (schema-parity boilerplate, unused until now) but
  nothing in this crate ever touched it. `crate::vectors::embed_and_store`
  now records the backend/model/dimension that produced a memory's vectors
  (`Embedder::identity()`, a new trait method) after every successful write,
  matching the reference's own "recorded after a successful (re-)embed, not
  merely inferred from config" behavior.
- **A changed `REMIND_ME_EMBEDDING_BACKEND`/`REMIND_ME_OLLAMA_EMBED_MODEL`/
  `REMIND_ME_EMBEDDING_DIM` is detected at startup** (`db::schema::initialize_schema`,
  the same "check at every open" timing the reference uses) and clears the
  now-invalid `vec_embeddings`/`vec_chunks` rows automatically, so a
  forgotten `remind_me_reindex` after switching models can no longer leave
  semantic search silently scoring vectors from a different embedding space.
  A first-ever run with no prior `embedding_meta` state is deliberately a
  no-op — nothing recorded yet means nothing to have changed away from.
- See `docs/adr/0002-embeddings-ollama-and-brute-force-vectors.md`'s new
  addendum for how the reference's `memories_vec`-recreation-on-mismatch and
  ANN-index-invalidation steps were adapted to this crate's own
  `vec_embeddings` table and its lack of an ANN index.
## 2026-08-01 — Pre-migration snapshot guard (#95)

### Added
- **Schema reconciliation now snapshots the database before it changes
  anything**, closing the gap where a bad migration against the single
  SQLite file holding someone's memory store had no way back. Matches the
  reference's `_maybe_snapshot_before_migration`: triggered only when
  reconciliation actually has pending work to do (the on-disk version stamp
  is behind `SCHEMA_VERSION`, or a table already present differs from the
  generated schema — a rename or added column included, since either changes
  the table's stored DDL), skipped for a brand-new database with no rows in
  `memories` yet, and non-fatal on failure: a snapshot that can't be created
  (e.g. the `backups/` directory can't be written) is swallowed rather than
  blocking the migration it exists to protect against. Reuses
  `crates/remind_me_core/src/backup.rs`'s existing `create_backup` — no new
  backup logic. New logic lives in
  `crates/remind_me_core/src/db/migrations.rs`
  (`migration_pending`/`has_existing_data`/`snapshot_before_migration`),
  called from `apply()` before any table is touched.
- Tests: `crates/remind_me_core/tests/migration_snapshot_test.rs` — a
  brand-new database takes no snapshot, an up-to-date database with data
  takes no snapshot on reopen, a legacy-shaped database with data is
  snapshotted (and one with no rows is not), an old version stamp is
  snapshotted under a label reflecting that version, and a snapshot failure
  does not block the migration.

## 2026-08-01 — Query-contextual feedback is applied at search time (#94)

### Fixed
- **`remind_me_feedback`'s query-contextual mode was write-only.**
  `record_feedback` already stored `memory_feedback` rows with the query
  that prompted them, but nothing ever read them back — a down-voted
  result for a specific query came back unchanged on a repeat of that same
  query. Global `base_weight` demotion (the other feedback mode) was
  unaffected and worked correctly the whole time.

### Added
- **`crates/remind_me_core/src/vitality.rs`**: `contextual_feedback_adjustment`
  and `apply_feedback_adjustment`, porting the reference's
  `vitality.py` functions of the same name. Per candidate, Jaccard
  similarity between the current query and each stored feedback query is
  computed; matches below `FEEDBACK_SIMILARITY_THRESHOLD` (0.3) are
  ignored, matches at or above it contribute `±magnitude * similarity`
  (helpful/unhelpful), summed and clamped to `±FEEDBACK_ADJUSTMENT_CAP`
  (0.4).
- **`crates/remind_me_core/src/db/queries.rs::search_memories`** now calls
  `apply_feedback_adjustment` right after RRF fusion and before truncating
  to `limit`, applying the adjustment multiplicatively to `score` and
  re-sorting — the same pipeline position the reference uses.
- **`MemorySearchResult` gained `feedback_adjustment: Option<f64>`**,
  `None` unless an adjustment was actually applied, so callers can see when
  and how much a result's ranking was nudged.
- Tests: 21 new cases in `crates/remind_me_core/tests/feedback_test.rs`
  covering the similarity/threshold/cap arithmetic directly, ranking
  reorder (a lower-ranked result promoted above a higher one), and an
  end-to-end case through `search_memories` confirming a real query's score
  moves after feedback is recorded.

## 2026-07-30 — Live `dashboard`/`embeddings` status, dashboard PID-file liveness (#90)

### Fixed
- **`remind_me_server_status` no longer hardcodes `dashboard` and
  `embeddings` as permanently missing.** Both subsystems are real elsewhere
  in this workspace (`remind_me_api`'s dashboard, `remind_me_core`'s Ollama
  embedding backend) but the status tool had never been wired up to see
  them, so it told operators semantic search and the dashboard didn't exist
  even when both were actively running.

### Added
- **`embeddings` status reflects real config and reachability.**
  `crates/remind_me_core/src/status.rs`'s `server_status` now reports
  `Active`/`NotImplemented` from `embedder::resolve_embedder()` (config
  only, no network call — this module's own stated contract). The MCP
  dispatch layer (`remind_me_mcp/src/lib.rs`'s `remind_me_server_status`
  arm) overrides that with the new `embedder::embedding_status()`, which
  adds the live, cached "and reachable" probe via `available_embedder()` —
  matching the reference's own `_get_embedder()` check.
- **`crates/remind_me_core/src/pid.rs`**: a PID-file liveness mechanism for
  the dashboard, porting the reference's `remind_me_mcp/pid.py`. A JSON PID
  file (`server.pid`, beside the database file) is written by
  `rusty-remind-me api` on start and read cross-process by the MCP server;
  liveness is proven by parsing the file *and* a `GET {url}/health` probe
  (2s timeout) succeeding — a PID file whose health check fails is treated
  as stale and removed, same outcome as the reference's `os.kill(pid, 0)`
  staleness check without needing a new `libc` dependency (see the module's
  doc comment for why that trade-off is safe).
- **`rusty-remind-me api` refuses a double start** for the same database:
  it checks `pid::dashboard_status` before binding and exits with an error
  naming the already-running instance's URL and PID instead of silently
  colliding on the port.
- **`dashboard` status** in `remind_me_server_status` is now
  `pid::dashboard_status` merged in by the MCP dispatch layer, the same
  override pattern `sync`/`webhook`/`remote` already use — `running: true`
  with the URL/PID/start time when a live dashboard is found, `running:
  false` otherwise. An in-memory database (no on-disk location for a PID
  file) reports `not_implemented` rather than a false "not running".
- Tests: `crates/remind_me_core/tests/pid_test.rs` (PID-file write/read,
  live-health-check "running", stale-file cleanup, malformed-file cleanup),
  new cases in `status_test.rs` for `embeddings` configured/unconfigured,
  and new `remind_me_mcp` dispatch tests covering both subsystems'
  live-and-not-live cases end to end.

## 2026-07-30 — Single-user OAuth 2.1 authorization server for the remote connector (#86)

### Added
- **OAuth 2.1 authorization server (FT-07)**, mounted alongside `#85`'s
  FT-05 secret-path connector when `REMIND_ME_REMOTE_ISSUER` is set:
  RFC 8414 AS metadata, RFC 9728 protected-resource metadata, RFC 7591
  dynamic client registration, a mandatory PKCE (S256) authorization-code
  flow with refresh-token rotation, and RFC 7009 revocation. New
  `crates/remind_me_remote/src/oauth/` module (`issuer`, `pkce`, `types`,
  `provider`, `routes`) ports `remind_me_mcp/oauth.py` and `remote.py`'s
  OAuth-mode branch — hand-rolled from the reference's actual behavior and
  the RFCs it cites, since `rmcp` (this workspace's Rust MCP SDK) has no
  server-side auth framework equivalent to the Python MCP SDK's
  `mcp.server.auth` (its own `auth` feature is *client*-side OAuth only,
  confirmed by reading its source directly). See
  `docs/adr/0011-oauth-hand-rolled-no-server-side-sdk.md`.
- **Single-user `/consent` (GET+POST)**: no accounts, no sessions — the
  owner pastes the existing connector token to approve a requesting client.
  A wrong credential and an explicit deny produce the identical
  `access_denied` redirect (the form never leaks which part failed),
  matching the reference's `hmac`-style constant-time comparison via this
  crate's existing `constant_time_eq`.
- **`remind_me_revoke_clients`** registered in `remind_me_mcp` (alongside
  `remind_me_self_update`/`remind_me_check_update`): empty `client_id`
  **lists** every registered client with live access/refresh token counts;
  a non-empty `client_id` revokes exactly that one client's registration
  and every token it holds; there is no "revoke all" operation. Verified
  against the reference's `tools/admin.py`, not assumed from the parameter
  name (the issue's own explicit warning) — see the ADR and
  `tests/oauth_test.rs`'s `revoke_clients_semantics_*` test.
- **Issuer validation** (`oauth::validate_issuer`): must be an https origin
  (http allowed only for `localhost`/`127.0.0.1`, matching the installed
  MCP SDK's own local-testing carve-out), no path beyond `/`, no query, no
  fragment — never derived from the inbound `Host` header. DNS-rebinding
  protection stays disabled in OAuth mode for the same reason `#85`
  disabled it for the plain connector: the credential is the issuer-bound
  access token or the secret-path/bearer token, not `Host`.
- **Legacy coexistence**: the FT-05 secret-path URL and
  `Authorization: Bearer <connector-token>` both keep working when OAuth is
  active — `auth::secret_gate` gained a `GateConfig` (`oauth_mode`,
  extra allow-paths/prefixes for the OAuth routes and `/.well-known/`
  metadata) so one middleware serves both modes, rewriting the secret-path
  form into a bearer request that `oauth::require_bearer` (layered only
  onto `/mcp`) authenticates the same way it authenticates an issued OAuth
  token.
- `remind_me_core::remote` gained `OAuthStateStore` (JSON-file client/token
  persistence, `0600`, re-read on every operation so `remind_me_revoke_clients`
  running in the stdio process revokes a client on the *live* remote server
  immediately) and `RemoteStatus`'s `oauth_enabled`/`issuer`/
  `oauth_state_file`/`oauth_clients` fields, surfaced through
  `remind_me_server_status` the same way `#85`'s plain-mode fields already
  are. `OAuthStateStore` lives in `remind_me_core` (not `remind_me_remote`)
  so the synchronous `remind_me_revoke_clients` tool can use it without
  pulling in tokio/axum — the same sync/async split `RemoteConfig`/
  `RemoteStatus` already established.

### Testing
- 47 new unit tests: `oauth::issuer` (issuer validation), `oauth::pkce`
  (S256, including the RFC 7636 Appendix B test vector), `oauth::types`
  (redirect_uri pinning, scope validation), `oauth::provider` (the full
  authorize → consent → code → exchange → refresh → revoke flow, denial
  paths, expiry), `oauth::routes` (redirect-URI construction), plus new
  `remind_me_core::remote` tests for `OAuthStateStore` and the extended
  `RemoteStatus`/`RemoteConfig`.
- 15 new HTTP integration tests (`crates/remind_me_remote/tests/oauth_test.rs`,
  same style as `#85`'s `http_test.rs` — the real axum server on an
  ephemeral loopback port, no mocking): the full PKCE flow end to end
  (register → authorize → consent → code → token → authenticated `/mcp`
  round-trip → refresh rotation → revocation), dynamic client registration
  and its rejection paths, wrong-owner-credential/explicit-deny parity,
  a PKCE mismatch that does *not* consume the code, single-use code
  replay, `remind_me_revoke_clients`' list-vs-revoke-one semantics, a
  malformed issuer rejected at `build_router` build time, and the legacy
  secret-path/bearer token still authenticating in OAuth mode.
- A real, environment-specific flakiness bug was found and fixed while
  building this out: `OAuthStateStore`'s writes now use an explicit
  `File`+`sync_all` instead of plain `fs::write`, and both `read`/`write`
  retry with backoff — a same-process read was intermittently not seeing
  its own immediately-preceding write under this sandbox's parallel test
  execution (0 failures across 90+ full-suite runs after the fix; see the
  ADR for the full root-cause writeup).
- **Not yet validated: a real claude.ai custom connector's OAuth discovery,
  consent, and token flow.** Same outstanding item `#85` recorded for the
  transport half — this sandboxed environment has no network path to
  exercise it. Must be performed by a human before this is considered fully
  done.

### Docs
- `docs/adr/0011-oauth-hand-rolled-no-server-side-sdk.md`: the
  server-side-SDK investigation (`rmcp`'s `auth` feature is client-side
  only), the hand-roll decision, the `client_id=""` semantics verification,
  and the filesystem-flakiness fix.

## 2026-07-30 — Remote MCP connector over Streamable HTTP (#85)

### Added
- **`remind_me_remote`**: a new workspace crate serving the MCP server as a
  remote connector over real MCP Streamable HTTP transport — session-managed
  SSE via the official `rmcp` (3.0.1) Rust MCP SDK, gated by the reference's
  FT-05 secret-path/bearer auth (`remind_me_mcp/remote.py`'s
  `SecretPathMiddleware` / `build_remote_app`'s no-issuer branch). Two ways
  in, matching the reference: `GET`/`POST /mcp/<token>` (path segment,
  constant-time compared, rewritten to `/mcp` before reaching the transport)
  and `/mcp` directly with `Authorization: Bearer <token>`. `GET /health`
  stays unauthenticated (SE-04 parity). Wrong token or wrong path both 404
  identically — neither leaks whether the real endpoint exists. OAuth
  (FT-07) and `remind_me_revoke_clients` are the separate, blocked-on-this
  `#86`, out of scope here.
- `tokio`/`axum`/`rmcp` are dependencies of `remind_me_remote` only —
  `remind_me_core`, `remind_me_api`, `remind_me_mcp`, and `remind_me_cli`
  stay synchronous and architecturally untouched, per the decision recorded
  on `#57`. `remind_me_cli` gained one `remote` subcommand that calls into
  `remind_me_remote::run_blocking` (which owns its own tokio runtime)
  instead of gaining any async code of its own.
- **A thin `rmcp::ServerHandler` adapter** (`remind_me_remote::handler::RemindMeHandler`),
  not a reimplementation of tool/resource/prompt dispatch: investigation of
  `rmcp` 3.0.1's actual API (its source, vendored and read directly — see
  `docs/adr/0010-remote-mcp-transport-rmcp-typed-adapter.md`) found no raw
  JSON-RPC passthrough mode, only a typed trait, so each handler method
  builds the same JSON-RPC envelope the stdio transport sends and calls
  `McpServer::handle_request` — the crate's one existing, already-tested
  dispatch entry point — on `tokio::task::spawn_blocking`.
- Default bind is loopback-only (`127.0.0.1:8768`,
  `REMIND_ME_REMOTE_HOST`/`REMIND_ME_REMOTE_PORT`); binding wider without a
  tunnel in front logs a startup warning (`remind_me_remote::warn_if_widened`,
  backed by the pure, directly-tested `is_loopback_host`) — this app never
  terminates TLS, matching the reference's own posture exactly.
- **Token resolution** (`remind_me_core::remote::resolve_connector_token`):
  `REMIND_ME_REMOTE_TOKEN` env var, else a token persisted at
  `~/.remind_me/connector_token` (0600 on unix), generated on first use from
  two concatenated `uuid` v4s (~244 bits of entropy) rather than a new `rand`
  dependency for one call site. `remind_me_server_status` now merges in a
  `remote` field (`enabled`, `host`, `port`, `token_file`, `token_configured`)
  the same way it already merges in `webhook`/`sync_peer`/`sync` — matching
  where the reference itself surfaces `get_remote_status()` (folded into its
  own `remind_me_server_status`, not a separate tool).

### Testing
- 6 new unit tests in `remind_me_core::remote` (token/config resolution,
  status reporting), 6 in `remind_me_remote` (auth path-rewriting, bind-host
  classification, handler `Send`/`Sync`), and 7 HTTP integration tests
  (`crates/remind_me_remote/tests/http_test.rs`) driving the real
  axum/rmcp server end to end: health unauthenticated, missing/wrong bearer
  401, wrong secret-path token and an unrelated path both 404 with an
  identical body, a real `initialize` negotiating a session over actual SSE
  framing (asserted directly, not assumed), and a real `remind_me_add` tool
  call round-tripping through `McpServer::handle_request` over the bearer
  path while reusing the session the secret-path form opened.
- **Not yet validated: a real claude.ai custom connector.** This sandboxed
  environment has no network path to reach one, so everything above proves
  protocol shape and this crate's own auth/routing correctness against
  `rmcp`'s real transport — not interop with an actual MCP client in the
  wild. That validation is still outstanding and must be performed by a
  human (add the tunneled `/mcp/<token>` URL as a claude.ai custom connector
  and confirm tool calls succeed) before `#85` is considered fully done.

### Docs
- `docs/adr/0010-remote-mcp-transport-rmcp-typed-adapter.md`: the
  `rmcp`-vs-hand-rolled decision, what its API investigation actually found,
  and the `ServerHandler` adapter design.

## 2026-07-30 — Consolidate near-duplicate memories (#50)

### Added
- **`remind_me_consolidate`**: finds clusters of near-duplicate memories by
  embedding similarity and merges them into one canonical representative,
  reusing the `superseded_by` supersession mechanism already in this crate
  (the same one `supersede_contradicting_facts` uses for contradictions)
  rather than a new schema concept. Unblocked by `#49` landing on `main`
  (`vec_chunks`/cosine similarity).
- **Pure clustering/merge layer** (`remind_me_core::consolidation`), mirroring
  the reference's split between `consolidation.py` (no DB access) and
  `tools/lifecycle.py` (the DB-touching handler): `find_clusters` groups
  memories via Union-Find over pairwise cosine similarity — transitive, so
  A~B and B~C cluster all three even when cos(A, C) itself falls short —
  `pick_canonical` selects the highest-vitality member (tie-broken by most
  recent `accessed_at`, keeping the *first* tie like Python's `max()` rather
  than Rust's `Iterator::max_by`, which keeps the last), and `merge_cluster`
  combines content and sums access counts across the merged memories.
- **Two-phase, safe by default**: `dry_run` (the default `true`) reports
  clusters — canonical, members, and each member's similarity to the
  canonical — without touching the store. Actually merging a cluster when
  `dry_run: false` requires a `summaries: {canonical_id: summary}` entry for
  it (an LLM-authored distillation, produced client-side exactly like
  `remind_me_decompose`/`remind_me_normalize_apply` already are); a cluster
  found but missing a summary is reported in `skipped_no_summary`, never
  silently merged with a raw line union — the reference's own `#55` fix,
  confirmed from its current source rather than an older description of it.
  A merge updates the canonical's content/access_count/tags/vitality,
  supersedes every other member, and best-effort re-embeds the canonical
  with the merged content.
- `similarity_threshold` (default 0.85, clamped 0.5..=1.0), `limit` (default
  500, clamped 10..=5000, capping the SQL fetch) and a second, independent
  `CONSOLIDATE_MAX_CANDIDATES` (1500) ceiling on the clustering step's own
  O(n^2) comparison cost — both matching the reference. Bounds are clamped
  rather than rejected, this port's established convention elsewhere (e.g.
  `EntityTraverseInput::hops`) even though the reference's Pydantic model
  itself rejects out-of-range input.
- 22 new tests: 13 pure unit tests inline in `consolidation.rs` (no
  clustering below threshold, a transitive three-member chain, `max_candidates`
  truncation, canonical selection and its tie-break including the
  first-vs-last-max distinction, line de-duplication, access-count summing,
  tag merging) and 9 integration tests in `consolidate_test.rs` (category
  scoping, `limit` capping the candidate pool before clustering ever runs,
  dry-run leaving the store untouched even with a summary supplied, a
  missing-summary cluster being skipped not merged, and a superseded member
  dropping out of a later consolidation pass).

### Notes
The reference's re-embed of the merged canonical is a fire-and-forget async
background task; this crate has no async runtime, so it re-embeds
synchronously, best-effort, in the same place every other content-mutating
write in this crate already does it (`add_memory`, `apply_normalizations`).

## 2026-07-30 — Fix an ADR numbering collision

### Fixed
- `docs/adr/0002-otel-tracing-hand-rolled-otlp-http-export.md` and
  `docs/adr/0002-embeddings-ollama-and-brute-force-vectors.md` landed
  independently via separate merges, each unaware the number was already
  taken (a third, `docs/adr/0002-dashboard-vendored-jsx-and-cors.md`, was
  caught and renumbered to `0008` while resolving a merge conflict).
  Renumbered the OpenTelemetry ADR to `0009` — its own internal `# ADR-0002:`
  header updated to match, and the one other reference to its old filename
  (in this file's own OpenTelemetry entry, below) updated too.

## 2026-07-30 — Serve the dashboard, and CORS to match (#78)

### Added
- **`GET /` serves the dashboard**: `remind_me_mcp/dashboard/App.jsx`
  vendored verbatim (a backend-agnostic client-side React component that
  only ever calls `window.location.origin + "/api"`, so it needed no
  adaptation) into `crates/remind_me_api/src/dashboard/App.jsx`, wrapped in
  the reference's own `_build_dashboard_html()` HTML exactly — same pinned
  CDN React/ReactDOM/Babel builds, same Subresource Integrity hashes.
  Registered in the same `ROUTES` table as every `/api/*` route, and
  unauthenticated even when `REMIND_ME_API_KEY` is set, matching the
  reference.
- **CORS**, matching the reference's `CORSMiddleware` exactly
  (`allow_origin_regex=r"http://(localhost|127\.0\.0\.1)(:\d+)?"`,
  confirmed from source; every method and header allowed): a hand-rolled
  origin matcher (`http::cors_allowed_origin`), no new `regex` dependency,
  applied to **every** response this server sends via a new
  `write_response_cors` — not just `/api/*` — the same way Starlette's
  middleware wraps the whole app. A non-matching or absent `Origin` gets no
  CORS headers at all, which is what makes the browser refuse a
  cross-origin response rather than this crate silently allowing everything.
- `OPTIONS` (a CORS preflight) is answered uniformly before routing or auth
  — 200 with CORS headers if the origin matches, none if it doesn't —
  matching the reference's own preflight handling.

### Notes
`docs/adr/0008-dashboard-vendored-jsx-and-cors.md` records the decision and
one deliberate scope cut: `sidecars.py` (Windows Job Object process
supervision for an SSH tunnel and, optionally, a separate dashboard-UI
process) is out of scope here — it's driven from the sync loop in the
reference, so `#57` is its more natural home if it's ported at all.

The dashboard still requires network access to `unpkg.com` on first load,
exactly like the reference — an inherited limitation, not a regression.
Verified live: `GET /` serves correct HTML end to end and the page reaches
`#root` with zero errors when there's direct network access to the CDN;
only the three CDN `<script>` fetches fail without it, matching the
reference's own stated offline limitation.

## 2026-07-30 — Optional OpenTelemetry tracing (#77)

### Added
- **`telemetry::maybe_span(name)`**, matching `remind_me_mcp/telemetry.py`'s
  `maybe_span()` exactly in shape: a guard that is a genuine no-op whenever
  tracing is disabled, unconfigured, or has permanently failed — a call
  site never has to branch on whether tracing is on. `Span::mark_error()`
  records that the operation the span timed failed (`status.code = ERROR`
  on export, `OK` otherwise).
- Instrumented at all four of the reference's boundaries — every MCP tool
  call (`tool.{name}`), each folder-watcher scan pass (`watcher.scan`), each
  webhook ingest request (`webhook.ingest`), and (now that `#57`'s sync
  worker exists) each sync cycle (`sync.cycle`), marked as an error span when
  the cycle records a failure against any remote.
- `REMIND_ME_OTEL_ENABLED` (off unless `true`/`1`/`yes`), `REMIND_ME_OTEL_ENDPOINT`
  (defaults to the real OTLP exporter default, `http://localhost:4318/v1/traces`,
  confirmed against the spec rather than the bare host:port the env var's own
  doc-comment paraphrases), `REMIND_ME_OTEL_SERVICE_NAME` (defaults to
  `remind-me-mcp`) — matching the reference's three config vars.
- A hand-rolled OTLP/HTTP JSON exporter (`resourceSpans`/`scopeSpans`/`spans`,
  hex-encoded ids, nanosecond timestamps), not the real OTEL SDK — full
  reasoning in `docs/adr/0009-otel-tracing-hand-rolled-otlp-http-export.md`.
  Spans export from a dedicated background thread over a bounded channel
  (the same shape `SyncWorker` already uses) so a slow or unreachable
  collector never blocks the tool call, watcher pass, webhook request, or
  sync cycle the span is timing; a full channel just drops the span.
- Any export failure permanently disables tracing for the rest of the run,
  matching the reference's `_get_tracer()` exactly, reported via a queryable
  `telemetry::last_error()` rather than a logging framework this crate
  doesn't otherwise depend on.

### Notes
`telemetry::is_enabled()` is not yet wired into `remind_me_server_status` —
the reference's own `ServerStatus` has only `Active`/`NotImplemented`
variants, neither of which fits "built here, but off by configuration"
correctly; extending that enum is a separate, small follow-up rather than an
unrequested change bundled into this one.

## 2026-07-30 — Fix a flaky graph-sync test (#81)

### Fixed
- `graph_sync_test.rs::pull_entities_applies_the_hubs_entities_and_persists_a_namespaced_cursor`
  failed intermittently under the default concurrent test harness (root
  cause: it wrote to the hub-side database without holding the file's
  `ENV_LOCK`, so a concurrently-running test's `enable_sync("local-node")`
  could transiently stamp the inserted entity's `node_id` from the
  process-wide `NODE_ID_ENV`, causing the pull's own `exclude_node`
  filter to silently exclude it). Now holds `ENV_LOCK` and explicitly
  disables sync env vars for the duration of the write, matching every
  other test in the file that touches process-global sync configuration.
  Applied the same guard to the neighboring `pull_links_and_pull_entity_relations`
  test as a preventative measure against the same class of race.

## 2026-07-30 — Multi-node sync: `memories` and the knowledge graph (#57)

### Added
- **Sync client**: `sync::push_outbox` drains this node's `sync_outbox` to a
  configured hub, paged (`BATCH_SIZE=200`), marking rows sent per-remote via
  `sync_sends` — either the exact ids a modern hub reports processed, or
  (a count-only legacy response) the whole page. `sync::pull_remote` pages
  a hub's changes back (`PULL_PAGE_SIZE=500`, capped at `MAX_PULL_PAGES=100`
  per cycle), applying each via the conflict-resolution engine below and
  persisting a keyset `(updated_at, id)` cursor per remote in `sync_log`.
- **Conflict resolution** (`sync::upsert_record`): last-write-wins on
  `updated_at` — a *tied* timestamp means the incoming side loses, not a
  no-op and not a win — with `tags` union-merged (dedup, order-preserving)
  and `metadata` shallow-merged per key (the LWW winner's value wins on a
  collision, never recursively), **both regardless of which side wins**.
  A winning update never touches `created_at` (insert-only). Applying an
  incoming record echo-suppresses only the outbox row that very write just
  created, leaving a genuinely concurrent local edit to the same memory
  untouched.
- **This node's own peer server** (`sync::PeerServer`/`SyncPeer`): serves
  `GET /health`, `POST /sync/push`, `GET /sync/pull` — the exact same
  protocol this node's own client speaks to a hub, since hub and peer are
  the same protocol against different endpoints, matching the reference.
  Bearer-authenticated via `REMIND_ME_SYNC_SECRET`; off unless that secret
  is configured, independent of whether this node is also configured to
  sync outward.
- **A background `SyncWorker`** runs push-then-pull-then-prune every
  `REMIND_ME_SYNC_INTERVAL` seconds (default 60) against the configured
  hub. Enabled only when `REMIND_ME_NODE_ID`, `REMIND_ME_HUB_URL`, and
  `REMIND_ME_SYNC_SECRET` are all set — matching the reference's
  `SYNC_ENABLED` exactly — and started once from the CLI's real server
  entry point, not from `McpServer::new` (which the test suite also uses
  to build a server per test).
- `add_memory` now stamps `node_id`/`client` from
  `REMIND_ME_NODE_ID`/`REMIND_ME_CLIENT` on every write, unconditionally —
  not gated on sync being enabled, matching the reference exactly, so a
  node that turns sync on later already knows which of its existing
  memories were its own. `remind_me_update` does not re-stamp them, also
  matching the reference.
- `delete_memory` now tombstones (`deleted_at` + `updated_at` set) instead
  of hard-deleting when sync is configured — a hard `DELETE` produces no
  outbox row at all (the sync triggers only fire on INSERT/UPDATE), so it
  would otherwise silently resurrect on the next pull elsewhere. A node
  with sync disabled deletes immediately, exactly as before.
- `remind_me_server_status` gained `sync_peer` and `sync` fields, merged in
  by the MCP layer the same way `webhook`'s already is.
- `docs/adr/0004-sync-protocol-and-conflict-resolution.md`.

- **Knowledge-graph sync** — `entities`, `entity_relations`, and
  `memory_entities` mention links now sync alongside `memories`, over three
  new endpoints (`/sync/pull_entities`, `/sync/pull_links`,
  `/sync/pull_entity_relations`), each with its own namespaced `sync_log`
  cursor (`"{remote_id}#entities"` etc.). `sync::graph::ensure_schema`
  installs this crate's own outbox triggers for these three tables — there
  is no generated-schema equivalent, only `memories` ships one.
- Entities get their own sync-specific conflict resolution
  (`sync::upsert_entity_record`): LWW on `name`/`kind`/`node_id`, with
  `aliases` always union-merging regardless of the winner — a distinct
  function from the interactive `upsert_entity` used by direct tool calls,
  which has its own different "existing kind wins" merge rule. Relations
  and links are immutable insert-or-ignore, with no foreign key by design:
  a link or relation may reference a memory/entity that hasn't arrived on
  this node yet, and the row simply waits rather than erroring.
- A push batch is naturally heterogeneous — every graph-table trigger
  funnels into the same `sync_outbox` a memory row already uses, tagged
  with a `record_type` key (absent means `"memory"`, for backward
  compatibility). `sync::apply_incoming_record` dispatches each record in a
  batch to the right conflict-resolution function.
- `docs/adr/0005-graph-sync.md`, including a real bug this work caught
  before it shipped: the outbox-push "did the peer accept this" check
  originally matched on `sync_outbox.memory_id`, which for a link row
  holds only the memory half of its identity, not its wire id
  (`memory_id|entity_id`) — every link would have been silently retried
  forever. Fixed by matching on the record's own `payload["id"]` instead,
  for all four record types.

- **Peer discovery** — `sync::discover_peers` combines a static peer list
  (`REMIND_ME_STATIC_PEERS`, a JSON array of `{"node_id", "url"}` objects)
  with Tailscale's local API (`GET /localapi/v0/status` over a Unix
  socket, `REMIND_ME_TAILSCALE_SOCKET` to override the platform-default
  path). Every `Online` Tailscale peer with an address is a candidate,
  addressed at `http://{ip}:{PEER_PORT}`; whether it's actually a
  `remind_me` instance is decided by probing `/health` right before
  syncing (`sync::probe_peer`), the same check the hub already gets — not
  a tag or hostname filter at discovery time. Static peers are processed
  first, so one wins a URL collision with a Tailscale-sourced duplicate.
  The background `SyncWorker` now syncs (push + all four pulls) with the
  hub, then every discovered peer in turn, skipping any that name this
  node's own `node_id` or fail the health probe.
- `docs/adr/0006-peer-discovery.md`, including one deliberate divergence:
  a malformed `REMIND_ME_STATIC_PEERS` *value* degrades to an empty peer
  list instead of crashing the process at startup the way the reference's
  own unguarded `json.loads` does — matching this crate's consistent
  graceful-degradation posture for every other optional feature, since the
  reference's behavior here reads as an oversight rather than a
  considered design choice. A malformed individual *entry* within an
  otherwise-valid array is still skipped, matching the reference exactly.

### Scope — matches the epic's own suggested split, three slices in
Per the issue's explicit instruction to split this epic: **`memories`, the
knowledge-graph tables, and peer discovery (static list + Tailscale)**.
Still no OAuth and no `remind_me_revoke_clients` — its own follow-up
issue, the same way `#59` was already split out of this epic for the
outbox-growth defect.

### Fixed: tombstone propagation, and every outbox trigger's `sync_flags` gate (#76)
The generated `schema_*.sql` files were dumped from an earlier `remind_me`
snapshot whose `memories_outbox_ai`/`_au` had no `WHEN` guard and a
23-column payload ending at `superseded_by` — missing `doc_id`,
`chunk_index`, and (critically) `deleted_at`, so a `delete_memory`
tombstone had no way to reach another node at all. Re-running the
reference's actual schema code (`db.py`'s `_ensure_schema`, imported
standalone rather than hand-transcribed) against a fresh SQLite connection
confirmed the current shape: both triggers gated on
`sync_flags.sync_enabled = '1'`, a 26-column payload, and — a second,
independent finding — the four graph-table outbox triggers
(`entities_outbox_ai`/`_au`, `entity_relations_outbox_ai`,
`memory_entities_outbox_ai`) are themselves part of the reference's
generated schema, not something this crate needed to hand-roll. All three
`schema_*.sql` files were regenerated from that dump; `sync::graph`'s
hand-rolled trigger installer was removed entirely now that its
triggers live in the generated file like every other one.

Every outbox trigger firing at all is now conditional on
`sync_flags.sync_enabled`, reconciled against the live configuration on
every open by the new `sync::reconcile_sync_enabled_flag` — matching the
reference's own `_reconcile_sync_enabled_flag` exactly, including its
backfill-on-first-enable behavior for `memories`/`entities`/
`memory_entities` (deliberately not `entity_relations`, matching a real
omission in the reference rather than "fixing" it into a difference).
A node that never configures sync now queues nothing in `sync_outbox` at
all — closing the growth problem `#59`'s `prune_outbox` was a downstream
workaround for, at the actual source, matching the reference.

`SyncRecord` gained `deleted_at`, applied through the same last-write-wins
path as every other column — this is what actually lets a tombstone
propagate. `doc_id`/`chunk_index` remain unapplied on receipt, matching the
reference's own receiving side exactly (it sends them for wire column-list
parity but never reads them back either). See ADR-0007.

Re-embedding a synced memory is still deliberately left to
`remind_me_reindex` (`#49`) rather than done inline here — `upsert_record`
never calls the embedder, so a synced memory has no vector until the next
reindex, exactly like any other bulk-arrived memory (`dbs`, MemPalace,
chat/document import). Hard-deleting old tombstones once every reachable
peer has almost certainly observed them (the reference's
`sync._compact_tombstones`) is not implemented here — a real, separate gap
for its own follow-up, not folded into this fix.

## 2026-07-29 — `remind_me_check_update` and `remind_me_self_update` (#58)

### Added
- **`remind_me_check_update`** — read-only, no inputs. Fetches from
  `origin` and compares `HEAD` against `origin/main`, reporting whether an
  update is available, how many commits behind, and (up to 10) their
  one-line messages. Ports the reference's `check_for_update()` directly —
  nothing about this step depends on how the running binary was built or
  installed.
- **`remind_me_self_update(force: bool = false)`** — `git pull --ff-only`
  (refusing a working tree with uncommitted changes unless `force` is set),
  followed by `cargo build --release --workspace` in place of the
  reference's `pip install -e .`. Always reports `restart_required: true`
  on success. `force` only bypasses the dirty-tree guard, never the
  fast-forward-only pull — a diverged local history is refused either way,
  verified directly against the reference's `perform_update()` rather than
  assumed. A build failure after a successful pull is rolled back
  automatically (`git reset --hard` to the pre-pull commit); if the
  rollback itself fails, the error names the exact manual recovery command.
- A background startup check (`start_background_check`, called once from
  the CLI's actual `server`/`mcp` entry point — deliberately not from
  `McpServer::new`, which the test suite also uses to build a server per
  test) that surfaces a one-shot notice on whatever tool call happens to
  come first afterward, then clears. `REMIND_ME_AUTO_UPDATE_CHECK=false`
  skips it; the two manual tools are unaffected either way.
- `docs/adr/0003-self-update-strategy.md` — records the decision the issue
  required before implementing: the reference's own mechanism (`git pull`
  + `pip install -e .`, coherent because an editable install's source tree
  *is* the running installation) has no equivalent for a compiled binary,
  so self-update here means "pull and rebuild, then require a restart,"
  not "fetch a prebuilt release binary and swap it" (no release pipeline
  exists to fetch from) and not "check-only" (the issue names that as the
  fallback if a real update path isn't worth porting — rebuilding is a
  small addition on top of the git plumbing the read-only check already
  needs). Also records why repository discovery walks up from the
  process's current working directory rather than the executable's own
  path, unlike the reference.

### Notes
Repository discovery requires running `remind_me_check_update`/
`remind_me_self_update` from inside the repository (or a subdirectory of
it) — a real, stated divergence from the reference, not a silent
approximation. A `cargo install`ed binary has no fixed relationship to the
source tree that produced it the way an editable pip install's package
files always live inside the repo they came from, so there is no
executable-path-based discovery to fall back to; self-update is only a
coherent operation at all when it's clear which checkout it means.

Tested against real, disposable git repositories under a temp directory
(a local filesystem "origin" plus a clone of it — git treats a path remote
exactly like any other, no network needed): up to date, behind by N
commits with correct messages, an unreachable origin, a dirty tree refused
without `force`, `force` still refusing a diverged (non-fast-forward)
history, a successful pull-and-build, and a build failure's automatic
rollback. The MCP-level test suite deliberately does not invoke either
tool end to end — unlike every other tool tested there, both discover
their repository from the test binary's own working directory, which
inside this workspace's test suite is this very checkout; running
`remind_me_self_update` for real there would rebuild the actual repository
under test. Registration and input schemas are asserted instead, with the
behavioral coverage living entirely in `updater.rs`'s own unit tests
against disposable repos.

## 2026-07-29 — Embeddings and semantic search, plus `remind_me_reindex` (#49)

### Added
- **Semantic search**, wired into the existing RRF fusion in `retrieval.rs`:
  `rank_rrf` now takes both a keyword-ranked list and a semantic-ranked
  list and fuses them, so `MemorySearchResult.vec_score` is finally real
  instead of always `None`. A memory found by only one list is not
  penalized to zero on the other — it gets the same past-the-end penalty
  rank the vitality term already used for a dormant memory. When semantic
  search never ran at all (no embedder configured or reachable), `vec_score`
  reports `None`, not a misleading constant score that would look like it
  carried information.
- **`remind_me_reindex`** — a new MCP tool, no inputs, matching the
  reference exactly: embeds every memory that has no vector yet, leaving
  existing embeddings untouched. Safe to run repeatedly, and reports
  `degraded: true` (rather than silently doing nothing) when no embedder is
  configured or reachable.
- An embedding backend behind a new `Embedder` trait
  (`crates/remind_me_core/src/embedder.rs`), implemented for a local
  **Ollama** daemon's `POST /api/embed` — a hand-rolled HTTP client over
  `std::net::TcpStream`, the same pattern already established for the
  webhook endpoint (#56) and the HTTP API (#48). Off unless
  `REMIND_ME_EMBEDDING_BACKEND=ollama` is set, matching the folder watcher
  and webhook convention that the heavier optional feature stays off until
  asked for. `add`/`update` embed inline when an embedder is available;
  every other write path (bulk imports, capture, decompose, normalize)
  relies on `remind_me_reindex` as its backstop.
- `docs/adr/0002-embeddings-ollama-and-brute-force-vectors.md` — records the
  backend decision the issue required before writing any of this: Ollama
  over an in-process ONNX Runtime engine (verified feasible, not chosen, for
  scope reasons), and a new `vec_embeddings` table over `sqlite-vec`'s
  `vec0` virtual table (no mature Rust binding exists, and bundling a
  second native shared library per platform contradicts this port's
  established dependency-avoidance pattern).

### Notes
**The issue's acceptance criteria says vectors are stored in `vec_chunks`
itself; that isn't what the reference actually does.** Reading `db.py`
showed the reference's real vector store is `memories_vec`, a separate
`sqlite-vec` `vec0` virtual table — `vec_chunks` is only ever the rowid map
back to `memory_rowid`/`chunk_ix`, in the reference as much as in this
crate's own already-generated schema. This port introduces its own
`vec_embeddings(vec_rowid, embedding)` table instead of attempting to load
`sqlite-vec` as a runtime extension, created by this crate's own code (not
added to `schema_tables.sql`, which is generated verbatim from the
reference's `sqlite_master` and is not this crate's file to hand-edit). A
database shared with `remind_me` is unaffected either way: neither side
reads or writes the other's vector table.

Vectors are stored as raw float32 bytes with dimension inferred from
`len(bytes) / 4`, matching the reference's own convention exactly, so a
384/768/1024-dimensional model all round-trip without a schema change.
Semantic search itself is a brute-force cosine-similarity scan in Rust, not
a SQL `MATCH` — identical retrieval quality to the reference's own exact
scan below its `ANN_MIN_CHUNKS` threshold, just a different mechanism for
getting there.

ANN (explicitly optional in the issue, and only consulted above a chunk-count
threshold most vaults will never reach), reranking, and query expansion are
out of scope for this change — see ADR-0002's "Alternatives considered" and
"Consequences" for why, and what would have to be revisited to add any of
them later.

Deleting a memory now also deletes its `vec_chunks`/`vec_embeddings` rows —
needed because SQLite reuses freed rowids, so without this cleanup a new
memory landing on a deleted one's old rowid would silently inherit its
stale vectors.

## 2026-07-29 — Import a MemPalace ChromaDB store (#53)

### Added
- **`remind_me_import_mempalace`** — bulk-imports MemPalace drawers by
  reading its persistent ChromaDB store's metadata segment directly,
  read-only. A drawer carrying `remind_me`'s own memory frontmatter has its
  `category`/`tags`/`created` restored; everything else becomes one opaque
  memory per drawer, tagged with its wing and room.
- `docs/adr/0001-mempalace-chroma-sqlite-read.md` — the first ADR in this
  repo, recording the investigation the issue asked for before writing any
  code: Chroma's local persistence keeps documents and metadata in an
  ordinary SQLite file (`collections`/`segments`/`embeddings`/
  `embedding_metadata`, with a document's text under the reserved key
  `chroma:document`), verified stable from `chromadb` 0.5.0 (the reference's
  own minimum pin) through 1.5.9. The vector segment — the actual HNSW
  index — is never opened.
- A `mempalace` entry in the connector registry, `file_import_kind: false`,
  matching `dbs`'s precedent from #52: listed for discovery, not dispatch.

### Notes
This was the one import source in the backlog with a genuinely hard
dependency — Rust has no ChromaDB client — and the issue was explicit that
declining the tool was a legitimate outcome if direct reading wasn't
feasible. It turned out to be the wrong question: the reference's own read
(`collection.get(..., include=["documents", "metadatas"])`) never asks Chroma
for a vector in the first place, so "read a vector database" was never
actually required. Once that was verified rather than assumed, this became
comparable in shape to `#52`'s `dbs` importer — read a foreign SQLite schema,
directly, read-only.

**The issue's acceptance criteria says frontmatter-bearing drawers restore
their original `id`; the reference does not do this.** `pull_mempalace`
parses a drawer's `id:` frontmatter field into a dict and never reads it
again — the memory id is always freshly minted, matching every other memory
this crate creates. This is matched deliberately, not "fixed": these gap
issues track the reference's actual behaviour, and a test
(`a_native_drawers_frontmatter_id_is_not_restored`) asserts the real behaviour
directly so a future change does not quietly turn this into a divergence.
`category`/`tags`/`created` genuinely are restored, and `source` is restored
too but always prefixed `mempalace:` — also matched exactly, not idealized.

Unlike `dbs_import`, there is no edit-detection: dedup is keyed on
`drawer_id` alone, so an edited drawer that keeps its id is silently skipped
on a rerun. This matches the reference exactly — it has no content-hash
column to notice the edit with — and is asserted directly for the same
reason as the `id` point above.

`REMIND_ME_MEMPALACE_PATH` (default `~/.mempalace/palace`) is operator
configuration, not a per-call argument — `MempalaceImportInput` has no path
field, matching the reference's own `MempalaceImportInput`. This is why it
does not go through the import-roots containment check (`SE-02`) a
caller-supplied path would: nothing about this path is caller-supplied.

The wing/room filter and pagination are applied in Rust, over every drawer in
the collection, rather than pushed into Chroma's own query planner the way
the reference does (`collection.get(where=..., limit=, offset=)`) — reading a
flat key/value table makes that just as simple locally, and it avoids
depending on whatever internal query-planning API a given Chroma version
exposes.

## 2026-07-29 — The HTTP API grows from 2 routes to 19 (#48)

### Added
- **17 new HTTP routes**, taking `remind_me_api` from `/health` and `/stats`
  to near-parity with the reference's REST surface: memory CRUD and search
  (`/api/memories`, `/api/memories/{id}`, `/api/memories/search`), three
  bulk operations with no MCP-tool equivalent (`/api/memories/bulk/delete`,
  `/bulk/tag`, `/bulk/reclassify`), the entity graph
  (`/api/entity`, `/api/entities`, `/api/entity/traverse`), import/export
  (`/api/import`, `/api/export`), vitality (`/api/vitality`), and the
  read-only wiki surface (`/api/wiki`, `/wiki/search`, `/wiki/load`,
  `/wiki/status`, `/wiki/{slug}`).
- New, tested `remind_me_core` functions backing routes with no MCP-tool
  equivalent: `queries::{bulk_delete, bulk_tag, search_paginated}`,
  `entity::{entity_profile, list_entities}`, `wiki_fs::pending_compile_count`,
  `fts::extract_entity_token`, `import_paths::validate_import_database`.
- `remind_me_api` is now a synchronous `std::net` server, one connection at a
  time — the same shape `webhook.rs` (#56) established, and for the same
  reason: every handler takes the database lock, so a thread per connection
  would not finish requests faster. The `tokio` dependency is gone from both
  `remind_me_api` and the CLI.

### Auth posture — stated explicitly, not inherited silently
The reference always runs authenticated (an auto-generated, persisted key).
This crate does not reproduce that — auto-generating a secret needs a vetted
random source and a place to persist it, and improvising one for a security
token is worse than not having the feature yet. Instead:

- **`REMIND_ME_API_KEY` unset**: `GET` routes stay open (this crate's
  existing pre-#48 behaviour for `/stats`, carried forward explicitly).
  Every mutating route is refused with 401 — adding write routes is the part
  that actually changes this surface's risk profile, so it does not default
  open.
- **Set**: every `/api/*` request, read or write, requires
  `Authorization: Bearer <key>`, compared via the same
  `remind_me_core::webhook::constant_time_eq` the webhook endpoint uses —
  one bearer-auth implementation, not two to drift apart.
- **`GET /health`** is always public, matching the reference's own
  rationale: a liveness probe has to work whether or not auth is configured.
- Every mutating request additionally needs a JSON `Content-Type` (415
  otherwise) — the reference's CSRF hardening, kept regardless of the auth
  posture above.

CORS is not implemented: nothing in this crate serves the dashboard HTML the
reference's CORS policy exists to protect a browser tab talking to.

### Notes
`GET /api/memories/search` extracts an `entity:NAME` token from `q`
(`FT-04`), narrowing results to memories linked to that entity or matching it
structurally — matching the reference's own HTTP-side syntax. The MCP
`remind_me_search` tool does not yet support this (a separate, still-open
gap); the extraction itself is a shared, tested function specifically so
whatever fixes that reuses it instead of writing a second parser.

Superseded memories are excluded unconditionally from paginated search, in
both its FTS and entity-scoped branches. The reference only excludes them on
the entity-scoped path — reproducing that would mean two search entry points
in this crate disagreeing about whether a stale, superseded chunk is a
result, which the #24/#41 fixes elsewhere exist specifically to prevent.

`GET /api/memories` and the paginated search route share this crate's
existing `LIST_LIMIT_MAX` (100) rather than the reference's 200 — one core
function (`list_memories`), one bound, across MCP and HTTP.

`/api/import` and `/api/export` share containment (`SE-02`) with the MCP
import/export tools rather than duplicating it: the HTTP handler resolves a
path only to decide file-vs-directory or read-vs-write, and the actual,
authoritative check runs inside `importer::import_chat`/`import_directory`
and `export::export_memories`, the same functions the MCP tools call.

## 2026-07-29 — Import a dbs archive (#52)

### Added
- **`remind_me_import_dbs`** — bulk-imports a
  [daily-backup-system](https://github.com/baileyrd/daily-backup-system)
  archive: the SQLite database `dbs` collects a person's Reddit, YouTube,
  Raindrop and GitHub-stars data into, under a uniform `items`/`sources`
  schema. Each live item becomes a memory.
- `import_paths::validate_import_database`, which applies the same
  containment-then-existence rule to a database path as to any other import
  source, minus the extension check — a `.sqlite3` is read with SQL, so its
  suffix carries no meaning.
- A `dbs` entry in the connector registry, listed for discovery with
  `file_import_kind: false` — it is not something you can pass as `kind` to
  `remind_me_import_chat`.
- `dbs_imports` finally has a writer. It arrived with the generated schema and
  had been unused since.

### Notes
**The point of this over the export route is structure.** `dbs export-notes`
plus the folder watcher (#55) already handles the *content* — what it cannot
carry is the shape: an item's source and tags arrive as prose in a note, and
prose is not a graph. Here they become first-class entities (`FT-04`) linked to
the memory, so "everything from raindrop" and "everything tagged rust" are
traversals rather than searches. An implementation of this that did not write
entities would have no reason to exist, so that is asserted directly rather
than left implied.

`item_kind` is deliberately **not** an entity. It becomes the memory's category
and lands in metadata. There is no established "kind" entity type in this graph
to reuse, and inventing one would put a second, incompatible taxonomy beside
the existing ones.

**The archive is opened read-only, and the test asserts that at the SQLite
layer** rather than trusting this module never to attempt a write. It is
someone's backup.

**Dedup is on `(dbs_source, external_id)` — `dbs`'s own item identity —
plus a content hash.** An item whose hash moved gets a *fresh* memory, with the
previous one marked `superseded_by` it: history accumulates rather than being
overwritten, mirroring the watcher's changed-file behaviour. Comparing hashes
rather than timestamps is the point — `dbs` does not always move a timestamp on
an edit, so an importer keying on `item_created_at` would miss it entirely.

The memory id is **derived**, not minted: `sha256("dbs:source:external_id:hash")`
truncated to 12 characters. Everything else in this crate mints `mem_<uuid>` so
that storing the same content twice gives two memories; here the opposite is
wanted. Two concurrent or retried imports of the same item version compute the
same id, so `INSERT OR IGNORE` collapses them. Without that, both would read
"not yet imported", both would insert under different ids, and `dbs_imports` —
one row per `(source, external_id)` — would track only whichever wrote last,
orphaning the other memory permanently.

A memory's `created_at` is the item's own creation time, not the import's.
Vitality decay reads that column, so importing a decade of archive must not
make all of it look like it happened today.

The whole page is one transaction. A half-applied import would leave
`dbs_imports` claiming items no memory backs, and the next rerun would skip
them — the archive would look imported when it was not.

## 2026-07-29 — Push ingestion over HTTP (#56)

### Added
- **`POST /ingest`** — an HTTP endpoint that turns a pushed payload into
  memories through the same importer a file goes through: same parsing, same
  dedup, same chunking. The folder watcher covers senders that can drop a file
  where this process sees it; a CI job or an automation on another machine
  usually cannot.
- **`remind_me_webhook_status`** — whether a secret is configured, whether it
  is listening, where, and how many pushes were ingested, skipped or refused.
- `importer::import_bytes`, the filesystem-free import entry point, and
  `importer::validate_kind_and_suffix`, which now decides the accepted formats
  in one place for file, directory and pushed imports alike.

### Notes
**It does not exist unless `REMIND_ME_WEBHOOK_SECRET` is set.** That is the
behaviour, not a deployment recommendation — an endpoint that writes arbitrary
content into memory with no authentication is worse than no endpoint — and
there is no configuration that asks for one: `WebhookConfig` cannot be
constructed with an empty secret. The bind address defaults to localhost for
the same reason.

Three properties are load-bearing rather than decorative:

- **The token comparison is constant-time.** A `==` returns faster on a wrong
  first byte than a wrong last one, which recovers a secret one byte at a time
  over enough requests.
- **The body is capped at 10 MiB and the header block at 8 KiB**, both checked
  before anything is buffered. A declared `Content-Length` is never trusted as
  an allocation size.
- **The listener stops before the database connections close** (`SE-07`).
  `WebhookServer` joins its thread in `Drop`, and `McpServer` declares the
  webhook field *before* the database — Rust drops fields in declaration order,
  so the ordering holds by construction rather than by remembering to call
  things in sequence. A test asserts it directly: once `stop()` returns, the
  database `Arc` has one holder left.

Authentication is checked **before** routing, so an unauthenticated caller
cannot map the endpoint by comparing a 404 against a 405.

A pushed `filename` names nothing on disk — it supplies the extension that
picks the parser and the display name stored in metadata. It is held to exactly
the same format rule a real file is, so the extension is not a way to reach a
parser the file importer will not reach.

**`source` stays `chat_import`/`document_import`, not `webhook`.** #56 asked
for the latter, and `webhook` does carry a 0.9 prior in the vitality source
table — but the reference stores pushed content under the file-import values
too, and `source` feeds dedup, the `normalize_batch` selection and that same
prior. Diverging would make identical content score differently depending on
which implementation happened to receive the push, on a database the two are
meant to share. The arrival channel is recorded as `metadata.ingest` instead,
where it costs nothing.

Connections are served one at a time. Every request takes the database lock to
import, so a thread per connection would not make any of them finish sooner —
it would only move the queue out of the kernel's accept backlog and into
unbounded threads inside this process. Reads and writes carry a 10-second
deadline so a stalled client releases the loop.

## 2026-07-29 — Bound the sync outbox (#59)

### Fixed
- **`sync_outbox` grew on every write and nothing drained it.** The outbox
  triggers arrived with the generated schema and fire correctly, but this crate
  has no sync engine, so every row leaked — each carrying a full JSON snapshot
  of the memory. Worse, `memories_outbox_au` fires on `UPDATE`, and since #41
  every search that returns results updates `memories` to record access, so the
  table grew on **reads** as well as writes.

### Notes
The fix applies the reference's own retention rule rather than a new one: rows
already marked sent are echo-suppressed and never pushed, so they go
immediately; the rest are kept for `REMIND_ME_OUTBOX_RETENTION_DAYS` (default
30) so an intermittently-reachable remote can still catch up, then dropped along
with their per-remote send markers.

Copying the policy matters because a database can be shared with `remind_me`,
which opens the same file and prunes on the same rule — so anything this deletes
is something the reference would have deleted anyway. A tighter rule would
silently drop changes the reference still intended to push.

The reference prunes on each sync cycle. This crate has no sync cycle, so it
prunes on open. That bounds a long-lived database but **not** a single process
that stays up past the retention window; whatever implements sync should call
`sync::prune_outbox` per cycle, which is the arrangement the reference already
has.

## 2026-07-29 — Access recording (#41)

### Fixed
- **Nothing recorded retrieval, so two thirds of the vitality model were
  inert.** `access_count` and `accessed_at` were read everywhere and written
  nowhere, so every memory was permanently frozen at its insert-time values.
  Concretely:
  - the `sqrt(access_count + 1)` frequency boost was always 1.0 — a memory
    retrieved a thousand times ranked exactly like one never retrieved;
  - bridge protection keys on ten accesses, so it could never fire. #24's test
    for it passed only because it set the column by hand;
  - dormancy aged a memory from when it was *written*. A memory in daily use
    decayed exactly as though abandoned on day one, and eventually dropped out
    of default search.

  That last one is the sharp edge: #24 made dormancy filtering real but left it
  measuring the wrong clock. This is the other half.

### Changed
- Search now increments `access_count`, stamps `accessed_at`, and refreshes the
  stored `vitality` and `status`. **`status` had no writer at all before this.**
- Frequently retrieved memories now survive dormancy filtering where they
  previously did not, so an active vault will return *more* by default than it
  did after #24.

### Notes
Only direct hits are recorded. #35's expansion sections are a discovery aid
surfaced by adjacency, not answers to the query, and recording them would
inflate the vitality of every neighbour on every expanded search. Recording also
runs after the expansions are built, so an expansion describes the store as the
caller found it.

`search_memories` stays a pure read; the write lives in `search_with_expansions`
alongside co-retrieval reinforcement. `remind_me_get` does not record an access
— matching the reference, where search is the only caller.

One `SELECT` and one prepared `UPDATE` reused across rows, rather than a round
trip per result.

## 2026-07-29 — Search expansions (#35)

### Added
- `expand_co_retrieval` on `MemorySearchInput` — it was missing entirely.
- All three expansions now do something. They are returned in their own
  sections, each capped at 5 items with 300-character snippets:
  - `expand_entities` → other memories mentioning the same entities, with the
    linking entity names;
  - `include_neighbors` → sibling chunks of the same source document, within one
    chunk position;
  - `expand_co_retrieval` → memories retrieved alongside these before, strongest
    association first.
- `Memory` gained `doc_id` and `chunk_index`, which the schema had but the model
  did not read.
- Co-retrieval is now recorded. Every search returning two or more results
  reinforces the association between each pair.

### Fixed
- **`expand_entities` and `include_neighbors` were inert.** Both were declared
  on `MemorySearchInput` and read nowhere, so setting either changed nothing.
- **`memory_associations` had no writer**, so the co-retrieval graph was empty
  by construction.

### Notes
Expansions sit **outside** the ranked results and never merge into them, so
they do not consume `limit` — their own caps and snippet length bound their
cost instead.

For co-retrieval the one-way flow is the point: search results → recorded
associations → surfaced as suggestions, never as a ranking input. Letting a
weight reach the ranking would build a loop where whatever came back together
once comes back together forever; keeping it out means no decay maths is needed
to counteract one. There is a test asserting a maxed-out association leaves
result order untouched.

Pairs are sorted before insert, so `(a,b)` and `(b,a)` are one row — the
question #12 deferred. Without that every weight would split across two rows and
read back at half strength. Weight accumulates as a count clamped at 50, and
only the first 10 results of a search participate in pairing, which bounds one
search to 45 writes.

**Searching now writes.** `search_with_expansions` records associations;
`search_memories` remains a pure read for callers that only want results.

`include_neighbors` returns nothing until importers land, since only an importer
writes `doc_id` — except `normalize_apply`, which inherits it.

## 2026-07-29 — Import normalization (#18)

### Added
- `remind_me_normalize_batch` — returns raw `document_import` / `chat_import`
  memories that have not been normalized yet, with 1000-character snippets and
  `total_unnormalized` so a caller can tell whether another round is worth it.
  Batch size 1–100.
- `remind_me_normalize_apply` — writes distillations back, 1–50 at a time. Each
  entry is `{memory_id, question, summary, resolution?, refs?, entities?}`.

### Notes
The write is **non-destructive**. A distillation becomes a *new* memory
(category `normalized`, source `normalization`) and the raw import is untouched,
staying searchable in its own right. The link is metadata-only, via
`normalized_from`, which is also how the backlog shrinks — there is no
"normalized" flag column, so a raw row drops out once anything points back at
it.

The new memory inherits the raw row's `tags`, `doc_id` and `chunk_index`, the
last two so neighbour-aware retrieval still associates it with the rest of the
document, and links any entities the entry names — a raw import is never
entity-linked automatically, so without that the distillation would be invisible
to `remind_me_entity` and `remind_me_entity_traverse`.

Distillations are given the same write-time vitality treatment as memories
written through `remind_me_add`, rather than being left at the column defaults
to rank unlike everything else.

The asymmetric bounds — 100 to read, 50 to write — are the reference's, not a
transcription slip.

**The batch is empty until importers land.** Nothing in this crate writes
`document_import` or `chat_import` memories yet, so on a store built only
through `remind_me_add` there is never anything to normalize. That is correct
behaviour and is pinned by a test.

## 2026-07-29 — Entity relation traversal (#16)

### Added
- `remind_me_entity_traverse` — walks the typed entity-relation graph outward
  from a starting entity, in **both directions**, so a traversal from "Bailey"
  surfaces relations Bailey is the subject of and relations naming Bailey as the
  object. Takes `name`, `hops` (1–3), an exact `relation` filter, and `cap`
  (1–100, default 20). The graph could be built before this and never queried.
- Start-node resolution by canonical name **or alias**, ignoring casing and
  spacing: a deterministic-id lookup first, then a scan that prefers a canonical
  name match over an alias match.

### Changed
- README claimed "1-hop relation linking". The reference allows three, and so
  does this.

### Notes
This is a different thing from search's `expand_entities`, which is 1-hop
co-mention — two memories happening to name the same entity. Traversal follows
typed subject/relation/object triples, which is what lets a chained question
("who introduced me to the person who recommended this") resolve at all.

Termination on cyclic graphs falls out of the breadth-first shape rather than
needing a guard: each hop queries only the entities newly discovered by the
previous one, so a cycle produces an empty next frontier and stops.

`hops` and `cap` are clamped rather than rejected — a caller that ignores the
schema gets a bounded walk instead of an error — and an unresolvable start node
is `found: false` with a message, since "no such entity" is an ordinary answer.

Nothing in this crate writes `entity_relations` yet; the tools that will
(`decompose`, the relation half of `annotate`) are still to come, so on a store
built only through `remind_me_add` every traversal returns no edges.

## 2026-07-29 — Entity ids now match remind_me's (#36)

### Fixed
- **Entity ids could never converge with `remind_me`'s.** An entity's id is a
  content hash precisely so that two machines recording the same entity land on
  the same row. Ours diverged from the reference on three counts at once — we
  prefixed `ent_`, kept all 64 hex characters instead of the first 12, and
  normalised the name by trimming only. The reference collapses internal
  whitespace too, so `"Bailey  Robertson"` and `"Bailey Robertson"` were two
  entities here and one there. An entity created in either system was invisible
  to the other.

### Changed
- **Existing entity ids are rewritten on open.** `entities.id` and every
  reference to it — `memory_entities.entity_id`, and both
  `entity_relations` endpoint columns — are repointed. Nothing cascades here
  (the reference declares no foreign key, so sync can deliver rows out of
  order), so the rewrite is explicit; a link left behind would dangle silently.
- Rows that now normalise to the same id are **merged** rather than colliding:
  aliases union, the earliest `created_at` wins, an already-set `kind` is kept,
  and duplicate `(memory_id, entity_id)` links collapse to one.

### Notes
Twelve hex characters is 48 bits of id space. That is narrower than what we had
and is inherited from the reference rather than chosen — widening it would put
us straight back to two populations of entities that never meet, which is the
whole thing this fixes.

`normalize_entity_name` and `entity_id` are now the single source for entity
identity, so no write path can normalise differently.

## 2026-07-29 — Dormancy filtering actually filters (#24)

### Fixed
- **`remind_me_search` filtered on the stored `vitality` column, which never
  decays.** `add_memory` computes that value once, with `access_count = 0` and
  zero elapsed days, and nothing rewrites it afterwards. So `include_dormant:
  false` — the default — filtered nothing, and `min_vitality` compared against a
  number unrelated to the memory's current standing. Both predicates now use
  vitality recomputed from real elapsed time, including the bridge rule that
  halves decay for memories accessed at least 10 times.

### Changed
- **Default search results are smaller.** Memories that have decayed below the
  0.05 floor no longer come back unless `include_dormant: true` is passed. That
  is the documented behaviour, but it is the first release in which it has any
  effect, so an existing vault will visibly return fewer rows.

### Notes
The filter runs inside the query, before `LIMIT`, so a page of results is not
truncated and then thinned — the under-filling shape the reference tracks as
`DI-03`. Expressing the ACT-R formula in SQL would have achieved that too, but
the bundled SQLite is compiled without `SQLITE_ENABLE_MATH_FUNCTIONS`, so `exp`
and `sqrt` do not exist. `calculate_vitality` is registered as a scalar SQL
function instead, which keeps the predicate in the query and leaves exactly one
implementation of the maths.

`accessed_at` is nullable — `remind_me` leaves it unset until a memory is first
retrieved — so it falls back to `created_at`. Without that a synced row would
compute a NULL vitality and vanish from every search.

## 2026-07-29 — Memory classification, and one owner for decay_rate (#17)

### Added
- `remind_me_reclassify` — applies `memory_type` classifications in batches of
  1–100, setting each memory's `decay_rate` to match its new type. Unknown ids
  are reported in `not_found` rather than failing the batch.
- `remind_me_reclassify_batch` — returns still-unclassified memories with
  500-character snippets, plus `total_unclassified` so a caller can tell whether
  another round is worth requesting.
- `memory_type` and the `unclassified` default are now actually used. The schema
  reset added the column; this is the code that reads and writes it.

### Fixed
- **`decay_rate` had two writers with different sources of truth.** #3 made
  `update_memory` recompute it from `category`; `reclassify` derives it from
  `memory_type`. With both, classifying a memory as `decision` (slow decay) and
  then editing its category to `action_item` (fast decay) silently overrode the
  classification. `update_memory` no longer touches `decay_rate` — matching the
  reference, whose update path does not mention the column at all.

### Notes
Issue #17 asked for `decay_rate` *and* vitality to be recomputed, and for the
recompute to share a helper with #3's category path. Both were wrong:
classification does not touch vitality or `base_weight` — it says what a memory
*is*, not how much it has been used — and there is no shared helper because
`category` was never the right source for decay.

## 2026-07-29 — Retrieval feedback (#14)

### Added
- `remind_me_feedback` — mark a memory helpful or unhelpful, in two modes that
  the reference selects by whether a `query` is supplied:
  - **without `query`** — a global judgement. `base_weight` scales by ±15%,
    clamped to 0.1..=3.0, and vitality is recomputed.
  - **with `query`** — contextual. The event is logged to `memory_feedback` with
    normalised query tokens, and `base_weight` is left alone.
- `vitality::tokenize_query`, the coarse lowercase/alphanumeric tokenisation the
  contextual mode clusters queries by.
- 14 tests, including the clamps at both ends, append-only logging, and delete
  cleanup.

### Notes
The two modes are the point, not an embellishment. A memory can be a poor answer
to one question and exactly right for another; demoting it globally on the
first's feedback would punish the second. Issue #14 said feedback should not
mutate vitality at all — that is true only of the contextual mode.

`access_count` is untouched in both modes: it feeds `sqrt(access_count + 1)`,
where a "negative access" has no meaning.

Cleanup on delete is `delete_memory`'s job, not the database's — `memory_feedback`
has no foreign key, because the reference omits it so sync can deliver rows out
of order.

## 2026-07-29 — Wiki search, and an FTS sanitizer both searches now use (#15)

### Added
- `remind_me_wiki_search` — BM25 full-text search over wiki page titles and
  content, with an FTS5 `snippet()` excerpt. `limit` clamps to 1..=50.
- `fts::sanitize_fts_query`, shared by wiki and memory search.

### Fixed
- **Memory search choked on ordinary punctuation.** `search_memories` passed the
  raw query straight to `MATCH`, where `?`, `'`, `,`, `.` and `-` are operator
  syntax — so `what's the plan, exactly?` was a SQLite *syntax error*, not a
  search returning nothing. Both searches now tokenise, quote each token (which
  also stops `and` / `or` / `near` being parsed as operators), and join with
  `OR`; BM25 still ranks by term importance.
- A query with no searchable tokens short-circuits to no results. `MATCH` on an
  empty expression is itself an error.

### Notes
This is a visible change to memory search: queries that previously errored now
return results. Nothing that worked before behaves differently — the sanitizer
is a no-op on a query that was already a bare word list.

## 2026-07-29 — Reset the schema to remind_me's current one (#29)

### Changed
- **The schema is now generated, not written.** `schema_tables.sql`,
  `schema_indexes.sql` and `schema_triggers.sql` are dumped verbatim from a
  `remind_me` database's `sqlite_master` and compiled in with `include_str!`.
  They are not hand-edited; they are regenerated.
- The hand-transcribed 19-step ladder is gone. This crate no longer replays
  `remind_me`'s version history — it creates the current schema and reconciles
  anything that differs, then stamps the version.

### Fixed
- Four tables diverged from the reference in columns *and* constraints:
  `wiki_pages` (missing `summary`/`mtime`, carrying target-only
  `topic`/`created_at` that were `NOT NULL` with no default — which would have
  made `remind_me`'s inserts fail outright), `entities` (missing `node_id`,
  carrying a `UNIQUE` the reference lacks), `memory_entities` (missing
  `created_at`, carrying `ON DELETE CASCADE` foreign keys the reference
  deliberately omits), and `entity_relations` (entirely different column names).
- Parity is now **exact and verified**: 21 tables, 29 indexes, 11 triggers, DDL
  identical after normalisation, checked against a database built by replaying
  `remind_me`'s own migrations.

### Removed
- `wiki_pages.topic`. `remind_me_wiki_write` takes `summary` instead, which is
  the column the reference actually has. `wiki_import` still parses `topic:`
  front matter and reports it, but no longer persists it.
- `memory_entities`' cascade. `delete_memory` now cleans up `memory_entities`,
  `memory_feedback` and `memory_associations` explicitly, matching the
  reference — which omits the foreign keys because sync can deliver a mention
  link before the memory it points at, and a cascade would reject that.

### Notes
A legacy database is reconciled rather than abandoned: tables whose DDL differs
are rebuilt carrying the intersection of old and new columns,
`last_accessed_at` is renamed (not replaced) so access times survive, and
`memory_tags` and both FTS indexes are backfilled for rows that predate the
triggers maintaining them.

The parity test now compares **every** table, index and trigger by normalised
DDL. The previous one compared table names and `memories` columns, which is
exactly the shape of the gap it failed to catch.

## 2026-07-29 — Tag filtering uses the normalized index (#10)

### Changed
- `list_memories` filters tags against `memory_tags` rather than scanning
  `json_each(memories.tags)` per row. `idx_memory_tags_tag` now serves the
  lookup instead of parsing JSON for every candidate.

### Notes
Behaviour-preserving by construction: every existing ALL-of tag test passes
untouched. Correctness now rests on the `memories_tags_ai` / `_au` / `_ad`
triggers keeping the index in step with the JSON column, so there is a new test
covering the case where they could drift — editing a memory's tags and checking
the removed tag stops matching while the added one starts.

## 2026-07-29 — Real migration ladder; schema now matches the reference (#2)

### Fixed
- **The `user_version` stamp is no longer a lie.** The schema previously created
  7 tables and then stamped 19. `remind_me` reads that number on open and skips
  migrating anything already at 19, so a database written here was permanently
  missing 14 tables — the stamp defeated the interoperability it exists for.
  Version is now written step by step, as each migration completes.
- **Databases already carrying the false stamp are detected and repaired.** They
  cannot be identified by version alone, so the schema itself is inspected; if
  the stamp does not match reality the ladder is replayed from zero. Every step
  is idempotent, so replaying only fills gaps.

### Added
- 19 ordered migrations mirroring the reference's, producing **exact parity**:
  all 21 tables, all 26 `memories` columns *in the reference's order*, and all
  11 triggers.
- 9 columns the schema lacked: `node_id`, `client`, `base_weight`, `status`,
  `memory_type`, `source_capture_id`, `doc_id`, `chunk_index`, and `accessed_at`.
- `memory_tags` with its three sync triggers, plus a backfill from the existing
  JSON `tags` column.
- The `sync_outbox` triggers. This crate has no sync layer, but `remind_me` reads
  that table to decide what to propagate and will not re-add the triggers to a
  database already stamped 19 — without them, records written here would look
  migrated while silently never syncing.
- 10 tests, including reference-parity assertions and a repair test that builds
  the old 7-table schema, stamps it 19, and checks it heals.

### Changed
- **`memories.last_accessed_at` is now `accessed_at`**, matching the reference.
  Existing databases are *renamed*, not given a second column — a rename keeps
  the values, where adding one would silently reset every memory's access time.
- **`base_weight` is a real column.** `effective_vitality` reads it directly
  instead of treating stored `vitality` as a stand-in, which retires the hazard
  documented in #6: that substitution was exact only while nothing wrote to
  `vitality` after insert, and would have double-counted the frequency boost the
  moment access tracking landed.
- `search_memories` now derives its `SELECT` list from `MEMORY_COLUMNS` rather
  than spelling it out, after the hand-written list silently omitted
  `base_weight`.

### Notes
`memories_vec` is not created. The reference makes it only when the `sqlite-vec`
extension loads, so it is not part of the base schema — the earlier gap analysis
listing it as a plain missing table was wrong.

`status` and `memory_type` exist as columns but nothing reads them yet; the
decay priors here still key off `category`. Wiring them is #17's business.

## 2026-07-29 — Database backup (#8)

### Added
- `remind_me_backup` — a WAL-safe online backup written to `backups/` beside the
  database file, with the oldest pruned beyond a retention count of 10.
- Uses SQLite's online backup API via `rusqlite::backup`, not a file copy. The
  database runs in WAL mode, so copying the `.db` alone would miss anything
  still in the `-wal` and could capture a torn page mid-write.
- 10 tests, including a point-in-time snapshot check, retention pruning the
  oldest, and successive backups not colliding on filename.

### Notes
- The tool takes **no parameters**. The issue called for confining a
  caller-supplied destination path; the reference has no such input, so there is
  nothing to confine — the arbitrary-write concern does not arise. The internal
  `label` is still slugged to filename-safe characters, with a test, so that
  stays true if a label is ever plumbed through.
- Backing up an in-memory database is refused with an explanation rather than a
  raw SQLite error, since there is no on-disk location to write beside.
- `rusqlite` gains its `backup` feature. Not a new dependency — a feature flag
  on one already in the workspace.

## 2026-07-29 — Entity annotation, and three entity-layer bugs (#7)

### Added
- `remind_me_annotate` — applies subject/predicate/object triples and entity
  mentions to existing memories, in batches of 1–100. Only the SPO fields
  supplied are written; omitted ones keep their value.
- Per-item error handling rather than all-or-nothing, matching the reference:
  one unknown `memory_id` is reported in `errors` and the rest of the batch
  still applies. An extraction pass carrying one stale id should not lose 99
  good annotations.
- `entity::apply_entity_mentions`, shared by annotate and `add_memory`.

### Fixed
- **`add_memory` silently discarded its `entities` field.** `MemoryAddInput` has
  always accepted entity mentions; they were parsed and dropped, so callers
  supplying them got a no-op with no error. They are now applied through the
  same path as annotate.
- **`upsert_entity` never merged aliases.** Its `ON CONFLICT(name) DO UPDATE`
  clause updated `kind` and `updated_at` but not `aliases`, so aliases could
  only ever be set on first insert. They now union-merge — existing first, new
  appended, de-duplicated.
- **`upsert_entity` crashed on a casing variant.** It looked up by the
  case-sensitive `name` column while deriving `id` from the case-folded name, so
  `"tasmania"` after `"Tasmania"` missed the lookup, attempted an insert, and
  hit the `entities.id` unique constraint. Lookups now key on the derived id,
  which is what carries the identity. `get_entity_by_name` resolves the same
  way and is now case- and whitespace-insensitive.
- `kind` precedence now matches the reference: an existing kind is never
  overwritten by a later mention, and a missing one is filled in. Previously
  `COALESCE(excluded.kind, ...)` let a later guess clobber a deliberate earlier
  value.

### Notes
The `tools/list` JSON literal outgrew `serde_json::json!`'s macro recursion
limit. The annotate schema is built in its own function and interpolated, which
costs no expansion depth; further deeply-nested schemas should do the same.

## 2026-07-29 — Vault vitality report (#6)

### Added
- `remind_me_vitality_report` — active/dormant counts, average vitality, a
  vault health percentage, distribution buckets, and a per-category breakdown.
  Defaults to JSON, unlike most tools, matching the reference.
- `vitality::effective_vitality` — a memory's vitality *now*, with real
  elapsed-days decay applied. The stored `vitality` column is a write-time
  snapshot and never decays on its own.
- `vitality::is_dormant`, and the `DI-04` **open-ended top bucket**: an accessed
  memory scores above 1.0 (one access gives `sqrt(2) ≈ 1.41`), so a closed top
  bucket would drop rows and the counts would not sum to the total. There is a
  test asserting that sum.
- 14 tests, including bridge protection, the floor boundary, and decay actually
  moving a year-old memory into dormancy.

### Notes
**`base_weight` has no column in this crate**, where the reference has one.
`effective_vitality` therefore reads the stored `vitality` as the base weight.
That is exact today because nothing ever updates `vitality`, `access_count`, or
`last_accessed_at` after insert — there is no access tracking — so the column
still holds precisely the seeded value.

Whoever adds access tracking must add a real `base_weight` column at the same
time. Once `vitality` is rewritten to include the frequency boost, feeding it
back in would apply that boost twice. The invariant is documented on the
function.

## 2026-07-29 — Deeper remind_me_stats, one shared implementation (#5)

### Added
- `remind_me_stats` now reports per-category and per-source counts, the import
  ledger total, the five most recent memories with 80-character previews, and
  the database path and size — matching the reference's payload field for field.
  `total_memories` keeps its meaning, so existing consumers are unaffected.

### Fixed
- **Statistics were computed in four places**, not the three the issue listed:
  the MCP tool, the `memory://stats` MCP resource, the HTTP `GET /stats` route,
  and the CLI `stats` subcommand. All four now call one `stats::collect` and
  cannot drift.
- All four swallowed database errors with `.unwrap_or(0)`, reporting an empty
  store when the database was unreadable. Errors now propagate.

### Notes
- Database size comes from SQLite's own page accounting rather than a
  filesystem `stat`, so it is correct for an in-memory database — where the
  reference has no file to measure and reports 0.
- No vitality distribution here. The issue called for it, but the reference
  keeps vitality reporting in `remind_me_vitality_report` (#6); `memory_stats`
  has none. Putting buckets here would have invented a divergence.
- `categories` and `sources` serialize alphabetically where the reference emits
  them count-descending. JSON objects are unordered by specification, and
  matching the reference's order would have required a new dependency for
  insertion-ordered maps, so consumers that care should sort by value.

## 2026-07-29 — Wiki list and delete (#4)

### Added
- `remind_me_wiki_list` — every page, most recently updated first. The core
  `list_wiki_pages` already existed; it had simply never been exposed as a tool.
- `remind_me_wiki_delete` — deletes by **title or slug**. Both work because the
  input is run through the existing `wiki_import::slugify`, which is idempotent
  on a string that is already a slug: `"VLAN Setup!"` and `"vlan-setup"` both
  resolve to `vlan-setup`. This is how the reference accepts either form.
- Reserved system pages (`index`, `log`, `schema`) are refused rather than
  deleted, matching `wiki.RESERVED_SLUGS`. None of them exist yet — this crate
  has no on-disk wiki — so the guard is there to keep behavior stable once
  `wiki_load` / `wiki_compile` start generating them.
- 12 tests, including casing and punctuation drift in titles, delete
  idempotence, and reserved pages addressed by title rather than slug.

### Notes
`get_wiki_page` and `list_wiki_pages` each carried their own copy of the
row-to-struct mapping; both now share one helper alongside the new delete.

## 2026-07-29 — Complete memory CRUD (#3)

### Added
- `remind_me_list` — filter by category, source, and tags (ALL-of), newest
  first, with `limit` clamped to 1..=100 and a `total` that counts every match
  rather than just the returned page.
- `remind_me_update` — partial update of content, category, tags, and metadata.
- `remind_me_delete` — removes a memory by id.
- 17 tests covering pagination tiling, ALL-of tag matching, FTS consistency
  across update and delete, entity-link cascade, and JSON-RPC round trips.

### Notes
Two behaviors differ from what issue #3 originally specified, after reading the
reference more closely:

- **Delete is a hard delete, not a soft delete.** `remind_me` tombstones via
  `deleted_at` only when sync is configured, so the deletion can propagate to
  other nodes; with sync off its path is a plain `DELETE`. This crate has no
  sync layer, so a hard delete is the reference-matching behavior. The
  `deleted_at` column and its read filters remain for when sync lands.
- **Update does not recompute vitality.** The reference seeds `base_weight` from
  `source` alone — it is not category-derived — and its update leaves the value
  alone. `decay_rate` *is* recomputed here on a category change, because in this
  crate it is a pure function of category and would otherwise go stale.

Tag filtering runs over `json_each(memories.tags)` rather than a normalized tag
table, keeping the predicate in SQL so `COUNT`/`LIMIT`/`OFFSET` stay correct.
It becomes a plain join once `memory_tags` lands (#10), with no caller changes.

## 2026-07-29 — Wave 0: buildable workspace and CI

### Fixed
- **The workspace now builds.** Every crate declared `rusty_*` dependencies
  pointing at `../Rusty_Mill/...` paths that do not exist, so `cargo check`
  failed at manifest load before compiling anything. No source file referenced
  any of those crates, so the declarations were removed rather than repointed.
  Re-adopting a Rusty Mill crate should add it as a git dependency at the point
  it gains a real call site.
- `cargo clippy -- -D warnings` is clean: replaced two hand-written `Default`
  impls in `models.rs` with `#[derive(Default)]` + `#[default]`, and one
  `map_or(false, ...)` in the CLI with `is_some_and`.
- `cargo fmt --all --check` is clean; the workspace had never been formatted.

### Added
- CI workflow (`.github/workflows/ci.yml`) running fmt, build, test, and
  clippy on pushes and pull requests against `main`.
- `.gitignore` covering `target/`, local SQLite databases, and editor files.
- `gap-analysis.md` — parity assessment against `remind_me` v1.19.0.

### Removed
- Untracked 6,260 build artifacts under `target/` and the scratch
  `remind_me.db` that had been committed to the repository. Both remain on
  disk; they are now ignored rather than versioned.
