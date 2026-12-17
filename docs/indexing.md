---
icon: lucide/database
---

# Indexing

`laboro index` turns the PDF attachments of your Zotero library into points in
one Qdrant collection. Each attachment goes through these stages:

1. **extract**: MinerU parses the PDF; the result ZIP is cached in
   `<cache_dir>/mineru`, keyed by attachment, file checksum, tier and OCR mode;
2. **chunk**: the result is cut into chunks (see
   [Chunking and enrichment](chunking.md));
3. **enrich** (optional): a chat model annotates each chunk;
4. **embed**: the chunks are embedded by the OpenAI-compatible endpoint;
5. **write**: the points are written to Qdrant and the attachment's stale
   points are removed.

Only PDF attachments (`application/pdf`) are indexed.

## Commands

| Command | Does | Needs | Writes |
|---|---|---|---|
| `index extract` | parses PDFs into the cache only | Zotero, MinerU | cache |
| `index sync` | all five stages for the selected attachments | Zotero, MinerU, embedding endpoint, Qdrant (and the chat endpoint, with enrichment) | cache, Qdrant |
| `index rebuild` | deletes and recreates the collection, then syncs the whole library | as `sync` | cache, Qdrant |
| `index status` | reports configuration, Qdrant, coverage and caches | Zotero, Qdrant | nothing |
| `index eval` | measures retrieval for a query file | Qdrant, embedding endpoint (dense and hybrid) | nothing |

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

# Recreate the collection (for example after changing embedding dimensions) and re-sync.
laboro index rebuild

# Measure retrieval: recall@1/5/10/20 and MRR for a query file (read-only).
laboro index eval --queries my-queries.toml
```

`index extract` is useful to parse a library on a machine with a GPU, or
overnight, before the embedding endpoint and Qdrant are set up: a later `sync`
finds every PDF in the cache.

## Selectors

`extract`, `sync` and `status` take selectors, and so do `item enrich` and
`item list`. `--collection` and `--item` take one or more values each and are
repeatable; everything selected forms one union. `extract` and `sync` need at
least one selector, `status` and `item list` default to `--all`.

| Selector | Selects |
|---|---|
| `--all` | every PDF attachment in the configured library |
| `--collection NAME_OR_KEY...` | the items of collections given by key or exact name, including their subcollections |
| `--item KEY_OR_TITLE...` | items by item key or exact title |

```bash
laboro index sync --collection "Thesis" "Reading group" --item ABCD1234 EFGH5678
laboro index sync --item $(laboro item list --collection Thesis --json | jq -r '.[] | select(.itemType == "journalArticle") | .key')
```

A value holding several lines counts as one value per line, so a quoted
`"$(jq -r …)"` works too. A list flag takes the following words until the next
flag: in `item enrich`, put identifiers before `--item` or after `--`.

## Dry runs

`--dry-run` on `extract` and `sync` lists the targets and the action each would
get, and changes nothing. It reads Zotero, the cache directory and the
collection only: it never contacts MinerU or the embedding endpoint, writes
nothing to Qdrant and takes no lock.

`sync` classifies each attachment by comparing its fingerprint and its parent
item's metadata hash with what the collection holds:

| Action | Meaning |
|---|---|
| `index` | not in the collection yet |
| `reindex` | in the collection with a different fingerprint, e.g. after a configuration change: re-embed and replace its points |
| `update-metadata` | same content, but the parent item's metadata changed (or stale points are left over): the payload is updated without re-embedding |
| `unchanged` | nothing to do |
| `skip` | not an indexable PDF, or the file is unavailable |
| `delete` | indexed, but no longer in the library (`--all` only) |

## Convergence and failures

Sync is idempotent. Point IDs are derived from the library, the attachment, the
fingerprint and the chunk's position, so a rerun after any interruption rewrites
the same points and then deletes leftovers. If a sync is interrupted, or an
attachment failed, run the same command again: only what is not done yet is
redone, and parsed PDFs come from the cache.

A failed attachment does not stop the run; its existing points stay untouched,
and the exit status is non-zero. An attachment that yields no chunks at all
fails with a message naming the tier and OCR mode; that is usually a scanned PDF
with `ocr_mode = "txt"`, and `ocr_mode = "auto"` fixes it.

## Deletions and `--force`

Only an unscoped `index sync --all` deletes. It removes the points of
attachments that are in the collection but no longer in the library, and only
when the library listing is complete:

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

`extract`, `sync`, `rebuild` and `eval` start with a header on stderr naming the
configuration file, the Zotero library, the Qdrant URL and collection, the
embedding model, the MinerU URL and tier, whether enrichment is on, and how many
requests each service may have in flight.

While the commands plan (and while `index status` collects its report), a
spinner names the current step: connecting to Zotero, listing the library,
inspecting attachments n/N, connecting to Qdrant, reading the collection state,
checking the MinerU server, counting pages, scanning the caches.

Then, in a terminal, there is one bar per stage and an overall bar:

```text
 extract [=====>                  ]     41/183   pages        Diffusion models fo… (22 p), Neural radiance… (~31 p)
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
real one. The time left is the larger of what the extraction stage still needs
at its current rate and what the whole run needs at its overall rate. One
result line per attachment scrolls above the bars, in the order attachments
finish, and a table of the counts and the total time ends the run.

Piped or redirected, stderr gets the same header, result lines and summary as
plain lines without control sequences:

```text
laboro index sync
  configuration  /Users/me/.config/laboro/config.toml
  ...
index: reindex Structured illumination microscopy [ABCD1234] 42 chunks (8.1s)
index: summary: indexed=0 reindexed=1 updated-metadata=0 unchanged=36 skipped=2 deleted=0 failed=0 refused-deletions=0
```

The exit status is non-zero if any attachment failed. `NO_COLOR` turns colours
off. Only errors are logged by default; `RUST_LOG` raises the level (for example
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
  `[embedding].concurrency` and `[enrichment].concurrency` requests in flight in
  total, however many attachments are in progress.

The guarantees of a sequential run hold: an attachment is written to Qdrant
only after all its chunks are embedded, and its stale points are removed right
after; one attachment's failure does not stop the others; deletions of removed
attachments (`sync --all`) happen after every attachment is done; and the
summary counts are the same. Ctrl-C stops everything except an attachment that
is already being written, which finishes its write.

The `concurrency` settings (1–64) change only speed, never results, so changing
them does not re-index anything.

| Setting | Default | Raise it when |
|---|---|---|
| `[mineru].concurrency` | 2 | the MinerU server runs tasks in parallel (several GPUs, or a GPU with memory to spare) |
| `[embedding].concurrency` | 4 | the endpoint is a hosted provider; keep it within the provider's rate limit |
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

- the configuration file and the search mode;
- Qdrant's version, the collection's point count and vector size, and whether
  its `chunk.text` keyword index matches `[search]`;
- the PDF attachments in scope that are up to date (with their share), need
  re-indexing, a metadata update or indexing, or are skipped, and, with
  `--all`, the indexed attachments no longer in the library;
- the size of the MinerU and enrichment caches.

A service that cannot be reached is reported in its section, the rest of the
report still prints, and the exit status is non-zero. `--json` prints the
report as JSON on stdout.

## `index eval`

`index eval` measures how well search finds the passages you expect. It runs
each query of a TOML file through the same search path as
`zotero_semantic_search` and reports recall@1/5/10/20, MRR, recall@10 per kind,
and each query's rank. It takes no lock and writes nothing.

```bash
laboro index eval --queries my-queries.toml               # configured [search].mode
laboro index eval --queries my-queries.toml --mode dense  # dense | keyword | hybrid
laboro index eval --queries my-queries.toml --limit 50 --json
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
```

A hit matches a query when it is from the same item or attachment, its pages
intersect `pages`, and its text contains `contains` (case and whitespace
ignored) when given. The rank of the first matching hit is the query's rank;
`--limit` (default 20) is the number of hits retrieved and the largest rank that
counts.

- **recall@k** is the share of queries whose rank is *k* or better.
- **MRR** (mean reciprocal rank) averages 1/rank over all queries, counting a
  miss as 0: 1.0 means every answer was the first hit.

To compare setups, index the same library into two collections with two
configuration files and run `index eval` with each; `--mode` compares search
modes on one collection. The [Benchmarks](benchmarks.md#retrieval) page shows
the evaluation that chose Laboro's defaults.
