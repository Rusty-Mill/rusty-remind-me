# ADR-0044: The documents store is its own SQLite file

Status: Accepted (2026-12-19; D1189 defaults, D1195 Nano's go)
Date: 2026-12-19

Builds on ADR-0037 and ADR-0039 (dialogs and artifacts on their own SQLite
files) and ADR-0035 (one port per table group). Mill Board #1884; plan in
`docs/design/vmd-docs-store.md`.

## Context

Nano decided on 2026-12-18 that the virtualized-markdown documents store lives
inside remind-me, not as a separate service, and that revisions are whole
documents, not lines. rusty_mill's `rusty_vmd` is a port (`DocStore`) with a
SQLite adapter, `rusty_vmd_sqlite`, that keeps every revision, refuses a file
it did not create and does compare-and-set writes.

## Decision

1. Documents live in `docs.sqlite3` inside `<db>.docs/`, beside the database
   file (`db::docs::dir_beside`), opened through `rusty_vmd_sqlite::SqliteStore`.
   The file is made at the first write; start only looks (`db::docs::state`) and
   reports an unusable file without stopping.
2. `db::docs::DocLog` is the one write path. It reads the head and returns it when
   the new text has the same hash, so an unchanged save adds no revision (the
   adapter alone would add one). A save names the revision the caller read
   (`base`): a base that is not the head is `Conflict` and nothing is written,
   even for the head's own text, so a stale editor never replaces a newer head.
   The adapter's compare-and-set still covers a race between the check and the write.
3. Revisions are whole documents. Line diffs are computed when history is shown.
4. A document may be deleted through the port with its history kept. The
   never-delete rule of dialogs (D80) does not extend to documents.
5. `rusqlite` stays in `legacy_sqlite` and `db::sqlite` (ADR-0037 item 5): this
   module uses only the adapter's API.
6. The pins move from `libs-2026.12.0` to `libs-2026.12.1`, the first tag with
   the vmd crates (PR #553).

## Not in this change

No MCP tool, HTTP route or CLI command (a new tool is public API, D17). The
FUSE mount is #1590.

## Backup

`admin backup` writes `backups/<stem>.docs` beside the other packages (ADR-0037's
shape): `docs.sqlite3` copied with `VACUUM INTO` (read-only on the source, so the
daemon's writer is never blocked past a five-second wait) and `manifest.jsonl`, one
line per revision of every path, deleted and moved-away ones included, with its
change (saved, deleted, moved to, moved from) and the move's other path, so move
lineage is verified too. There are
no blobs. Verify opens the copy read-only, runs SQLite's checks, lists every
revision against the manifest and re-hashes every body. Restore puts a verified
package back as `memory.db.docs/`, never over an existing directory, and
`store check`, `store verify`, `store restore` and the receipt cover it like the
other packages. Retention is the same ten. A node with no `docs.sqlite3` writes no
package and the receipt says so.
