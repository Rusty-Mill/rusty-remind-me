# ADRs as views of remind-me decisions

Cards #1880 (fields and `adr` template), #1881 (import), #1882 (packs.tsv rows).
Status: built through the dry run on Nano's "go" (2026-12-19); the store import and live drift activation still wait for his separate go. Nano, 2026-12-18:
rusty-remind-me is the first repo (43 ADRs in `docs/adr`); AAMS follows.

## What the 43 files look like (measured, not assumed)

- Every file has `# ADR-NNNN: title`, `Status:` and `Date:` lines, then `## Context`,
  `## Decision`, and (41 of 43) `## Consequences`.
- 41 of 43 carry other sections: `Alternatives considered` (19), `Related` (5),
  `Progress`, `Amendment`, `Addendum`, `Not done` and one-off headings. ADR-0023 alone
  is 75 KB.
- 25 files carry preamble lines between the header and `## Context` (`Design:`,
  `Amends`, `Supersedes` links).
- `Status:` is free text with links and D-numbers. "Superseded" appears in prose
  ("superseded by ADR-0038 for ..."), often partial; only 0012, 0015 and 0002/0007/0008
  name a successor.

So `adr_ref`, `context`, `consequences` alone cannot round-trip the files. A faithful
view needs every byte of the body to live in the record.

## Fields (metadata JSON; no schema change, per ADR-0031's rule)

One ADR is one decision row (`memory_type: decision`, project = the repo's project).

| field | holds |
|---|---|
| `adr` | `true`; selects the row for the template |
| `adr_ref` | `ADR-0041`, unique per project; sets the file name |
| `title` | the heading text after `# ADR-NNNN: ` (existing field), verbatim |
| `adr_header` | every line between the heading and the first `##`, verbatim (`Status:` can wrap over lines, so it is not split); the index reads the `Status:` line from it |
| `adr_sections` | **every** `##` section in file order, `[{heading, body}]`, verbatim; this is what the file is rendered from |
| `content`, `context`, `consequences` | search copies of the Decision, Context and Consequences bodies, written from `adr_sections` at import and on edit; never rendered |
| `adr_repo`, `adr_path` | target repo and path, e.g. `docs/adr/0041-global-...md`; the slug is frozen at import (it cannot rebuild the title) |

Layout is lossless by construction: position and presence of each section live in
`adr_sections`, so ADR-0001 (Alternatives before Consequences), ADR-0010 (Investigation
before Decision) and ADR-0037/0039 (no Consequences section, versus an empty one) render
as they are. Rendering is title, status, date, preamble, then the sections in stored
order. The export template adds no section of its own. Supersession: the successor link is
the row's existing `superseded_by`; `adr_status` still shows partial supersession in prose.
The index lists status from `adr_status`, plus the successor when `superseded_by` is set.

## Template `adr` (#1880)

- `Template::Adr` in `decisions_log.rs`; `export --template adr --project P --out docs/adr
  [--check]`. `--out` is a directory; one file per row plus `README.md` index.
- Each file ends with the existing `export_seal` line, so `export --verify` works per file.
- `--check` is stale when a file is hand-edited, missing, or extra (a sealed `NNNN-*.md`
  with no row). One stale line per path; non-ADR files in the directory are ignored.
- Output is sorted by number; no clock, so byte-stable.
- Open point: `--check` today compares one file; the directory form is new code in
  `remind_me_cli` and the drift script (below).

## Import (#1881): dry run first, no write without Nano's go

A read-only `adr import --dry-run DIR` reports, per file: parsed fields, the row it would
create, and any file that does not round-trip (render the parsed record, diff against the
file; expected diff is the seal and nothing else). Matching rules:

1. A row with `adr_ref` equal to the file's ADR number is a match (re-run safe).
2. Otherwise create. No fuzzy match to existing D-rows: ADRs cite D-numbers (D205,
   D1007) which are the decisions behind them. The import records them as references on
   the ADR row, not as duplicates.
3. Numbers D-assigned by the server are untouched; ADRs have their own `adr_ref`.

Order: rusty-remind-me, regenerate, diff, Nano reviews, then AAMS. Dry run needs no
store write; the real run is one-way data, so it waits for Nano's explicit go and a store backup.

## Drift (#1882)

`packs.tsv` columns are `repo path project template filter`. An `adr` row names the
directory: `rusty-remind-me	docs/adr	rusty-remind-me	adr`.
- `check_export_drift.sh`: `row_problem` accepts `adr`, requires a directory instead of a
  regular file, copies the directory into the container, runs `export --check`.
- `test_check_export_drift.sh` gets the new cases (ok, edited, missing, extra).
- CI in rusty-remind-me: the existing step runs `scripts/check_export_seals.sh`, which
  rejects any path that is not a regular file (line 27), so it fails on a directory row.
  The same gated change teaches it directory rows (run `--verify` on each `*.md` in the
  directory); no second step. Add a test for it beside `test_check_export_drift.sh`.
- Goes live only after #1881 has been applied, or the first run reports 43 stale files.

## Questions for Nano

1. Fields stay in `metadata` (recommended; #1753 may move decisions to their own table, and
   these move with them). OK?
2. Lossless body (`adr_sections`, `adr_preamble`) over a normalised schema: ADRs stay
   readable as written, at the cost of three verbatim blobs. OK?
3. Directory-valued `path` in packs.tsv vs. a new `template` argument. Recommend directory.
