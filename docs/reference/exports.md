# Exporting decisions and project data

`rusty-remind-me export --template decisions --project <p> [--out <path>]`
renders a project's decision memories as a markdown decisions log, deterministic
so a regenerated file diffs cleanly. Add `--include-superseded` to keep replaced
decisions, with a Status column that names the replacement by number. The
file is committed to public repos, so its columns are only D, Date, Decision
and Why (D1201): tag, rejected options, source pointers and memory ids stay in
remind-me. Pointer ids quoted inside the decision, why or question text
(`cmsg_`, `mem_`, `cap_`, `user_`, `session_`, `chan_`, `file_` followed by
an id of 16 or more letters and digits) render as `[message id]`,
`[memory id]` and so on, and a backup label written as
`<label>-<YYYYMMDDTHHMMSS[digits]Z>[.ext]` (`admin backup` and dialog-pass
names, or a file kept under such a suffix, `node.env.pre-x-<stamp>`) renders as `[backup]`; the stored text keeps them (D1203). Only those
patterns are masked: other pointers written in prose still show, so check a
regenerated file for known labels before publishing it. The questions list
likewise shows `—`, not a memory id, for a question or answering decision with
no number. Rows with a
`D<n>` ref come first, by number, then the rest by date. Each row is dated by
its event time (`metadata.occurred_at`) when it has one; an imported row with
no logged day shows `—`. The Decision cell holds the whole decision on one
line, so a generated file reads back through `decisions import` unchanged. With `--out <path> --check` it
writes nothing and exits 1, printing `stale: <path>`, when the file differs
from what it would render. `--check` needs the daemon already running and
fails closed without one, so it never opens the store itself.

`rusty-remind-me decisions normalize [--project <p>]` and
`rusty-remind-me decisions import <DECISIONS.md> --project <p>` print dry-run
plans for bringing decisions onto one `memory_type` and importing repo
decision logs. They write nothing to the store: they run only in a store
daemon that is already running, and never start one or open the store
themselves, since opening it runs housekeeping that writes. With no daemon
they fail without reading or writing anything. The import reads a log's
Rejected, Tag and Source columns too. A stored decision whose text and
rationale match but which lacks one of those keys is planned as `fill`:
`--apply` adds only the missing keys, with a revision, and never replaces a
value already stored (one stored differently is `changed`, for a person).

`rusty-remind-me decisions normalize --apply [--project <p>] [--fold FROM=TO]...`
carries out the plan, re-planned at that moment rather than trusting an earlier
report, in three steps:

1. **Respell** (only with `--fold`): every memory, of any type, whose project is
   exactly `FROM` gets project `TO`. `FROM` and `TO` must be two spellings of
   one name (`--fold let_em_loose=let-em-loose`); the flag repeats.
2. **Retype**: memories with `category: decision`, or whose content opens by
   defining a ref, and that carry a `metadata.rationale`, become
   `memory_type: decision` (plus `metadata.decision_ref` when the ref is known).
   No project is assigned and no review is scheduled.
3. **Add ref**: each decision's ref is copied into `metadata.decision_ref`,
   merged into its existing metadata.

A second run finds nothing left to do. Each row is its own transaction: the
memory is re-read and re-checked, a row that changed so it no longer qualifies
is skipped and listed, and the change is merged into the row as it stands.
Each write leaves a revision holding what it replaced; the revision is written
last in the row's transaction, so a failure leaves neither. Project and topic
claim rows are skipped. Needs-rationale and conflict rows are never written.
Running it against the live store is a data migration: dry-run first.

For Orch proposed-change reports, `rusty-remind-me impact-export [QUERY]` exports
a complete SQLite-backed inventory through the existing daemon/store path, with
optional supplemental retrieval. This explicit export includes sensitive and
inactive records; keep it private like a backup. See the
impact snapshot contract in `rusty_orch/docs/change-impact.md`.
