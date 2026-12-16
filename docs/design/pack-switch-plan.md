# Switch every pack to generated DECISIONS.md and QUESTIONS.md

Status: approved by Nano 2026-12-07 (D248), card #1712. §4.2 settled as
option (a): answered legacy questions are frozen, not folded. Builds on
[global-decision-log.md](global-decision-log.md) (D205, D207 to D210) and the
remind-me pilot (D179, D182, D183).

## Goal

Every DECISIONS.md and QUESTIONS.md (or OPEN_QUESTIONS.md) a pack keeps is
written by `rusty-remind-me export` from the log and never by hand (Nano,
voice, 2026-12-07, as quoted in card #1712's why; no remind-me locator found
yet; D36). A pack switches only after the log holds everything
its files hold (fold first, D210), and a check catches a hand edit.

## 0. Preconditions (acceptance 6)

| Check | State, 2026-12-07 | Evidence |
|---|---|---|
| #477 merged | Yes, 2026-12-04 US time (2026-12-05 00:54Z) | merge `c428e46` on `main` |
| #477 live on remindme | Yes, since the 2026-12-05 deploy of `55208f4c4`; live binary now `8939a2e75` | both contain `c428e46` (`git merge-base --is-ancestor`) |
| Global numbers used yet | None found: no `memory_type: question` row exists; no D1001+ seen | connector search, 2026-12-07 |
| Ceiling: no legacy D or Q has reached 1001, repo side | Holds. Highest legacy D620 (rusty_term), Q126 (rusty_term, mux) | grep of every file in §1. Two false hits: `#D9773A` is a colour in gui-design, D4294967295 is an overflow example in this pack |
| Ceiling, store side | **Not yet run**, though D205 (1) wanted it before cutover and #477 is already deployed. Harmless so far (a legacy n ≥ 1001 only makes a number ambiguous, it can't be reissued), but run it now. No CLI verb does it | host prompt step 1 (§7) |
| Projects registered | **No for rusty-remind-me** (Q68), so `next` is refused there today (D205 (5)); other packs unchecked | every pack registers before it takes global numbers (§3) |
| Backup and restore | Holds: restore drill passed 2026-11-26, runbook `docs/backup-restore.md` (#434) | D36 precondition |

## 1. Inventory

Repos this session can read: `rusty_mill` and `rusty-remind-me`. The board also
serves 18 other repos (apprentice_ai, portfolio-intelligence, let_em_loose,
...). They are not inventoried here; Apprentice AI at least keeps an
OPEN_QUESTIONS.md. Each is inventoried when its pack is scheduled (§3, wave 5).

| # | File | Project | Shape | Rows | Numbering |
|---|---|---|---|---|---|
| 1 | rusty-remind-me `docs/handoff/DECISIONS.md` | rusty-remind-me | generated 2026-12-02, **stale**: ends at D210 while the store holds D242, and lacks the global header line, so `--check` fails today (Q47, Q68) | 208 | D1 to D210 |
| 2 | rusty-remind-me `docs/handoff/OPEN_QUESTIONS.md` | rusty-remind-me | checklist | 67 | Q1 to Q68 |
| 3 | rusty_mill `docs/projects/wheelhouse/DECISIONS.md` | wheelhouse | slug-keyed table | 14 | slugs (`name`, `tab-seam`) |
| 4 | rusty_mill `docs/projects/wheelhouse/QUESTIONS.md` | wheelhouse | prose, all answered | 7 + Q-MB1..4 | Q1 to Q7, Q-MB1 to Q-MB4 |
| 5 | rusty_mill `docs/projects/rusty_fuse/handoff/DECISIONS.md` | rusty_fuse | expert table | 23 | D1 to D23 |
| 6 | rusty_mill `docs/projects/rusty_fuse/handoff/OPEN_QUESTIONS.md` | rusty_fuse | checklist | 14 | Q1 to Q14 |
| 7 | rusty_mill `docs/projects/ai-env-manager/handoff/DECISIONS.md` | ai_env_manager | expert table | 48 | D1 to D48 |
| 8 | rusty_mill `docs/projects/ai-env-manager/handoff/OPEN_QUESTIONS.md` | ai_env_manager | checklist | 16 | Q1 to Q16 |
| 9 | rusty_mill `docs/projects/millwright/DECISIONS.md` | millwright | slug-keyed table, `[stated]` only | ~40 | slugs |
| 10 | rusty_mill `docs/projects/millwright/QUESTIONS.md` | millwright | prose by system | ~30 | letter codes (E2, X1, L9) |
| 11 | rusty_mill `docs/projects/millwright/handoff/DECISIONS.md` | millwright | expert table, `[default]` only | 11 | D1 to D11 |
| 12 | rusty_mill `docs/projects/millwright/handoff/OPEN_QUESTIONS.md` | millwright | checklist | 13 | Q1 to Q14 |
| 13 | rusty_mill `docs/projects/rusty_term/handoff/DECISIONS.md` | rusty_term | expert table, sectioned | 421 | D1 to D620 |
| 14 | rusty_mill `docs/projects/rusty_term/handoff/OPEN_QUESTIONS.md` | rusty_term | checklist | 93 | Q1 to Q126 |
| 15 | rusty_mill `docs/projects/term/gui-design/DECISIONS.md` | rusty_term (refs `gui-design D<n>`, D69) | expert table | 120 | D1 to D96, D93 twice |
| 16 | rusty_mill `docs/projects/term/gui-design/OPEN_QUESTIONS.md` | rusty_term | checklist | 32 | Q1 to Q96 |
| 17 | rusty_mill `docs/projects/let-em-loose/DECISIONS.md` | let-em-loose | **narrative**, 3,880 lines, one section per decision | ~380 | D1 to D386 (LEL stamp) |
| 18 | rusty_mill `docs/projects/let-em-loose/QUESTIONS.md` | let-em-loose | pre-answered Q&A for v0 | ~31 | Q1 to Q31 |
| 19 | rusty_mill `docs/projects/let-em-loose/handoff/DECISIONS.md` | let-em-loose | pointer to #17 | 0 | — |
| 20 | rusty_mill `docs/projects/let-em-loose/handoff/OPEN_QUESTIONS.md` | let-em-loose | checklist | 76 | Q1 to Q93 |
| 21 | rusty_mill `docs/projects/mux/DECISIONS.md` | rusty_mux | dated rows, no ids, agent-written Owner | ~140 | none |
| 22 | rusty_mill `docs/research/MUX-ADOPT-DECISIONS.md` | rusty_mux | research note | — | — |

Not packs, left alone: `changes/*-decisions.md` fragments, ADRs, Nexus
`PHASE5_DECISIONS.md`, `docs/parity-loop-decisions.md`.

## 2. Per-pack fold report

"Fold" means: put into the log what the files hold and the log lacks, so the
generated file loses nothing. The file side is counted above. The store side
(new, unchanged, fill, changed per pack) needs `decisions import` dry runs
against the live store (§7 step 2); the #1564 counts were planned against an
empty store. What each pack needs beyond that dry run:

| Pack | Decisions fold | Questions fold | Blockers |
|---|---|---|---|
| rusty-remind-me | regenerate (stale, see #1) | open Qs added as `question` rows keeping their legacy ref (§4.2) | register `rusty-remind-me` (Q68) |
| wheelhouse | its rows are in the log as `memory_type: decision` with **no `decision_ref`**; `decisions import` would match none and add duplicates. Fold = set each row's legacy slug ref with `remind_me_update` (legacy refs are allowed on update, D207; pass the whole stored metadata plus the ref, since update replaces it), then import matches by slug and fills `source`. Content must match word for word or the row is `changed`. The ref writes go in the report Nano approves (D30) | all 7 + 4 answered; history only (§4.2) | register `wheelhouse` |
| rusty_fuse | import dry run | open Qs | none |
| ai_env_manager | import dry run | open Qs | spelling `ai-env-manager` vs `ai_env_manager` needs D83 `--fold` first (D210) |
| millwright | top-level slug table and handoff D-table both import under `millwright`; they don't collide (slugs vs D-numbers) | letter-coded Qs: keep the code as the legacy `question_ref` (`E2`) or fold as prose; expert's call | Millwright expert owns its packs |
| rusty_term | import dry run of #13, and of #15 with `--ref-prefix gui-design` (D69; the 2026-12-07 run left the flag out, so its 113 `changed` rows are compared with the wrong D-numbers) | open Qs of #14 and #16 | one `--project rusty_term` export renders **both** logs in one table (§4.4) |
| let-em-loose | each section's full text must fit one decision row; headings, cross-links and grouping are lost | #18 is a reference doc, not a queue | spelling `let-em-loose` vs `let_em_loose` (D210 fold); the LEL stamp retires on switch; LEL expert decides the narrative |
| rusty_mux | no ids, mostly agent-written | none | recommend freeze, not generate (§3) |

### Host run, 2026-12-07 (read-only)

No exported number reached 1001 (highest D376, rusty_term). Only `let-em-loose`
is registered; its alias `let_em_loose` does not resolve on lookup and holds one
decision. Dry runs, new/unchanged/fill/changed/conflicts: remind-me 0/208/0/0/0;
wheelhouse 14/0/0/0/0 (the rows exist without refs, as §2 expects); rusty_fuse
0/0/16/0/0; aem 1/0/40/7/0; millwright 13/0/30/2/16; millwright handoff
0/0/11/0/0; rusty_term 68/1/173/175/8; gui-design 5/0/0/113/2 (no prefix); lel
131/141/0/71/0. Reports: `/mnt/project-files/remind-me/1712-fold/`.

## 3. Switch order

D179 said other packs follow the remind-me pilot "after one cycle"; that cycle
has run (DECISIONS.md generated since 2026-12-02). The order below is a
Millwright sequencing question (global-decision-log §4). The Millwright
expert answered that it fits PRIORITIES.md: all of it is work under #1712, a
High project, and it adds no cards to other projects. Whether Let Em Loose may
switch under its design freeze, and whether mux is frozen, are each pack's own
call (let-em-loose-expert, rusty-term-expert), asked when its step comes.

1. **Pilot (acceptance 2):** rusty-remind-me OPEN_QUESTIONS.md (first
   `questions` file) and Wheelhouse's two files (first rusty_mill pack, newest
   files, 12 decisions, nothing open). Smallest end-to-end run of both
   templates in both repos.
2. **Small expert packs:** rusty_fuse, ai_env_manager (after its D83 fold),
   then millwright handoff. ai_env_manager is Normal in Millwright's
   PRIORITIES.md; the board's project status still says paused, which is
   drift for the board to fix.
3. **Millwright top level** (#9, #10), with the Millwright expert. The
   generated file carries only Nano-attributed rows with their source
   locator; defaults stay in the handoff log; the expert's write procedure
   changes in the same PR. Letter-coded questions keep the code as a legacy
   `question_ref` (`E2`), always cited qualified (`millwright E2`) because
   some match milestone codes.
4. **rusty_term** (#13 to #16), after §4.4 is answered.
5. **Let Em Loose** (#17, #18, #20), largest and narrative; the LEL stamp
   retires here. Other repos' packs are inventoried and slotted here.
6. **mux** (#21): frozen, not generated. Its rows are agent-written and
   already re-recorded in the rusty_term pack where Nano's words exist. A
   one-line header marks it frozen; new mux decisions go to rusty_term's log.

One pack PR in flight at a time in rusty_mill (Millwright
`one-change-per-system`); a pack switches only when its fold apply has run and its
dry run shows no `new` and no `changed` rows.

## 4. Shape

### 4.1 Generated files

- The export already writes a byte-stable file whose header names the command
  and says "do not hand-edit" (D178, D182; date = newest row's update day, so
  re-running gives the same bytes). Acceptance 3 is met by the existing code.
- A pack keeps its file names (`OPEN_QUESTIONS.md` or `QUESTIONS.md`) so links
  don't break. Preamble text (how rows are written) moves to the pack's
  README or SPEC, as D182 (4) did here.
- A decision is readable in the PR that adds it: the expert writes the row
  with `next`, regenerates the file and commits the diff, which shows the
  global number (acceptance 5). Instructions for that are the rusty_mill
  agent-instructions card, not this one.

### 4.2 Questions

- Open legacy questions are added as `memory_type: question` rows that keep
  their legacy `question_ref` (below 1001, so the guard allows it), with
  `blocking`, `options`, `interim`, `recommend`. New questions take `next`.
  Legacy question refs get no taken-check, so the fold searches before each
  add and a rerun adds nothing.
- A letter-coded ref (`E2`, `Q-MB1`) does not parse as `Q<n>`, so no
  decision's `answers` can close it. Such a question, when answered, is
  resolved `abandoned` with a pointer to the deciding row, or folded only
  while open and answered with a global decision that names it in content.
- Before a questions file switches, `scripts/check_question_fold.py OLD NEW DECISIONS`
  compares the hand-written file with the export: every open ref must be
  listed with the same y/n flag, a conditional blocking note (`n for X; y
  before Y`) must survive word for word, and a ref the export shows closed
  is reported for a person to confirm (`--allow-closed REF`): a known
  decision id is not proof that it answers the question. The question row carries it at the start of its content
  (`Blocking: n for X; y before Y.`), since `metadata.blocking` is only y or n.
  The rusty-remind-me pilot found four lost conditions (Q41, Q46, Q52, Q63)
  and two rows added on `main` after the fold (Q71, Q72).
- Answered legacy questions are not folded: their answer is already a
  decision. The hand-written list of answered questions moves, unedited, to
  `QUESTIONS-legacy.md` beside the generated file, with a "frozen" header.
  The alternative (fold every answered question and set `answers` on each
  legacy decision) is hundreds of writes for history nobody queries; it is
  the decision below.

### 4.3 Check for CI (acceptance 4)

`export --check` compares a file with the log, but it needs the daemon, and
CI runners can't reach the remindme host. So two checks:

- **Drift (file differs from the log):** a host timer, like
  `remind-me-dialogs-check`, runs `export --check` for every row of
  `docs/handoff/packs.tsv` (repo, path, project, template) against fresh
  clones and logs `stale: PATH` (`scripts/check_export_drift.sh`). The pack's
  expert regenerates in a PR.
- **Hand edit (in CI, store-free):** a markdown export ends with a seal
  line, `<!-- remind-me sha256:<hex>; verify: sed '$d' FILE | sha256sum -->`,
  the SHA-256 of every byte before it. CI in each repo recomputes it with that
  one-liner for every file in the map, so it needs no remind-me binary;
  `rusty-remind-me export --verify PATH` does the same store-free. The seal
  goes last, not in the header, so the title line and `decisions import`
  parsing are unchanged. D249 [default] (D182 (1): no tool, argument or
  template rename, so not a D3 ask).

`packs.tsv` is the project-to-path map D178 (3) deferred to the cut-over.
A shell loop over it is enough; no `--all` flag.

### 4.4 rusty_term's two logs

D69 put gui-design rows under `rusty_term` with refs `gui-design D<n>`. A
`--project rusty_term` export renders both in one table. Options, for the
rusty-term expert: (a) one generated `rusty_term/handoff/DECISIONS.md`, and
gui-design's file becomes a pointer; (b) the export gains a `--ref-prefix`
filter so each file keeps its rows (small API change, D3). Recommend (a).

## 5. Rollback

- Per pack, a switch is one PR: revert it and the hand-written file is back.
- Fold applies are additive (adds, and fills of missing metadata keys, D183).
  Each runs after an `admin backup`; undo is the backup restore or a delete
  of the listed added ids. Nano runs every apply (D30).
- If the log itself must be paused, `REMIND_ME_GLOBAL_REFS=paused` stops
  `next` (D205 (8)); generated files stay valid snapshots.

## 6. Out of scope

Board card references (mill_board card), agent instructions (rusty_mill
card), legacy renumbering or backfill, cross-project supersession, Q48 (`next`
on update) and Q49 (high-water mark).

## 7. Host prompt (read-only, before any switch)

0. Read only through the running store. `export` without `--check` opens the
   store itself (`Store::open`): it connects to the daemon, or starts one,
   or falls back to opening the database locally with its write-capable
   housekeeping. So read through the running server instead (MCP
   `remind_me_export_memories` with `template` and `project`, inline
   content). Use the CLI only after `systemctl is-active remind-me-store`
   says active, and stop if its output says it opened the store itself.
   `decisions import` without `--apply` already reads through a running
   daemon and fails closed without one.
1. Ceiling: for each project in §1, `export --template decisions_jsonl
   --project <p>` (after step 0) and report the highest `number`; any ≥ 1001 that is not a
   `next` issue stops the switch. jsonl leaves out deleted, sensitive and
   quarantined rows and other types, so this is narrower than D208 (1)'s
   scan; good enough to find a legacy n ≥ 1001, which can only cause
   ambiguity, not reuse.
2. Registry: list which §1 projects are registered (`remind_me_project`).
3. Fold dry runs: `decisions import <file> --project <p> --json` for #5, #7,
   #9, #11, #13, #15, #17; save the reports under
   `/mnt/project-files/remind-me/1712-fold/`.

## Decision for Nano

1. Approve this plan: the order in §3 (pilot = remind-me questions file plus
   Wheelhouse), fold-before-switch per pack with Nano running each apply, the
   two checks in §4.3, rollback in §5. Each pack's own expert still agrees to
   its switch when its step comes.
2. Answered legacy questions (§4.2): (a) fold only open ones, freeze answered
   history in `QUESTIONS-legacy.md` (recommended); (b) fold every question and
   set `answers` on each legacy decision (hundreds of writes, D3/D30); (c) as
   (a) but no legacy file, history stays in git.

Answered 2026-12-07T14:31Z: Nano chose "Approve; freeze answered Qs"
(recorded as D248).
