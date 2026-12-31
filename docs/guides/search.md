# Search quality

## Search Quality: Embeddings, Reranking & Query Expansion

Three independent, optional layers on top of BM25 keyword search. Each is
**off by default** and degrades to keyword-only (or its next-cheapest
fallback) on any failure — a missing daemon, an unconfigured model, or a
disabled build feature is never a reason a search should fail.

### Semantic search (`remind_me_core::embedder`)

`REMIND_ME_EMBEDDING_BACKEND` selects the backend; unset, semantic search is
off entirely.

| Backend | `REMIND_ME_EMBEDDING_BACKEND` | Needs |
| --- | --- | --- |
| Ollama | `ollama` | A running Ollama daemon (`REMIND_ME_OLLAMA_URL`, default `http://localhost:11434`; `REMIND_ME_OLLAMA_EMBED_MODEL`, default `nomic-embed-text`) |
| OpenAI-compatible | `openai` | A server speaking `POST /v1/embeddings`, such as llama.cpp's `llama-server --embeddings` or llama-swap (`REMIND_ME_OPENAI_EMBED_URL`, default `http://localhost:8080`, a trailing `/v1` is fine; `REMIND_ME_OPENAI_EMBED_MODEL`, required, the model name the server routes on). Plain `http://`, no API key |
| In-process ONNX | `onnx` | Build with `--features remind_me_core/local-embed`; `REMIND_ME_ONNX_MODEL_PATH`/`REMIND_ME_ONNX_TOKENIZER_PATH` pointing at a `.rten` bi-encoder + its `tokenizer.json` — no implicit download, same convention as reranking below |

`REMIND_ME_EMBEDDING_DIM` (default `384`, sized for
`sentence-transformers/all-MiniLM-L6-v2`) must match the configured model's
actual output dimension. Set, it must be a positive integer with no surrounding
spaces; set but empty is refused too, so unset it to get the default.

A backend chosen without a setting it needs (`openai` with no model, `onnx`
with either path unset or blank, `ollama` with its model set but blank), or
with a malformed `REMIND_ME_EMBEDDING_DIM`, leaves semantic search off and keeps the stored
vectors; `remind_me_server_status` names the missing setting. Changing the
backend, a non-blank model or the dimension clears the stored vectors on the next open,
ready for `remind_me_reindex`.

### Cross-encoder reranking (`remind_me_core::reranker`)

Rescores the head of the RRF-ranked list with a cross-encoder for more
precise ordering than keyword/semantic fusion alone. Build with
`--features remind_me_core/rerank`; `REMIND_ME_RERANK` defaults to on but
does nothing until `REMIND_ME_RERANK_MODEL_PATH`/
`REMIND_ME_RERANK_TOKENIZER_PATH` name a `.rten` cross-encoder and its
`tokenizer.json` — same no-implicit-download rule.

### Date phrases (`remind_me_core::date_phrase`)

Search's `since`/`until` and the brief's `since` take plain-English dates as
well as RFC 3339 and ages: `today`, `yesterday`, `this|last week|month|quarter|year`,
`past|last N hours|days|weeks|months|years`, `past week`, `since monday`,
`since june`, `[in] march [2026]`, `Q3 [2026]`, `2026-10-26`, `2026-10`, and
ranges such as `2026-01 to 2026-03` or `between Q1 and Q2`. Weeks start on
Monday; a month or quarter with no year is the latest one that has started.
A `since` phrase naming a whole period (`last week`) also ends the window at
that period's end unless `until` is given; `until` takes a period's end and
refuses a rolling phrase (`past 3 days`). The brief takes a phrase's start.
Rolling days, weeks, months and years keep the wall-clock time (`past 1 day`
at 02:30 starts at 02:30 yesterday); across a daylight-saving change, a time
that happens twice takes the earlier and one that never happens takes the
first time after the jump. Hours are plain elapsed time.

With `REMIND_ME_DATE_PHRASES=on`, `remind_me_search` also reads a relative
phrase in the query itself (`today`, `yesterday`, `this|last week|month|quarter|year`,
the rolling forms and `since <weekday|month>`; never month names, quarters or
ISO dates, which in a query are usually the subject, nor a phrase followed by
`of` or a year, as in "since March 2025") when no `since`/`until`
is given: "deploy decisions last week" searches last week for "deploy
decisions". The phrase, and filler words leading into it, leave the query; a
query left with only fillers ("what happened yesterday") lists the window
newest first. The response carries `inferred_window` (phrase, bounds, zone),
and Markdown opens with a line naming it. Only the search tool infers: saved
searches, the brief, export and the CLI search their text as written. It is
off by default until the retrieval eval's `+dates` modes show it helps.

With `REMIND_ME_TIME_BUCKETS=recency`, a `remind_me_search` call with no
window lifts the best hit of a bucket missing from the top `limit` (the
last 2 days, the 5 days before, older; newest first) into the place of the
lowest-ranked hit from a bucket that holds more than one slot there, so
heavily read old rows cannot crowd the newest week out of "latest on X".
No bucket gives up its last slot, so a bucket gets in only while `limit`
has room: at `limit=1` the first hit stays. It reorders after rerank and
before the cut, and otherwise keeps rank order. It is off by default (card
#568, D137).

### Event time (`metadata.occurred_at`)

A memory can say when its event happened, apart from when it was recorded:
`metadata.occurred_at` is an RFC 3339 timestamp or `{"from": ..., "to": ...}`
(both RFC 3339, `from` before `to`, no other key). Add, update, decompose and auto_capture
refuse a malformed value, naming the key; update sets or clears it with the
metadata it writes. Search's `time_field: occurred` reads it, else
`created_at`, and admits a span that overlaps the window. The recency signal
reads it too (a span's `to`); vitality decay stays on `created_at`. An
inferred date-phrase window reads `occurred` unless the caller passed a
`time_field`, which is kept. The default `time_field` stays `created`, so existing windows,
digest, export and brief are unchanged. Stored rows are never revalidated: a
malformed stored value reads as absent.

| Variable | Purpose | Default |
| --- | --- | --- |
| `REMIND_ME_TZ` | IANA zone whose calendar phrases mean (`Australia/Sydney`); an unknown name fails phrases, never RFC 3339 or ages | UTC |
| `REMIND_ME_DATE_PHRASES` | `on` to infer a search window from a date phrase in the query | unset (off) |
| `REMIND_ME_TIME_BUCKETS` | `recency` to reserve top slots for the newest buckets on an unwindowed search | unset (off) |

### Query expansion (`remind_me_core::query_expansion`)

`REMIND_ME_QUERY_EXPANSION=hyde` enables HyDE (Hypothetical Document
Embeddings): a local LLM writes a short passage that would plausibly answer
the query, and that passage's embedding is fused with the query's own
before the semantic search runs — helps most on questions phrased nothing
like the memory that answers them. Generation uses the same Ollama daemon
the `ollama` embedding backend talks to.

| Variable | Purpose | Default |
| --- | --- | --- |
| `REMIND_ME_QUERY_EXPANSION` | `hyde` to enable | unset (off) |
| `REMIND_ME_HYDE_MODEL` | Ollama model that writes the passage | `llama3.2` |
| `REMIND_ME_HYDE_TIMEOUT` | Seconds before falling back to the plain query | `15` |

### Converting a HuggingFace ONNX export to `.rten`

Both `onnx` embeddings and reranking take `rten`-format models, not raw
ONNX. If a model's HuggingFace repo already ships an `onnx/model.onnx`
export (most `sentence-transformers`/cross-encoder repos do), convert it
directly — no PyTorch, no re-download:

```bash
pip install rten-convert
python -m rten_convert path/to/model.onnx path/to/model.rten
```

On Windows, `rten-convert` 0.22.0's default shape-inference step raises a
`PermissionError` (`tempfile.NamedTemporaryFile` stays open while its own C
extension tries to reopen the same path) — add `--no-infer-shapes` to skip
it; that costs a runtime graph optimization, not correctness.
