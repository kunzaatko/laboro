---
icon: lucide/database
---

# Indexing

`laboro index` turns the PDF attachments of your Zotero library into points in
the Qdrant collections of the configured [indexes](configuration.md#embedding-endpoints-vectors-and-indexes).
Each attachment goes through these stages:

1. **extract**: MinerU parses the PDF; the result ZIP is cached in
   `<cache_dir>/mineru`, keyed by attachment, file checksum, tier and OCR mode;
2. **chunk**: the result is cut into chunks (see
   [Chunking and enrichment](chunking.md)), once per distinct chunking of the
   indexes;
3. **enrich** (optional): a chat model annotates each chunk;
4. **embed**: each dense vector's text is embedded by its endpoint, or read from
   the embedding cache; BM25 vectors are computed by Qdrant;
5. **write**: the points are written to each index and the attachment's stale
   points are removed.

Only PDF attachments (`application/pdf`) give chunk points. Indexes with a
document-level vector also get one point per regular Zotero item with a title,
with or without a PDF, written after the attachments.

## Commands

| Command | Does | Needs | Writes |
|---|---|---|---|
| `index extract` | parses PDFs into the cache only | Zotero, MinerU | cache |
| `index sync` | all five stages for the selected attachments, in every index | Zotero, MinerU, embedding endpoints, Qdrant (and the chat endpoint, with enrichment) | cache, Qdrant |
| `index rebuild` | deletes and recreates the collections, then syncs the whole library | as `sync` | cache, Qdrant |
| `index status` | reports configuration, Qdrant, coverage per index and caches | Zotero, Qdrant | nothing |
| `index eval` | measures retrieval profiles for a query file | Qdrant, the profiles' embedding endpoints and rerankers | nothing |
| `index search` | runs one query with a retrieval profile | as `eval` | nothing |

`sync`, `rebuild` and `status` take `--index NAME` (repeatable) to work on some
indexes only; the default is every configured index.

```bash
# How much of the library is indexed, and are Qdrant and the caches in order? Read-only.
laboro index status
laboro index status --collection "Thesis" --json

# See what would happen; reads Zotero, the cache and Qdrant only.
laboro index sync --item ABCD1234 --dry-run

# Index one collection, then the whole library.
laboro index sync --collection "Thesis"
laboro index sync --all

# Only parse PDFs into the cache (needs MinerU, not the embedding endpoint or Qdrant).
laboro index extract --all

# Recreate one index's collection (for example after adding a vector) and re-sync.
laboro index rebuild --index main

# Measure retrieval profiles side by side for a query file (read-only).
laboro index eval --queries my-queries.toml --all-profiles

# One query, from the command line (read-only).
laboro index search "How is the illumination phase estimated?"
```

`index extract` is useful to parse a library on a machine with a GPU, or
overnight, before the embedding endpoint and Qdrant are set up: a later `sync`
finds every PDF in the cache.

`index rebuild` deletes the collections, so search returns nothing until it is
done. It re-parses nothing and, thanks to the embedding cache
(`<cache_dir>/embeddings`, keyed by the endpoint and the exact text), sends no
embedding request for texts embedded before: on the test library, a rebuild of
two indexes took 6 seconds instead of 2.5 minutes.

## Selectors

`extract`, `sync` and `status` take selectors, and so do `item enrich` and
`item list`. `--collection` and `--item` take one or more values each and are
repeatable; everything selected forms one union. `extract` and `sync` need at
least one selector, `status` and `item list` default to `--all`.

| Selector | Selects |
|---|---|
| `--all` | every PDF attachment in the configured library |
| `--collection NAME_OR_KEY...` | the items of collections given by key or exact name, including their subcollections |
| `--item KEY_OR_TITLE...` | items by item key, citation key (Zotero's `citationKey` field, exact) or exact title, tried in that order; a citation key several items share is an error |

```bash
laboro index sync --collection "Thesis" "Reading group" --item ABCD1234 EFGH5678 heintzmann2023sim
laboro index sync --item $(laboro item list --collection Thesis --json | jq -r '.[] | select(.itemType == "journalArticle") | .key')
```

A value holding several lines counts as one value per line, so a quoted
`"$(jq -r …)"` works too. A list flag takes the following words until the next
flag: in `item enrich`, put identifiers before `--item` or after `--`.

## Dry runs

`--dry-run` on `extract` and `sync` lists the targets and the action each would
get in each index, and changes nothing. It reads Zotero, the cache directory and
the collections only: it never contacts MinerU or the embedding endpoint, writes
nothing to Qdrant and takes no lock.

`sync` classifies each attachment, per index, by comparing its fingerprint and
its parent item's metadata hash with what the index's collection holds:

| Action | Meaning |
|---|---|
| `index` | not in the collection yet |
| `reindex` | in the collection with a different fingerprint, e.g. after a configuration change: re-embed and replace its points |
| `update-metadata` | same content, but the parent item's metadata changed (or stale points are left over): the payload is updated without re-embedding |
| `unchanged` | nothing to do |
| `skip` | not an indexable PDF, or the file is unavailable |
| `delete` | indexed, but no longer in the library (`--all` only) |

Document points are planned per index as well: how many items need their point
written (new, or with a changed fingerprint or metadata), how many are
unchanged, and, with `--all`, how many are no longer in the library.

## Convergence and failures

Sync is idempotent. Point IDs are derived from the library, the attachment, the
fingerprint and the chunk's position (for document points, from the library
and the item), so a rerun after any interruption rewrites
the same points and then deletes leftovers. If a sync is interrupted, or an
attachment failed, run the same command again: only what is not done yet is
redone, and parsed PDFs come from the cache.

A failed attachment does not stop the run; its existing points stay untouched,
and the exit status is non-zero. An attachment that yields no chunks at all
fails with a message naming the tier and OCR mode; that is usually a scanned PDF
with `ocr_mode = "txt"`, and `ocr_mode = "auto"` fixes it.

## Deletions and `--force`

Only an unscoped `index sync --all` deletes. It removes the points of
attachments and items that are in a collection but no longer in the library,
and only when the library listing is complete:

- an empty or failed listing deletes nothing;
- a deletion of more than half of the indexed attachments (and more than 10) is
  refused unless `--force` is given. The summary reports it as
  `refused-deletions`.

A sync with `--collection` or `--item` never deletes points of attachments
outside its scope.

## The lock

One writing index command runs at a time. `extract`, `sync` without
`--dry-run` and `rebuild` hold an advisory lock on `<cache_dir>/index.lock`; a
second one fails at once with a clear message. Dry runs, `status`, `eval` and
the MCP server take no lock, so you can search while a sync runs.

## Progress output

`extract`, `sync`, `rebuild`, `eval` and `search` start with a header on stderr
naming the configuration file, the Zotero library, the Qdrant URL, the indexes
with their collections and vectors, the embedding endpoints, the MinerU URL and
tier, whether enrichment is on, and how many
requests each service may have in flight.

While the commands plan (and while `index status` collects its report), a
spinner names the current step: connecting to Zotero, listing the library,
inspecting attachments n/N, connecting to Qdrant, reading the collection state,
checking the MinerU server, counting pages, scanning the caches.

Then, in a terminal with several attachments to index, there is one bar per
stage and an overall bar:

```text
 extract [=====>                  ]     41/183   pages        Diffusion models fo… (22 p) parsing 1m 12s, Neural radiance… (~31 p) queued
  enrich [===========>            ]     88/190   chunks       Structured illumin… (13 p)
   embed [===========>            ]    159/319   chunks       08 - Structured il… (13 p), 05 - An LED-Based… (22 p), +2 more
   write [==========>             ]      3/7     attachments  11 - Inferring the… (8 p)
 overall [======>                 ]     26/91    pages        28.0s elapsed, about 1m 09s left
```

Each stage bar lists up to three attachments it is working on, with their page
counts (`~` marks an estimate), and `+N more`. The overall bar counts pages,
not attachments, because a 40-page paper is far more work than a 4-page one. A
page count is read from the local PDF, from the cached MinerU result, or
estimated from the file size (about 100 KB per page) until MinerU reports the
real one. One result line per attachment scrolls above the bars, in the order
attachments finish, and a table of the counts and the total time ends the run.

### How progress and time left are estimated

With one attachment to index, there are no page bars: its pages would only jump
from 0 to all at the end. A spinner names what it is doing and for how long,
for example `Thesis (~300 p): parsing in MinerU for 1m 12s`, then
`embedding 20/80` and `writing`.

With several, an attachment's pages advance on the overall bar as it moves
through the stages, rather than all at once when it is written. It counts its
pages times its weighted progress through extraction, enrichment, embedding and
writing. Only what the run has measured is used:

- Each stage weighs its share of the time per page measured in the run. An
  attachment in flight counts once every stage it goes through has finished on
  some attachment; until then only finished attachments count.
- A stage an attachment skips counts as done: a cached MinerU result skips
  extraction, and enrichment is skipped when it is off.
- Within enrichment, embedding and writing, the progress is the share of the
  attachment's requests, chunks and writes done.
- MinerU reports no progress within a document, so an extraction counts when
  its result arrives. The extraction stage lists each document as `queued` or
  with how long MinerU has been parsing it (`parsing 1m 12s`); time spent
  uploading or waiting in MinerU's queue is not counted.

Until some work has completed, the time left reads `no estimate until a
document completes`. After that it is the larger of what the extraction stage
still needs at its current rate and what the whole run needs at its overall
rate; the pages credited for skipped stages took no time, so they do not count
towards the rate. When the measured shares change, the bar holds its position
rather than move back.

Piped or redirected, stderr gets the same header, result lines and summary as
plain lines without control sequences:

```text
laboro index sync
  configuration  /Users/me/.config/laboro/config.toml
  ...
index: Structured illumination microscopy [ABCD1234] main: reindex 42 points; small: index 57 points (8.1s)
index: main: 1 document points written
index: summary: indexed=1 reindexed=1 updated-metadata=0 unchanged=72 skipped=4 documents=1 deleted=0 failed=0 refused-deletions=0
index: spent main › body › qwen3: 2 requests, 9.1K tokens, $0.00018
```

The exit status is non-zero if any attachment failed. Text output rounds
numbers to readable units (`1.3K tokens`, `19.5 MiB`, `80%`, `$0.0016`); the
`key=value` summary line and every `--json` output keep exact values. Titles,
labels and outcomes are styled on a terminal only; `NO_COLOR` turns colours off
and `CLICOLOR_FORCE=1` keeps them when piped. Only errors are logged by default; `RUST_LOG` raises the level (for example
`RUST_LOG=laboro=debug`), and log lines print above the bars.

## Concurrency

Indexing mostly waits on remote services: the MinerU server parses, the
embedding endpoint embeds, the chat endpoint enriches. Laboro therefore works on
many attachments at once, in two lanes:

- **Extraction runs ahead.** Up to `[mineru].concurrency` MinerU tasks are in
  flight at any time, in plan order. Results go straight to the cache, so the
  MinerU server never waits for chunking, enrichment, embedding or Qdrant: it
  works through the whole queue at its own pace.
- **Processing follows.** Every attachment whose result is cached (from before,
  or just extracted) is chunked, enriched, embedded and written, up to 16
  attachments at a time. Their requests share one limit per service:
  `[embeddings.NAME].concurrency` requests in flight per endpoint and
  `[enrichment].concurrency` in total, however many attachments and indexes are
  in progress.

The summary counts are per attachment and index. The guarantees of a
sequential run hold: an attachment is written to Qdrant only after all its
chunks are embedded for every index, and its stale points are removed right
after; one attachment's failure does not stop the others; deletions of removed
attachments (`sync --all`) happen after every attachment is done; and the
summary counts are the same. Ctrl-C stops everything except an attachment that
is already being written, which finishes its write.

The `concurrency` settings (1–64) change only speed, never results, so changing
them does not re-index anything.

| Setting | Default | Raise it when |
|---|---|---|
| `[mineru].concurrency` | 2 | the MinerU server runs tasks in parallel (several GPUs, or a GPU with memory to spare) |
| `[embeddings.NAME].concurrency` | 4 | the endpoint is a hosted provider; keep it within the provider's rate limit |
| `[enrichment].concurrency` | 4 | the chat endpoint is a hosted provider; a local Ollama may serve fewer requests per model at a time (see `OLLAMA_NUM_PARALLEL`) |

!!! tip "Renting a GPU for MinerU"

    MinerU is the only stage that needs the GPU, and its results are cached
    under `<cache_dir>/mineru`. To keep the rental short:

    1. Start the MinerU server on the GPU machine and point `[mineru].base_url`
       at it.
    2. Run `laboro index extract --all`. It needs neither the embedding
       endpoint nor Qdrant, so nothing else slows it down; the extract bar
       shows the pages left and the time left.
    3. Stop the GPU server.
    4. Run `laboro index sync --all`. Every PDF is now cached, so it needs only
       the embedding (and enrichment) endpoint and Qdrant.

    `index sync` on its own also keeps the GPU busy, because extraction runs
    ahead of everything else, but the GPU then stays rented until the slowest
    remaining stage is done with the last attachment. Raise
    `[mineru].concurrency` until the server is fully used, without running out
    of GPU memory.

## `index status`

`index status` takes the sync selectors (default `--all`) and answers "is my
index in order?" without changing anything: it never contacts MinerU or the
embedding endpoint, writes nothing and takes no lock. It reports:

- the configuration file, the indexes and the retrieval profiles;
- Qdrant's version and, per index, the collection's point count and whether
  its vectors match the configuration (a mismatch names the vector and says to
  run `index rebuild --index NAME`);
- per index, the PDF attachments in scope that are up to date (with their
  share), need re-indexing, a metadata update or indexing, or are skipped, and,
  with `--all`, the indexed attachments no longer in the library; and the
  document points up to date and to write;
- per index, what its points cost to make and an estimate for the rest (see
  [Costs](#costs));
- the size of the MinerU, enrichment, embedding and translator caches.

A service that cannot be reached is reported in its section, the rest of the
report still prints, and the exit status is non-zero. `--json` prints the
report as JSON on stdout.

## `index eval`

`index eval` measures how well retrieval profiles find the passages you
expect. It runs each query of a TOML file through the same search path as
`zotero_semantic_search` and reports, per profile, recall@1/5/10/20, MRR,
nDCG@10, the mean and 95th-percentile query latency, recall@10 per kind, and
each query's rank, side by side, and what each profile spent on query
embeddings and reranking. It takes no lock and writes nothing but its lines of
the [usage log](#the-usage-log).

```bash
laboro index eval --queries my-queries.toml                                   # [retrieval].default
laboro index eval --queries my-queries.toml --profile hybrid --profile notation
laboro index eval --queries my-queries.toml --all-profiles --limit 50 --json  # {profile: report}
```

A query file lists questions with the item or attachment and the pages that
answer them:

```toml
[[query]]
text = "How is the phase of the illumination pattern estimated?"
attachment_key = "ABCD1234"   # or item_key
pages = [3]                   # 1-based; a hit on any of these pages counts
contains = "phase"            # optional substring the passage must contain
kind = "equation"             # optional label; recall@10 is reported per kind

[[query]]
text = "What is the boiling point of tungsten?"
answer = false                # the library holds no answer: no item, attachment or pages
```

A chunk hit matches a query when it is from the same item or attachment, its
pages intersect `pages`, and its text contains `contains` (case and whitespace
ignored) when given. A document hit matches when it is the query's item (for a query that names an
attachment, the parent item the index records for it), so a paper-level profile is scored on finding the right
paper, not the passage. The rank of the first matching hit is the query's rank;
`--limit` (default 20) is the number of hits retrieved and the largest rank that
counts.

- **recall@k** is the share of answerable queries whose rank is *k* or better.
- **MRR** (mean reciprocal rank) averages 1/rank over the answerable queries,
  counting a miss as 0: 1.0 means every answer was the first hit.
- **nDCG@10** averages 1/log2(1 + rank) over the answerable queries, counting a
  rank above 10 or a miss as 0. With one relevant answer per query, it rewards rank 1
  fully, rank 2 with 0.63 and rank 10 with 0.29.
- **latency** is the wall time of each query, embedding, fusion and rerank
  included; the 95th percentile is the nearest rank.
- **empty answerable** counts the answerable queries that returned no hits,
  because a [relevance threshold](search.md#relevance-threshold) dropped them
  all; they are misses in recall, MRR and nDCG. The query's rank shows `empty`.
- **abstained** counts the `answer = false` queries that correctly returned no
  hits. A threshold is well chosen when it abstains on most unanswerable
  queries and empties few answerable ones.

To compare setups, define them as indexes or vectors of one configuration file
and as profiles over them, and run `index eval --all-profiles`. The [Benchmarks](benchmarks.md#retrieval) page shows
the evaluation that chose Laboro's defaults.

## Costs

Embedding, enrichment and rerank endpoints report how many tokens each request
used (and rerank endpoints how many searches); OpenRouter also reports what it
charged. Laboro records these quantities and prices them with the prices you
configure, in US dollars:

```toml
[embeddings.qwen3]
price_per_million_tokens = 0.02

[enrichment]
price_per_million_input_tokens = 0.10
price_per_million_output_tokens = 0.40
price_per_million_cached_input_tokens = 0.025   # default: the input price
price_per_million_cache_write_tokens = 0.125    # default: the input price

[rerankers.cohere]
price_per_thousand_searches = 2.0   # providers bill searches or tokens; set either or both
price_per_million_tokens = 0.05
```

Chat providers report the prompt tokens they read from their prompt cache
(`usage.prompt_tokens_details.cached_tokens`) and, for explicit caching
(OpenRouter), those they wrote to it (`cache_write_tokens`). Both are parts of
the prompt tokens: Laboro records them with the rest and prices them at the
cached and cache-write prices, which default to the input price, so nothing
changes until you set them. Reports show them next to the input tokens when
there are any, e.g. `47.9K in (12K cached), 15.5K out`.

Without a price, reports show the tokens and an `unknown` cost. A cost the
provider reported is used as is and marked `(reported)`. Prices are applied when
a report runs, so changing one re-prices everything already recorded, and it
never re-indexes. A price applies only to usage of the model its endpoint names
now. MinerU's parsing is not costed.

Two numbers are kept apart:

- **Spent** is what a run requested from providers. `index sync` and `index
  rebuild` end with it, by index › vector › endpoint and enrichment per index;
  `index search` and `index eval` by profile › query embedding or reranker.
  Cache hits spend nothing, so a rebuild from the caches spends nothing.
- **Index cost** is what an index's points cost to make, whoever paid for it.
  Every point records the usage that produced it in `index.usage` (a batch's
  tokens are split over its texts by length), and the caches keep the usage of
  their entries, so a point served from a cache still records it.

`index status` sums `index.usage` per index and vector, divides it by the pages
of the indexed PDFs, and estimates the PDFs in scope that are not indexed or
due for re-indexing from their page counts (document vectors per document to
write). From the test library, with fictional prices:

```text
Index cost
  u › body › qwen3             101K tokens in 319 points, $0.002; 1.1K tokens per page
    estimate                   16.7K tokens, $0.00033 for 15 pages
  u › paper › qwen3            1.1K tokens in 7 points, $0.000022; 159 tokens per document
    estimate                   1.9K tokens, $0.000038 for 12 documents
  u › enrichment › gemma4:e2b  47.9K in, 15.5K out tokens in 28 points, $0.011; 526 in, 171 out per page
    estimate                   7.9K in, 2.6K out tokens, $0.0018 for 15 pages
  u cost                       $0.013 for 7 PDFs (91 pages)
  u to index                   1 PDF (15 pages), 12 documents: $0.0022
```

The estimate is a rate, not a forecast: enrichment in particular depends on
how many chunks hold its targets (in the run above, the next four PDFs needed
about twice the enrichment tokens per page). It counts re-indexing that the
caches may serve, and with nothing indexed yet it is unavailable. Points
without `index.usage` make the index's cost `unknown`. Usage recording came
with a new payload version, so the first sync after upgrading from a version
without it re-indexes every attachment, and embedding and enrichment cache
entries written before it have no usage and are computed again once.

### The usage log

Every run that sends model requests (`sync`, `rebuild`, `index search`,
`index eval` and the MCP server's `zotero_semantic_search`) appends one JSON
line per endpoint to `<cache_dir>/usage.jsonl`, with the time, command, tool,
profile, index, vector, endpoint, model, requests, tokens and any reported
cost; never query or document text, URLs or keys. `[usage].log = false` turns
it off; a log that cannot be written only warns.

`laboro usage` sums the log, by index › vector › endpoint for indexing, by
profile › endpoint for searches, and per endpoint, with today's prices:

```bash
laboro usage                          # everything in the log
laboro usage --since 2026-12-01       # a date (midnight UTC) or an RFC 3339 time
laboro usage --json                   # the same totals as JSON
```

```text
╭─────────────────┬──────────┬────────┬────────────╮
│ searching       ┆ requests ┆ tokens ┆       cost │
╞═════════════════╪══════════╪════════╪════════════╡
│ dense           ┆          ┆        ┆ $0.0000018 │
│   query › qwen3 ┆        3 ┆     88 ┆ $0.0000018 │
│ hybrid          ┆          ┆        ┆ $0.0000023 │
│   query › qwen3 ┆        4 ┆    114 ┆ $0.0000023 │
│ total           ┆          ┆        ┆  $0.000004 │
╰─────────────────┴──────────┴────────┴────────────╯
```
