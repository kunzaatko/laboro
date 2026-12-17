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

`extract`, `sync` and `status` take selectors. They are repeatable and form a
union; `extract` and `sync` need at least one, `status` defaults to `--all`.

| Selector | Selects |
|---|---|
| `--all` | every PDF attachment in the configured library |
| `--collection NAME` | the items of the collection with exactly this name, including its subcollections |
| `--item KEY_OR_TITLE` | one item, by item key or by exact title |

```bash
laboro index sync --collection "Thesis" --collection "Reading group" --item ABCD1234
```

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
embedding model, the MinerU URL and tier, and whether enrichment is on.

In a terminal, a progress bar follows with done/total, elapsed time, ETA and the
current attachment's stage (`extract`, `chunk`, `enrich n/m`, `embed`,
`write`); one result line per attachment scrolls above it, and a table of the
counts and the total time ends the run. Piped or redirected, stderr gets the
same header, result lines and summary as plain lines without control sequences:

```text
laboro index sync
  configuration  /Users/me/.config/laboro/config.toml
  ...
index: reindex Structured illumination microscopy [ABCD1234] 42 chunks (8.1s)
index: summary: indexed=0 reindexed=1 updated-metadata=0 unchanged=36 skipped=2 deleted=0 failed=0 refused-deletions=0
```

The exit status is non-zero if any attachment failed. `NO_COLOR` turns colours
off. Only errors are logged by default; `RUST_LOG` raises the level (for example
`RUST_LOG=laboro=debug`), and log lines print above the progress bar.

!!! info "Concurrency"

    TODO: indexing will soon run the remote stages (MinerU, enrichment,
    embedding, Qdrant) of several attachments concurrently. This section will
    describe how and how to tune it.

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
