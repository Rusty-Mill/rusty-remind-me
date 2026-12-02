# Near-duplicate clip detection (Mill Board #1661): design note

Status: **proposed, not built.** Tier-1 action decided by Nano 2026-12-02: skip as `duplicate_of` (D204).
Date: 2026-12-01. Measured on rusty_dbs main (dbs-clip `clip_file`).

## Recommendation in one paragraph

Use two tiers, because the "same news" problem is really two problems. Pages
that copy another page (hermes-ai.net copying alphasignal.ai) are caught
cheaply by **MinHash over word 5-shingles** in dbs-pipeline (a wide margin on a
small sample: one copy pair among 15 pages, so batch 2 validates the threshold),
and skipped as `duplicate_of`, just like the existing content-hash dedupe.
Pages that retell the same story in their own words (the x.com post against
either article) can't be told apart from merely related pages by any word-overlap
measure. Only embeddings separate them, and not cleanly. So that tier lives in
remind-me, after distill, and only **links** the two. It never skips.

## What was measured

There are 15 real pages: the Kanzo trio (the tweet that hermes-ai.net cites,
the hermes-ai.net page, and alphasignal.ai, which hermes copies), the Kanzo
README, four Cursor SDK pages (two launches, plus a dev.to rewrite and an
enterprisedna write-up), and five unrelated GitHub READMEs from batch 1. Each
page was clipped with dbs-clip and its body compared with every other.
The scripts are `sim.py` and `emb.py` in the project files folder `remind-me/1661-near-dup/`.

| Measure | Copy (hermes ~ alphasignal) | Retelling (tweet ~ hermes / alphasignal) | Same company, other launch | Unrelated, max |
|---|---|---|---|---|
| 5-shingle Jaccard | **0.58** | 0.00 | 0.00 | 0.00 |
| 5-shingle containment | **1.00** | 0.00 | 0.00 | 0.02 |
| Word-set Jaccard | 0.69 | 0.21 / 0.19 | 0.15 | 0.20 |
| tf-idf cosine | 0.70 | 0.21 / 0.20 | 0.13 | 0.22 |
| Embedding, bge-small | 0.93 | 0.91 / 0.92 | 0.80 to 0.84 | 0.77 (README ~ news: 0.86 to 0.92) |
| Embedding, nomic v1.5 | 0.92 | 0.85 / 0.87 | 0.80 to 0.82 | 0.75 (README ~ news: 0.83 to 0.86) |

What this shows:
- **Shingles catch copies with a wide margin** (0.58 against ≤ 0.02) and nothing else.
- **Word overlap is useless as a gate.** A retelling scores the same as an unrelated pair.
- **Embeddings rank retellings first, but the gap is narrow.** About 0.05 separates a
  retelling from "same company, different launch", and "a project's README" against
  "news about it" scores as high as a retelling. The threshold depends on the model.
  That's acceptable for a link, but not for a skip.
- Caveat: the x.com page (1911641090) can't be clipped today (#1658). I used the tweet
  hermes cites (DanKornas, 2026-10-31) as its stand-in, which is what Raindrop's cache
  would likely give once #1658 lands. Confirm this on the real item in batch 2.

## Tier 1: copies, in rusty_dbs dbs-pipeline

- **Method.** Words come from the clipped body with link targets and code spans
  removed, lowercased, alphanumeric, two or more characters. These are cut into
  5-word shingles, and the sketch keeps the 64 minimum hash values. The hash is a
  stable hand-written FNV-1a 64 plus a splitmix64 mix per seed, never
  `DefaultHasher`, which can change between Rust releases. There are no new
  dependencies, and it's about 60 lines of pure code next to `content_hash`.
- **Threshold.** An estimated Jaccard of **0.40** or more counts as a match.
  With 64 values the standard error at J = 0.58 is about 0.06, so the measured
  copy clears the bar with about 3σ to spare. Unrelated pages sit near 0.
  Bodies under 50 words get no sketch, so thin landing copy can't collide.
- **Lookup.** Compare against every sketch held in memory. At 52,897 bookmarks
  that's 3.4M integer compares per page, well under a millisecond, so no LSH
  banding is needed.
- **State.** None is persisted. When a run starts, it sketches the notes of the
  `done` ids from the output folder. That's about 120 notes today and an
  estimated tens of seconds at 52k, which is small next to the rate-limited
  fetch. The ledger format doesn't change. Persist the sketches only if startup
  time is measured as a problem.
- **On a match (D204, Nano 2026-12-02).** Settle the item as `Skipped`,
  with `duplicate_of` set to the first id and reason `duplicate: similar content
  (J=0.62)`, the same path `hash_owner` takes today. The Raindrop id and the
  score stay in the ledger, so the skip is visible and can be reversed.
- **Placement.** The check goes in `settle_fetched` right after the exact-hash
  check, under the same ledger lock. The exact hash still runs first because it's
  cheaper and certain.

## Tier 2: retellings, in remind-me after distill

- Run the existing #1486 near-duplicate check (`duplicates::check_on_save`) on each
  new distilled summary, after its artifact's transaction commits. That's the same
  call `capture.rs` makes for decompose (expert default, logged as Q50).
- **On a match, link only.** Add a metadata key on the new summary, for example
  `metadata.same_story: [{artifact_id, memory_id, score}]`, and list the matches in
  the `DistillReport`. Nothing is skipped or merged, following the #1486 rule. It
  needs no column and no migration.
- **Known gap.** Distill doesn't embed, and the expert advises against embedding
  there, because a run holds the single local model slot (D16) and an embed call
  can evict the chat model. Without a vector only the keyword side (Jaccard 0.6)
  runs, and it will miss most retellings. LLM summaries share more wording than
  raw pages, but that hasn't been measured. **So build tier 2 only after measuring
  it on batch 2's distilled summaries.** If the keyword side misses, the next
  option is a semantic pass at 0.88 (bge-small scale; re-measure on the
  production embedder), run from the dashboard after the summaries are embedded.

## How to test

- **Tier 1 unit tests (pure):**
  - Identical bodies give J = 1.
  - A copy plus boilerplate, using the hermes and alphasignal pair as fixtures,
    gives J ≥ 0.4.
  - The Cursor pair and two unrelated READMEs give J < 0.1.
  - A body under 50 words gets no sketch.
  - Sketches are stable across runs, with fixed expected values pinned in the test.
- **Tier 1 runner test:**
  - Two bookmarks with different URLs and near-copy bodies: the second settles as
    `Skipped` with `duplicate_of` set to the first.
  - After a restart, a third near-copy is still caught, which proves sketches are
    rebuilt from the notes.
- **Batch check:**
  - Batch 2 (100 notes, reviewed by hand) runs with tier 1 on. Each item it skips
    stays in the ledger with `duplicate_of` and its score, so the review checks
    every skip against the page it was matched to.
  - Nano's review is ground truth.
  - Batches of 500 begin only if it has no false skips.
- **Scope of D204:** it settles what a tier-1 match does. Merging the build
  (rusty_dbs #304) and running batch 2 or batches of 500 each follow their own
  review and Nano's go; the batch checks above are prerequisites, not permission.
- **Tier 2:** measure keyword-side recall on batch 2's summaries for the Kanzo and
  Cursor pairs before building it.

## Open items

- **Q51 → D204 (decided):** a tier-1 match is skipped as `duplicate_of`.
- **Q50 (default, expert):** tier 2 runs inside `research distill`, links only,
  stores the link in metadata, and adds no new embedding at distill time.
  Showing matches on an MCP tool or a new route would be a D3 ask.
