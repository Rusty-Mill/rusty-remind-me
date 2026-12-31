# Memory records

## What a memory records

Besides its text, category and tags, each memory carries the context it was written in, so it can be found by where it came from and trusted accordingly.

| Group | Fields |
| --- | --- |
| Where | `project`, `git_remote`, `git_branch`, `git_sha`, `cwd`, `session_id`, taken from the working directory (`REMIND_ME_CWD`, else the process's own) and `REMIND_ME_SESSION_ID` |
| Who | `written_by` (`human`, `model`, `model:<id>`, `hook`, `importer:<name>`) and `capture_method` (`manual`, `auto`) |
| How far to trust it | `confidence` (0 to 1, scales ranking), `valid_from`, `valid_until` (an expired memory ranks last and is marked), `verified_at` |
| What it is | `memory_type`: `decision` (needs `metadata.rationale`), `action_item` (`due`, `owner`, `status`), `preference`, `fact`, `reference`, `insight`, `learning`, `blocker`, `work_log`, `dead_end` (`tried`, `why_failed`, optional `cost` and `from`: warned about when a search, brief or prompt repeats it); and `outcome` (`done`, `abandoned`, `reverted`, `superseded`) for decisions and action items; `remind_me_resolve` with `superseded` may name the replacing memory in `superseded_by` (live, unsuperseded, same project), which links it and hides it like any superseded memory |
| Did it hold up | a decision gets `metadata.review.due` 21 days after it is written (`REMIND_ME_DECISION_REVIEW_DAYS`, `0` turns it off; `metadata.stakes: "low"` skips it). Due reviews appear in the digest and the session brief; `remind_me_resolve` with `review` (`held`, `revised`, `reverted`) or CLI `resolve <id> --review <outcome>` records the finding, and `remind_me_stats` reports decisions by review state. Design: ADR-0031 |
| What it points at | `memory_references`: issues, pull requests, commits, URLs, file paths, @handles, rusty_tick tasks (`tick:<uuid>`) and attachments, extracted at write time by rules (`REMIND_ME_EXTRACT=0` turns that off). An attachment keeps a SHA-256 and a label, never the bytes |

Two things happen to content before it is stored. Secrets (cloud, GitHub, GitLab, Slack, OpenAI/Anthropic, Stripe, npm, PyPI and Google API tokens, payment card numbers, private keys, JWTs, passwords in URLs and connection strings, `key=value` credentials) are replaced with `[REDACTED:<kind>]` and the memory is tagged `redacted` (`REMIND_ME_REDACT=0` turns that off). And a `sessions` table records each session's project, branch, start and end commit.

New surfaces: MCP tools `remind_me_resolve`, `remind_me_references` and `remind_me_session_timeline` (`references` has since merged into `remind_me_search`, ADR-0030); CLI `resolve`, `session start|end|timeline`, `capture-transcript` and `context`; `--project`, `--branch`, `--session` and `--written-by` filters on `search` and `list`. With `REMIND_ME_WATCH_CLAUDE_PROJECTS=1` and `REMIND_ME_WATCH_DIRS` unset, the folder watcher ingests `~/.claude/projects/` transcripts. Design: ADR-0026.
