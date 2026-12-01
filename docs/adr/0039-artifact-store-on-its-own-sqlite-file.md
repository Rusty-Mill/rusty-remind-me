# ADR-0039: The artifact store is its own SQLite file

Status: Accepted (2026-11-30; D75, D79, D190)
Date: 2026-11-30

Builds on ADR-0037 (the dialog store's SQLite exception to ADR-0025) and
ADR-0035 (one port per table group). Audit seam 5 in
`docs/design/dbs-modularity-audit.md`; Mill Board #1190.

## Context

DBS folds into remind-me by its knowledge rung only (D2): raw items (pages
clipped by the #763 pipeline, items from a DBS archive) become a base rung
that the ladder distils into ordinary memories. The engine holds every row
in RAM, so raw pages cannot live in it on the 4 GB host. Nano chose SQLite
for the artifact module and the dialog store (D75), and only for those two
(D79).

## Decision

1. Artifacts live in `artifacts.sqlite3` inside `<db>.artifacts/`, beside
   `memory.engine` (`db::artifacts::dir_beside`), with their own blob root
   there. Same binary; `memories` and the rest stay on the engine.
2. The port `db::artifacts::ArtifactStore` has append and read only, as
   ADR-0037 item 2 and 4 set for dialogs: same id and same row is
   `Duplicate`, same id and a different row is `Invalid`, and the stored row
   never changes. Triggers in the file refuse UPDATE and DELETE and ignore
   a REPLACE of an existing id.
3. A row is one version of one item. Its id is the sha256 of the source,
   the item's id there and the body hash, as netstrings (D150), so ingest is
   idempotent by content and a changed body is a new version beside the
   old one. A metadata-only change is not recorded (Q46).
   `ingested_at` orders versions. It and any `saved_at` or `published_at`
   (added before the file existed on any host, D198) are stored as UTC
   with nine fractional digits (`canonical_instant`), within years 0000 to
   9999, so the raw column sorts in time order; ties go by id. Every
   `append` refuses a row that is not in that form or lacks a source or
   source id (`check`), and ingest builds and checks the whole row before
   it writes the blob. `published_at` has no migration: a file made with
   #1190's first table (a development or test copy; none on a host) is
   refused when opened, before any pragma, DDL or blob write, with a
   reason naming the column. Move it aside and ingest again.
   Clipped-page ingest (`clip_import`, #1311) reads only regular entries
   directly in the folder and checks each opened file's device, inode and
   link count against the listing, then checks the entry again after the
   open, since std cannot open without following a link. That identity exists only on Unix in
   std, so ingest refuses on other platforms before reading or creating
   anything.
4. `db::artifacts::ArtifactLog` is the one write path. It redacts every
   text field but the two timestamps (source, source id, url, title, tags,
   highlights, fetch path, body) before deriving the id and hash (D15),
   publishes the body with `BlobStore::put_durable`, then appends the row
   holding metadata and a 512-byte head (D50, D51). The crash boundary is
   ADR-0037 item 3's.
5. Distilled memories point back with `metadata.source_artifact`
   `{store: "artifacts", id, hash: body_hash}`
   (`SourceArtifact::artifact`). Search, the brief and the wiki read only
   `memories` and never this store.
6. ADR-0037 item 5's `rusqlite` rule already covers `db::sqlite`, where the
   adapter lives.

## Not in this change

Parsing #763 clipped markdown, moving `dbs_import` onto artifacts, opening
the store at server start, any MCP, HTTP or CLI surface, backups (Q20) and
search over artifacts. Each is a follow-up, and creating the file on the
live host, changing what `dbs_import` writes or adding a tool is asked of
Nano first (D3).
