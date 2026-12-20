# Backup and restore runbook

How to back up the remind-me store and how to restore it. The drill steps below passed on the remindme host on 2026-11-26 (Mill Board #1622, pack D36, D73). The backup `manual-20261126T180134011097Z.engine` restored into a scratch folder and matched the live store exactly: 72,765 records (25,753 live, 47,012 deleted), 0 mismatches, 0 drift.

> **Store kind.** Production has run on SQLite since 2026-12-12 (card #1756). This runbook was written and drilled on the engine store (`memory.engine`, `*.engine` backups); the engine steps below apply to a node that still holds one. On SQLite, `admin backup` writes `backups/manual-<timestamp>.sqlite/`, a directory holding `remind_me.sqlite3`, a `VACUUM INTO` copy that passed its own checks, with the same retention (10) and the same `.dialogs` and artifact packages beside it. Restore has the engine's shape: stop the units, move `memory.sqlite/` aside (do not delete it), put the chosen backup's `remind_me.sqlite3` in a new `memory.sqlite/`, start the units, check `remind_me_server_status`. That SQLite restore is **not yet drilled** from this runbook; drill it on a scratch copy before relying on it.

## What a backup holds

`rusty-remind-me admin backup` copies the engine directory, `memory.engine/`, while the tables are held. The copy goes to `backups/manual-<timestamp>.engine` beside the database file.

- It includes every memory, deleted ones too, and the revision files.
- **It keeps only the newest `BACKUP_RETENTION_COUNT` (10) backups.** Taking a backup deletes the oldest one beyond that. Keep a cold copy outside `backups/` before any risky change, as the deploy notes do.
- It does **not** include:
  - the raw-transcript archive blob root (`REMIND_ME_ARCHIVE_DIR`, pack Q20; unset on remindme as of 2026-11-26)
  - `oauth.json` (connector logins), `api_keys.json` and `connector_token`
  - `wiki/`
  - the env files (`~/.config/remind-me/node.env` and friends)
  - the stale pre-engine `memory.db`

  Copy those separately if you need them back.
- The dialog store, `memory.db.dialogs/` beside the configured database path, goes into its own package, `backups/manual-<timestamp>.dialogs` (D78), in the same run. A failure there is reported and does not fail the engine backup. Check a package with `rusty-remind-me dialogs package-verify <package>`.
- `admin export-memories` (JSON or JSONL) is a portable second copy, but it is not a restore path. Re-importing it re-chunks the content and assigns new ids.

## Restore the live store

1. `sudo systemctl stop remind-me-ui remind-me-connector remind-me-store`
2. Move `~/.remind-me/memory.engine` aside. Don't delete it.
3. `cp -a ~/.remind-me/backups/<chosen>.engine ~/.remind-me/memory.engine`
4. `sudo systemctl start remind-me-store remind-me-connector remind-me-ui`. The store's readiness wait makes starting all three together safe.
5. Check `remind_me_server_status`.

To restore the dialog store as well (D169), with the units stopped (after step 1, before step 4):

- `rusty-remind-me dialogs package-restore ~/.remind-me/backups/<chosen>.dialogs --into ~/.remind-me/memory.db.dialogs.restored`. It restores beside the live store, never into, inside or around it, and never over an existing directory, even one created while it runs, and it checks the restored store against the package manifest. It runs only on x86_64 and aarch64 Linux, the platforms with a rename that refuses to replace (ADR-0038); elsewhere it refuses.
- Move `~/.remind-me/memory.db.dialogs` aside (don't delete it), then `mv ~/.remind-me/memory.db.dialogs.restored ~/.remind-me/memory.db.dialogs`.

The command does no live replacement itself: putting a restored store in place is this offline, operator-run step.
These dialog steps are written down but not exercised, like the engine ones.

## Drill: restore into a scratch copy

The drill compares a snapshot: it restores a backup into a scratch folder and checks the copy against the live store. It does **not** rehearse a full service restore. The units keep running on the live store throughout, and the steps under "Restore the live store" are not exercised.

Only the restore and the scratch daemon are isolated from the live store. Two steps do touch it:
- **The backup (step 2) reads the live engine and holds its tables while it copies.** It also **prunes the oldest backup** beyond the newest 10. The 2026-11-26 run deleted `manual-20261102T232736735607Z.engine`.
- **The live export (step 3) reads the live store** through the running daemon.

**Before you start,** copy any backup in `backups/` that you need to keep somewhere outside that folder.

1. Make a folder: `D=~/restore-drill/$(date -u +%Y%m%dT%H%M%SZ); mkdir -p "$D/store"`.
2. With the node env sourced, run `rusty-remind-me admin backup`. Record the path and the time.
3. Right after the backup, with the same env, run `rusty-remind-me impact-export > "$D/live.json"`.
4. Copy the backup: `cp -a <backup>.engine "$D/store/memory.engine"`.
5. In a fresh shell without the node env, set `REMIND_ME_DB_PATH="$D/store/memory.db"`. Run `rusty-remind-me daemon start` for that path, then `rusty-remind-me impact-export > "$D/restored.json"`, then stop that daemon. Its `.daemon.json` sits under `$D/store/`, apart from the live one.
6. Compare the `records` arrays of the two exports. Check totals; counts by category, `memory_type` and project; and, per id, the content sha256, category, type, project, `deleted_at` and `superseded_by`. Ignore vitality and access fields. A record created or updated after the backup time is drift, not a failure.
7. Pass means every non-drift id matches, the counts agree, and the live units still have the same PIDs. Those PIDs show that the services kept running; they don't show that a full service restore works.

The export doesn't include revision history, so revisions are checked only as files: the copy is byte-identical to the backup.

Delete `$D` when you're done. A drill copy is about 745 MB.

## Drill: dialog package

Restores the dialog store's package into a scratch folder and checks it against the live dialog store (D169). The live store is only read, never written, and the units keep running. The scratch folder may not be the live store, lie inside it or contain it; the command refuses before restoring anything.

1. Take a backup as in step 2 of the drill above (`rusty-remind-me admin backup`, node env sourced; it prunes the oldest backup beyond 10). Note the `.dialogs` package it reports.
2. `rusty-remind-me dialogs package-verify <package>`: prints `{package, dialogs}`; exit 1 on any mismatch.
3. With the node env sourced (so the database path is the live one), `D=~/restore-drill/dialogs-$(date -u +%Y%m%dT%H%M%SZ); mkdir -p "$D"`, then `rusty-remind-me dialogs package-restore <package> --into "$D/store" --compare-live`. It prints `{package, store, dialogs, store_digest, live: {live_rows, matched, missing, mismatched, live_only}}`.
4. Pass means exit 0: `dialogs` equals the verify count, `matched` equals `dialogs`, and `missing` and `mismatched` are empty. `live_only` counts captures made after the backup; it is drift, not a failure.
5. Delete `$D`.

## SQLite store (R4, `REMIND_ME_STORE=sqlite`)

`admin backup` on a SQLite node writes `backups/<label>-<timestamp>.sqlite` (a `VACUUM INTO` copy, flushed and read back with `integrity_check` and `foreign_key_check` before it is kept), plus the `.dialogs` package, a `.artifacts` package and a `.docs` package of the same name (the artifact file and its blobs, with a manifest, like the dialog package; the `.docs` package is the documents store `memory.db.docs/docs.sqlite3`, a `VACUUM INTO` copy with a manifest of every revision of every path (deleted ones too, with what each revision did and a move's other path), and no blobs: bodies live in the file). A node with no `docs.sqlite3` writes no `.docs` package, which is not a failure. Retention is the same ten. The artifact package is also written on engine nodes.

- `rusty-remind-me store check [--backup DIR [--receipt FILE]]`: SQLite checks on the main, dialog, artifact and documents files, every body re-hashed (for documents, every revision's body against its hash). Exit 1 on any finding. `--receipt` is the JSON `admin backup` printed for that backup (save it): with it, a package the run wrote that is now missing, one it did not write, a failed creation and a changed row count are findings, and a main-only backup stays valid. The receipt is an inventory check (which packages, how many rows), not authentication of content: the main backup is matched to it by file name only. Restore also compares the restored packages and row counts with the receipt before it reports success, and removes the new node on a mismatch. Without it only the packages present are checked, so a green result cannot prove full-node coverage (a lost package looks like a node that never had one). A sibling that is not a directory is a finding either way. A running daemon holds the main file exclusively: stop it, or check a backup with `--backup`.
- `rusty-remind-me store restore <backup>.sqlite --into <dir> [--receipt FILE]`: restores the backup and the `.dialogs`, `.artifacts` and `.docs` packages beside it as a new node (`<dir>/memory.sqlite`, `memory.db.dialogs`, `memory.db.artifacts`, `memory.db.docs`), then checks it. The whole backup, packages and receipt included, is checked before anything is created; a lost or malformed companion refuses the restore. For the Phase B full rollback drill, always pass the receipt. `<dir>` must not exist; on any error it is removed again. Point `REMIND_ME_DB_PATH` at `<dir>/memory.db`. Linux x86_64 and aarch64 only (same rename rule as `dialogs package-restore`). This is also the rollback path for dialogs and artifacts after the cutover.
- `rusty-remind-me store verify <package>`: checks a `.dialogs`, `.artifacts`, `.docs` or `.sqlite` backup without restoring.
- `rusty-remind-me store copy --from <engine dir> --to <dir> [--apply]`: copies an engine store (point it at a backup, never a live store) into a new SQLite store, then runs `store preflight` and `store parity` on the result. Without `--apply` it is a rehearsal in a scratch directory that is removed afterwards (same work, same timings, nothing left at `<dir>`). With `--apply` the copy is built in `<dir>.partial` and renamed to `<dir>` only at zero findings; a finding keeps the partial for inspection (remove it before retrying) and exits 1. Preflight's embedding-identity check needs the node's embedder env set (`REMIND_ME_EMBEDDING_BACKEND` and friends), as at the real cutover. Dialogs and artifacts are not carried: they move as their backup packages. `<dir>` and `<dir>.partial` must not exist.
