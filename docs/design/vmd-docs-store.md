# Plan: remind-me hosts the vmd documents store (`docs.sqlite3`)

Mill Board #1884 (gate:owner, plan only). Overlaps: #1756 (SQLite cutover, done), #1655 (dialog store, same
pattern), #1589 (vmd design spike), #1590 (FUSE mount, out). Nothing here is built or run live until Nano says go.

Governing records: Nano 2026-12-18 (documents live inside remind-me, not a separate service; whole-document
revisions, not lines; memory `mem_f4120ce1c9614ea5aa8006563da3c288`), D79/ADR-0037 (precedent), D3 (ask before
schema, data, dependency changes), D17 (tool names are public API), D1189 (the defaults below).

## What it is

remind-me opens `<db>.docs/docs.sqlite3` through rusty_mill's `rusty_vmd_sqlite::SqliteStore`, the `DocStore`
port of `rusty_vmd`. It is a library plus backup coverage. No MCP tool, HTTP route or CLI command in this card.

## Design

1. **Layout (D1189).** `db::docs::dir_beside(db)` gives `<db>.docs/`, as `.dialogs` and `.artifacts`. Own
   directory, so it gets its own backup package and nothing else moves.
2. **Absent or present.** Start never creates the file. `DocLog::open` creates it on first write; with the file
   absent, reads return an empty store without creating it (open read-only only when the file exists).
   `SqliteStore` refuses a foreign file by `application_id` and schema, so a stray file fails loudly, unchanged.
3. **Same-hash skip (D1189).** `rusty_vmd_sqlite` appends a revision even for identical text (`Append::insert`
   has no hash check). A thin `db::docs::DocLog` in remind-me core is the one write path. `save` takes the
   revision the caller read (`base`). A base that is not the head is `Conflict` and nothing is written, even
   when the text equals the head's (a stale editor must re-read). With `base = head` and equal text the head
   is returned and nothing is written; otherwise `write` with that base (the adapter's compare-and-set covers
   a race after the check). A stale editor never replaces a newer head. No change to rusty_mill.
4. **Delete (D1189).** Allowed through the port with history kept (vmd semantics). D80's never-delete rule is
   for dialogs and does not extend. This card exposes no delete path.
5. **Journal mode.** The adapter stays in rollback-journal mode (`DELETE`), not WAL, so the main file is the
   whole database. One writer: the daemon. A second process uses `open_read_only`.
6. **Backup.** `create_backup` gains `package_docs`, the twin of `package_artifacts`: `VACUUM INTO` a copy
   (checked: it keeps `application_id` and `user_version`, so the copy reopens as ours), `integrity_check`,
   then a manifest of `(path, rev, hash)` per revision, built in `<name>.partial` and renamed. Name
   `backups/<stem>.docs`, same retention (10). No file means `NoStore`, not a failure. `BackupOutcome` gets a
   `docs` field; `store check`, `store verify` and `store restore` (and the receipt) learn the `.docs` package
   like `.artifacts`. A restore puts back `<dir>/memory.db.docs/`.
7. **Daily Backup System.** It copies remind-me's data folder; `<db>.docs/` sits beside the others, so it is
   covered once the folder is in its source list. Verify at the drill, not by assumption.

## Dependency bump (D3: needs Nano's go)

`rusty_vmd`, `rusty_vmd_files` and `rusty_vmd_sqlite` first appear in rusty_mill tag `libs-2026.12.1`;
`Cargo.toml` pins `libs-2026.12.0`. The plan is to move **every** `rusty_*` entry to `libs-2026.12.1` together
(a second tag would put two rusty_mill versions in the graph; D45), add `rusty_vmd` and `rusty_vmd_sqlite`,
then `cargo update` and let CI decide. `rusty_sqlite` pulls `rusqlite 0.41`, the same major as
`remind_me_core`, so `links = sqlite3` stays unique. Toolchain is 1.98.1 on both sides. Nano's go on this plan
counts as the go for this bump; it is not built before then.

## Tests (the card's acceptance)

- start with `docs.sqlite3` absent and present (no file created by start or by a read);
- save, read back, `history` shows revisions in order;
- saving identical text adds no revision and returns the head; changed text adds one; stale base is `Conflict`;
- foreign file at the path is refused and left byte-identical;
- backup then restore of the data folder brings documents and full history back (hashes and revision numbers
  equal); `store verify` rejects a damaged or missing `.docs` package; absent store means `NoStore`;
- after the real-cutover dry run (below), nothing on the live host changed.

## ADR

The implementing PR adds ADR-0044, "The documents store is its own SQLite file" (amends ADR-0025 as ADR-0037
does; rusqlite stays in `db::sqlite`), and D1189 points at it.

## Build order and gates

1. This plan PR (docs only). Nano's go.
2. PR A: tag bump alone, CI green.
3. PR B: `db::docs` (`dir_beside`, `DocLog`, adapter wiring), tests, ADR-0044.
4. PR C: backup package, check/verify/restore, `docs/backup-restore.md`, drill steps.
5. Live: nothing is created on Hive by deploy (file appears at first write, and nothing writes until a surface
   exists). Restore drill on a scratch folder before any later surface uses it.

## Not in this card

MCP/HTTP/CLI surface for documents (D17: a new tool is public API, asked first), the FUSE mount (#1590), line
storage and a separate service (declined), search over documents, sync to repos.

## Open for Nano

One thing only: go on this plan including the `libs-2026.12.1` bump. Everything else is a logged default
(D1189) he can reverse.
