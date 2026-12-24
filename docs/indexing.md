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

![laboro index sync on a collection of seven papers, played back 12 times faster](assets/demo/sync.gif){ .demo loading=lazy }

*The costs shown come from made-up prices: these models run locally, for free. Yours depend on your providers.*

| Command | Does | Needs | Writes |
|---|---|---|---|
| `index extract` | parses PDFs into the cache only | Zotero, MinerU | cache |
| `index sync` | all five stages for the selected attachments, in every index | Zotero, MinerU, embedding endpoints, Qdrant (and the chat endpoint, with enrichment) | cache, Qdrant |
| `index rebuild` | deletes and re-indexes the selected attachments and items, recreating a collection whose vectors changed | as `sync` | cache, Qdrant |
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

# Re-index one paper from scratch in every index; nothing else changes.
laboro index rebuild --item ABCD1234

# Recreate one index's collection (for example after adding a vector) and refill it.
laboro index rebuild --all --index main

# Measure retrieval profiles side by side for a query file (read-only).
laboro index eval --queries my-queries.toml --all-profiles

# One query, from the command line (read-only).
laboro index search "How is the illumination phase estimated?"
```

`index extract` is useful to parse a library on a machine with a GPU, or
overnight, before the embedding endpoint and Qdrant are set up: a later `sync`
finds every PDF in the cache.

![laboro index extract parsing a 28-page paper with MinerU](assets/demo/extract.gif){ .demo loading=lazy }

## Rebuilding

`index rebuild` takes the selectors of `sync` (at least one), `--dry-run`,
`--force` and `--index`. It re-indexes the selection from scratch, whatever its
fingerprints say, and reads each index's collection first to decide how:

- **missing**: it creates the collection and indexes the selection;
- **layout matches** the configuration: it rebuilds in place. Each selected
  attachment's points are deleted right before its new points are written, so
  one that fails keeps its old points, and the selected items' document points
  are rewritten. Points outside the selection stay as they are. With `--all`,
  attachments and items no longer in the library are deleted as by
  `sync --all`, with the same guard;
- **layout differs** (a vector added or removed, a changed dimension: the case
  in which `sync` refuses and points here): Qdrant cannot change a collection's
  vectors, so the collection is deleted and recreated, and everything outside
  the selection is lost.

Before a recreation, rebuild warns with the number of attachments and items
indexed outside the selection and the first titles. With `--collection` or
`--item`, it refuses to remove any of them without `--force`: it writes
nothing, exits non-zero and asks to add `--force` or widen the selection. With
`--all`, the ones outside are those no longer in the library, and the guard of
`sync --all` applies instead: only an incomplete listing, or more than half of
the indexed attachments or items (and more than 10), needs `--force`.

```text
~ recreate        main         collection laboro_main (layout differs: dense vector `paper` is missing)
warning: main: refused to recreate the collection, which would remove 40 attachments and 38 items outside the selection, among them "Structured illumination microscopy", "Neural radiance fields for view synthesis"
error: rebuild refused: recreating a collection would remove points outside the selection; add --force or widen the selection
```

`rebuild --dry-run` prints the same rows and warnings, then the plan of
`sync --dry-run`, and writes nothing; like other dry runs it takes no lock and
contacts neither MinerU nor an embedding endpoint. A refused recreation counts
in its `refused-deletions` and makes it exit non-zero.

A rebuild re-parses nothing and, thanks to the embedding cache
(`<cache_dir>/embeddings`, keyed by the model, its dimensions and the exact text), sends no
embedding request for texts embedded before: on the test library, a rebuild of
two indexes took 6 seconds instead of 2.5 minutes. While a collection is being
recreated, search finds only what is written so far. Before deleting or
recreating anything, a rebuild checks that MinerU answers when a selected PDF
is not in the extraction cache.

## Selectors

`extract`, `sync`, `rebuild` and `status` take selectors, and so do
`item enrich` and `item list`. `--collection` and `--item` take one or more
values each and are repeatable; everything selected forms one union. `extract`,
`sync` and `rebuild` need at least one selector, `status` and `item list`
default to `--all`.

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

`--dry-run` on `extract`, `sync` and `rebuild` lists the targets and the action
each would get in each index, and changes nothing. It reads Zotero, the cache directory and
the collections only: it never contacts MinerU or the embedding endpoint, writes
nothing to Qdrant and takes no lock.

`sync` classifies each attachment, per index, by comparing its fingerprint and
its parent item's metadata hash with what the index's collection holds:

| Action | Meaning |
|---|---|
| `index` | not in the collection yet |
| `reindex` | in the collection with a different fingerprint, e.g. after a configuration change: re-embed and replace its points (see [Outdated attachments](#outdated-attachments)) |
| `update-metadata` | same content, but the parent item's metadata changed (or stale points are left over): the payload is updated without re-embedding |
| `unchanged` | nothing to do |
| `skip` | not an indexable PDF, or the file is unavailable |
| `delete` | indexed, but in Zotero's trash or [excluded](#tags) (any selection), or no longer in the library (`--all` only) |

### Outdated attachments

`sync` re-indexes an outdated attachment only when everything comes from the
caches: the MinerU result, the enrichment outputs and the embeddings. If it
would need a request, it is **deferred**: its points stay, metadata edits are
applied, and the run reports how many were deferred. New attachments and
document points are always indexed.

`index status` estimates what the deferred attachments cost;
`sync --update` re-indexes them (within the selection, e.g.
`--update --collection Thesis`). `rebuild` always re-indexes its selection.

If an index's embedding model changed, old and new points would not be
comparable, so `sync` stops before writing and asks for `--update`. A
`cache_as` alias of the same model is not a change.

Document points are planned per index as well: how many items need their point
written (new, or with a changed fingerprint or metadata), how many are
unchanged, and, with `--all`, how many are no longer in the library.

Each row starts with a symbol, as in a diff: `+` something new (green on a
terminal), `~` a change (yellow), `-` a deletion (red), `=` nothing changes
(the whole row dim) and `!` a failure (red). Piped, the symbols stay and the
colours go; the totals line keeps its `key=value` form for scripts. On a
terminal, a title too long for the width is shortened with `…`; piped output
keeps it whole.

```text
+ index           main         Diffusion models for inverse problems [MNOP3456] (needs extraction)
~ reindex         main         Structured illumination microscopy [ABCD1234] content or settings changed
~ update-metadata main         Attention is all you need [IJKL9012] metadata changed
= unchanged       main         Neural radiance fields for view synthesis [EFGH5678]
= skip                         Supplementary data [YZAB3456] (not an indexable PDF or file unavailable)
- delete          main         Gaussian splatting [QRST7890] in trash
+ documents       main         2 to write, 0 with stale points, 17 unchanged
- delete          main         Gaussian splatting [UVWX1234] document, in trash
Totals (dry run): indexed=1 reindexed=1 updated-metadata=1 unchanged=1 skipped=1 documents=2 deleted=2 failed=0 refused-deletions=0
```

A `reindex` row says why: `embedding changed` (the index's embedding models
differ from its points') or `content or settings changed` (the PDF, its
extraction, chunking, enrichment or vectors); `update-metadata` says
`metadata changed` or `stale points`. A real run prints one row per attachment
in the same columns, with its point count or `ok` and the time taken, and the
same `delete` rows as it removes the points. The reason
is `in trash`, `excluded`, `not in library` (`--all` only) or, for a document
point, the same prefixed with `document,`, or `document, no longer qualifies`
(no title, or not a regular item).

`extract` uses the same columns: `+ extract` with the source and size
(`--dry-run`) or the chunk count and time taken, `= cached`, `= skip`,
`! unavailable`.

With `--json`, `extract`, `sync` and `rebuild` print one JSON object on stdout
instead, with or without `--dry-run`; rows and notes go to stderr. `sync` and
`rebuild` print `dry_run`, the `summary` counts (the names of the totals line,
with `_` for `-`) and the run's `usage`; `extract` prints its `targets` (dry run)
or `results`, and a `summary` with the counts of its totals line.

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

MinerU may parse one PDF for `[mineru].parse_timeout`: `per_page` seconds
(default 120) for each of its pages, at least `minimum` (default 600). The
clock starts when MinerU starts parsing the PDF, not while the PDF waits in its
queue, and the pages are the count the progress display shows (an estimate from
the file size when the PDF cannot be read). A parse that runs longer is
cancelled and the attachment fails. The defaults are generous for a CPU
server, which parses a text page in about 9 seconds and a scanned page slower;
lower them on a GPU server to catch a stuck parse sooner. MinerU has its own
per-file limit, `mineru-api --task-timeout` (default 1 hour), which also stops
the server's other parses; the `just` recipes set it to a day, so start a
server of your own with a high value too.

A request to MinerU that gets no answer, or only part of one (a refused or
dropped connection, a timeout, a response cut off), is sent again after 4
seconds. When 15 requests in a row get no answer, counted over every PDF in
flight, the server is taken to be gone: the PDFs being extracted and those not
started yet fail with `MinerU at URL stopped answering after 15 attempts`, and
the command exits non-zero. That is 30 seconds to a minute after a server that
refuses connections died; what was already written stays, and the next run
picks up the rest once the server is back.

## Deletions and `--force`

Only an unscoped `index sync --all` deletes (and `index rebuild`, see
[Rebuilding](#rebuilding)). It removes the points of
attachments and items that are in a collection but no longer in the library,
and only when the library listing is complete:

- an empty or failed listing deletes nothing;
- a deletion of more than half of the indexed attachments (and more than 10) is
  refused unless `--force` is given. The summary reports it as
  `refused-deletions`. A dry run with `--force` plans the deletions as the
  forced run makes them.

A sync with `--collection` or `--item` never deletes points of attachments
outside its scope.

## Tags

Tag an item or attachment `laboro-exclude` in Zotero to keep it out of every
index: it is not extracted or indexed, and any sync removes its points. On an
item, the tag covers its attachments.

With `[tags].states = true`, Laboro also tags each item with its state per
index, as `<state>:<index>`: `laboro-indexed:main`, `laboro-reindex:main`,
`laboro-stale-metadata:main`, `laboro-not-indexed:main` or `laboro-failed:main`.
An item with several PDFs gets the least finished state. A sync writes them
after its run for the items it selected; `index status --tag` writes the
pending states without indexing. Only tags that change are written, as
automatic tags, and an item's other tags are kept. Excluded items lose their
state tags. All names are set in [`[tags]`](configuration.md#sections).

## Progress output

`extract`, `sync`, `rebuild`, `eval` and `search` start with a header on stderr
naming the configuration file, the Zotero library, the Qdrant URL, the MinerU
URL and tier, whether enrichment is on, and how many requests each service
works on at once. Indexes and embedding endpoints are trees, one setting per
line, so that the header does not wrap; on a terminal, lines longer than its
width are cut:

```text
laboro index sync
  configuration  /Users/me/.config/laboro/config.toml
  zotero         library users/0, local API http://localhost:23119/api/
  qdrant         http://localhost:6334/
  indexes
  └─ main → laboro_main
     ├─ body      qwen3, context: title, headings
     └─ keywords  bm25 (english)
  embeddings
  └─ qwen3  qwen3-embedding:0.6b at http://localhost:11434/v1, batch 32, 4 at a time
  mineru         http://127.0.0.1:8000/, tier standard, 2 at a time
  enrichment     gemma4:e2b, 4 at a time
```

While the commands plan (and while `index status` collects its report), a
spinner names the current step: connecting to Zotero, listing the library,
inspecting attachments n/N, connecting to Qdrant, reading the collection state,
checking the MinerU server, counting pages, scanning the caches.

Then, in a terminal with several attachments to index, there is a bar per
working stage, an overall row and a line per attachment in flight:

```text
⠋ extract [==>                     ]      36/394 pages     ≈ 6m 22s left
⠋  enrich [=============>          ]      60/106 requests  ≈ 22.8s left
·   embed [========================]       60/60 chunks
  overall [==>                     ]     9%  54.6s elapsed, ≈ 9m 11s left
✓  54.0s  Structured illumination microscopy with unknown patterns…  14 p  extracted ✓, enriched ✓, embedded ✓
⠋  54.6s  Neural radiance fields for view synthesis [EFGH5678]  22 p  extracted ✓, enriching 20/66
⠋  24.6s  A thesis on phase retrieval [IJKL9012]  ≈ 300 p  extracting
⠋   3.1s  Spectral methods for imaging [QRST7890]  12 p  downloading
⠋   2.6s  Diffusion models for inverse problems [MNOP3456]  31 p  uploading
```

- The mark before a stage tells whether it has work in hand: a spinner while
  some of its units are queued or in flight, `·` while it waits for
  attachments to reach it, `✓` once none has work left for it. A finished
  stage ends with `took` and how long it ran, from its first unit's start to
  its last one's end.
- **extract** counts the pages extracted of the pages to extract, not
  attachments, because a 300-page thesis is far more work than a 10-page
  paper. A page count is read from the local PDF, from the cached MinerU
  result, or estimated from the file size (about 100 KB per page, `≈` marks
  it) until MinerU reports the real one.
- **enrich** counts the enrichment requests done and **embed** the chunks
  embedded, of all the run will need: those queued, plus those expected from
  attachments not chunked yet (their pages times the requests or chunks per
  page so far, marked `≈`). A request or chunk answered from a cache counts as
  done.
- After its counts, each bar shows its average rate (`12.3/s`, `6.5/min`):
  the units its service did, from its first start to its latest answer.
  Cache hits and idle time do not count. Then the cost of the stage's model
  requests so far (`$0.013`; `≥` when some have no price).
- Writing to Qdrant has no bar: an attachment's upsert and the deletion of its
  stale points take milliseconds.
- **overall** shows the elapsed time as a share of the estimated total time
  (elapsed ÷ (elapsed + time left)), the elapsed time and the time left.
- Below, each attachment in flight has a line in the order it was queued: a
  spinner, how long ago it was queued, its title in italics, its pages and its
  stages. Extraction shows its phase: `queued` until Laboro sends the PDF,
  `uploading` while it does, `queued` again while MinerU holds it in its
  queue, `extracting` while MinerU parses it, `downloading` while the result
  arrives, then `extracted ✓`, followed by `enriching 20/66` and
  `embedding 5/100`, each ending with ✓; their totals are final when the stage
  starts (every vector of every index). When the attachment is written, the
  spinner becomes ✓ (✗ when it failed), its clock stops, and the line fades
  and leaves the list. When the list is longer than the terminal, it ends
  with `+N more`.

With one attachment to index there are no bars: its pages would only jump from
0 to all at the end. Its line and the elapsed time show what it is doing.

Times share one format with `index status`: `12.3s`, `4m 05s`, `2h 03m`. The
display redraws every 100 ms, so clocks, spinners and waves move smoothly. One
result line per attachment
scrolls above the display, in the order attachments finish, and a table of the
counts and the total time ends the run.

A run with one stage has no overall row: its one bar carries the elapsed time
and the time left. `index extract` shows the extract bar and the attachment
lines:

```text
extract [======>                 ]      10/40 pages     20.0s elapsed, ≈ 1m 00s left
```

`index eval` shows a bar over the queries and the queries in flight with their
profile.

??? note "How the time left is estimated"

    Only what the run has measured is used; nothing is assumed from benchmarks or
    defaults. Until a stage has completed some work, its bar is a moving wave and
    it has no time left; likewise a queue that has received nothing yet. Until
    every running stage is measured, the overall row shows a wave and `no estimate
    yet`. Every run gets there: a stage that has only been answered from the caches,
    with no request sent, is taken to need no time; an embedding endpoint whose
    first request failed takes the stage's time per chunk; and a finished or failed
    attachment leaves the estimate.

    - **Extraction:** each attachment's three phases at MinerU are measured: the
      upload (bytes per second), the parse (pages, with MinerU's own parse time)
      and the download (bytes per second, and result bytes per page). Parsing is
      measured over the server's busy time, the union of the parse intervals: a
      server that parses two attachments at once counts those seconds once, so
      its seconds per page reflect how many it really parses at once.
      `[mineru].concurrency` is not used. The extraction time left is a timeline:
      MinerU parses everything not yet parsed at its measured rate (less what it
      has done on the attachments it is parsing), after the next upload when it
      holds nothing to parse; the last attachment to be uploaded parses alone; and
      the last download follows. When the uploads or downloads are slower than
      parsing, they set the time instead. Until each phase that still has work has
      been measured once (in practice: until the first result has been
      downloaded), there is no estimate. An attachment parsing for longer than its
      pages measure counts as due now. MinerU reports no progress within a
      document, so a document's pages count when its result arrives.
    - **Enrichment and embedding:** the working time per request or chunk, from the
      moment a request gets its slot of the service's limit to its answer, times
      the requests or chunks left in the run, divided by the chat models' `concurrency` or
      `[embeddings.NAME].concurrency`. Each embedding endpoint is measured on its
      own, at its own rate and limit, and the embedding time left is the sum over
      the endpoints. Time spent waiting in the queue, for example for the next attachment to be
      extracted, is not work. A batch's time is divided over its chunks. Cache
      hits count as done but not in the mean, so the estimate assumes the rest
      needs requests.
    - **Overall:** the stages form a pipeline. Extraction ends when its time left
      is up. Enrichment ends at the later of two times: when extraction ends plus
      the enrichment of the last attachment it extracts, and when all its work
      still to come is done at its rate. Its work still to come is what is queued
      plus, for the attachments not chunked yet, their pages times the requests
      per page measured so far. Embedding follows enrichment the same way, and the
      time left is the end of the last stage the run has. When extraction is the
      bottleneck, the time left is extraction's plus the enrichment and embedding
      of the last attachment.

    The time left is recomputed after every completion, so it moves; the
    percentage on the overall row never moves back.

Piped or redirected, stderr gets the same header, result lines and summary as
plain lines without control sequences:

```text
laboro index sync
  configuration  /Users/me/.config/laboro/config.toml
  ...
~ Structured illumination microscopy [ABCD1234] main: reindex 42 points; small: index 57 points (8.1s)
+ documents       main         1 point written
index: summary: indexed=1 reindexed=1 updated-metadata=0 unchanged=72 skipped=4 documents=1 deleted=0 failed=0 refused-deletions=0
index: spent main › body › qwen3: 2 requests, 9.1K tokens, $0.00018
```

The exit status is non-zero if any attachment failed. Text output rounds
numbers to readable units (`1.3K tokens`, `19.5 MiB`, `80%`, `$0.0016`); the
`key=value` summary line and every `--json` output keep exact values. Result
rows carry the change symbols of [dry runs](#dry-runs). Titles, labels,
outcomes and symbols are styled on a terminal only; `NO_COLOR` turns colours
off and `CLICOLOR_FORCE=1` keeps them when piped. `--color never` and
`--color always` override both.

Warnings, errors and notes share one form, a level marker and the message,
each on its own line; during a live display they print above the bars:

```text
warning: main: refused to delete 14 attachments; rerun with --force if intended
error: no Zotero item matches 'Missing title'
```

Only errors are logged by default. `-v` adds warnings, `-vv` info, `-vvv`
debug, `-vvvv` trace (other crates stay at warnings); `RUST_LOG` overrides.

`-q` keeps only errors, warnings, failed rows and stdout, for scripts:

```bash
laboro -q index sync --all || echo "some attachments failed"
```

## Concurrency

Indexing mostly waits on remote services: the MinerU server parses, the
embedding endpoint embeds, the chat endpoint enriches. Laboro therefore works on
many attachments at once, in two lanes:

- **Extraction runs ahead.** Up to `[mineru].concurrency` MinerU tasks are in
  flight at any time, in plan order. Results go straight to the cache, so the
  MinerU server never waits for chunking, enrichment, embedding or Qdrant: it
  works through the whole queue at its own pace. `[mineru].concurrency` only
  limits how many tasks Laboro sends; how many documents the server parses at
  once is the server's own `--concurrency` option (`mineru-api --concurrency
  N`, default 1; `just mineru-serve standard 2` or `just services-up standard
  2`). A server started without it parses one document at a time, whatever
  `[mineru].concurrency` says. Keep `[mineru].concurrency` at least the
  server's; one more keeps the next PDF uploaded and waiting in MinerU's queue.
- **Processing follows.** Every attachment whose result is cached (from before,
  or just extracted) is chunked, enriched, embedded and written, up to 16
  attachments at a time. Their requests share one limit per service:
  `[embeddings.NAME].concurrency` requests in flight per endpoint and
  `[models.NAME].concurrency` per chat model, however many attachments and
  indexes are in progress.

??? note "Same results as a sequential run"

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
| `[mineru].concurrency` | 2 | the MinerU server parses several documents at once (started with `--concurrency N`: several GPUs, or a GPU with memory to spare) |
| `[embeddings.NAME].concurrency` | 4 | the endpoint is a hosted provider; keep it within the provider's rate limit |
| `[models.NAME].concurrency` | 4 | the chat model is on a hosted provider; a local Ollama may serve fewer requests per model at a time (see `OLLAMA_NUM_PARALLEL`) |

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
    remaining stage is done with the last attachment. Raise the server's
    `--concurrency` until the GPU is fully used, without running out of GPU
    memory, and `[mineru].concurrency` with it.

??? note "One writing command at a time"

    One writing index command runs at a time. `extract`, `sync` and `rebuild`
    without `--dry-run` hold an advisory lock on `<cache_dir>/index.lock`; a
    second one fails at once with a clear message. Dry runs, `status`, `eval` and
    the MCP server take no lock, so you can search while a sync runs.

## `index status`

![laboro index status on the indexed collection](assets/demo/status.gif){ .demo loading=lazy }

*The costs shown come from made-up prices: these models run locally, for free. Yours depend on your providers.*

`index status` takes the sync selectors (default `--all`) and answers "is my
index in order?" without changing anything: it never contacts MinerU or the
embedding endpoint, writes nothing (except with `--tag`) and takes no lock. It reports:

- the configuration file, the indexes and the retrieval profiles;
- Qdrant's version and, per index, the collection's point count, the storage
  its vectors and payload take, and whether its layout matches the
  configuration: the named vectors with their sizes, distance and BM25
  modifier. A mismatch reads `layout differs (…)`, names the vector and says to
  run `index rebuild --all --index NAME`;
- per index, the PDF attachments in scope that are up to date (with their
  share), need re-indexing, a metadata update or indexing, or are skipped, and,
  with `--all`, the indexed attachments no longer in the library; and the
  document points up to date and to write;
- per index, what its points cost to make and an estimate for the rest (see
  [Costs](#costs));
- the size of the MinerU, enrichment, embedding and translator caches.

`--tag` also writes the [state tags](#tags) to Zotero; it is the only write
`index status` makes.

```text
Qdrant
  server      1.20.3
  dashboard   http://localhost:6333/dashboard
  index main  laboro_main 391 points, vectors 3.4 MiB, payload 988.1 KiB, layout matches config
```

Qdrant reports storage only through its REST API (`GET /telemetry`), while
Laboro otherwise speaks gRPC: `[qdrant].rest_url` sets the REST address and
defaults to the host of `[qdrant].url` on port 6333; the API key of
`[qdrant].api_key_env` goes to both. When the telemetry cannot be read, the
sizes show as unknown with the reason, and the report and exit status are
otherwise unaffected. The coverage counts are coloured like plan rows: to
index green, to re-index and metadata updates yellow, not in library red.

A service that cannot be reached is reported in its section, the rest of the
report still prints, and the exit status is non-zero. `--json` prints the
report as JSON on stdout.

## `index eval`

![laboro index eval of twelve queries on the seven papers, for two profiles](assets/demo/eval.gif){ .demo loading=lazy }

*The costs shown come from made-up prices: these models run locally, for free. Yours depend on your providers. The query file is [`docs/tapes/landmark-queries.toml`](https://github.com/kunzaatko/laboro/blob/trunk/docs/tapes/landmark-queries.toml).*

`index eval` measures how well retrieval profiles find the passages you
expect. It runs each query of a TOML file through the same search path as
`zotero_semantic_search` and reports, per profile, recall@1/5/10/20, MRR,
graded nDCG@10, the element share, the mean and 95th-percentile query latency,
recall@10 per kind, and each query's rank, side by side, and what each profile
spent on query embeddings and reranking. It takes no lock and writes nothing but its lines of
the [usage log](#the-usage-log).

```bash
laboro index eval --queries my-queries.toml                                   # [retrieval].default
laboro index eval --queries my-queries.toml --profile hybrid --profile notation
laboro index eval --queries my-queries.toml --all-profiles --limit 50 --json  # {profile: report}
laboro index eval --queries my-queries.toml --all-profiles --split test       # confirm on the held-out queries
```

A query file lists questions with the passages that answer them: the item or
attachment and the pages, written inline for the first passage and as
`[[query.relevant]]` tables for more:

```toml
[[query]]
text = "How is the phase of the illumination pattern estimated?"
attachment_key = "ABCD1234"   # or item_key
pages = [3]                   # 1-based; a hit on any of these pages counts
contains = "phase"            # optional substring the passage must contain
grade = 3                     # optional, 1 to 3 (default 1): how well the passage answers
kind = "equation"             # optional label; recall@10 is reported per kind
element = "equation 4"        # optional: the equation, figure or table that answers it
split = "dev"                 # optional, "dev" (default) or "test"

[[query.relevant]]            # another passage that answers it, less well
attachment_key = "ABCD1234"
pages = [7]
contains = "phase retrieval"
grade = 1

[[query]]
text = "What is the boiling point of tungsten?"
answer = false                # the library holds no answer: no passages or element
```

A chunk hit matches a passage when it is from the same item or attachment, its
pages intersect `pages`, and its text contains `contains` (case and whitespace
ignored) when given. A document hit matches when it is the passage's item (for a passage that names an
attachment, the parent item the index records for it), so a paper-level profile is scored on finding the right
paper, not the passage. The rank of the first hit that matches any of the
query's passages is the query's rank; `--limit` (default 20) is the number of
hits retrieved and the largest rank that counts.

`--split` selects the queries to run: `dev` (the default, and the split of a
query without `split`), `test` or `all`. Queries keep their position in the
file, so query 12 is query 12 in every split.

- **recall@k** is the share of answerable queries whose rank is *k* or better.
- **MRR** (mean reciprocal rank) averages 1/rank over the answerable queries,
  counting a miss as 0: 1.0 means every first relevant hit was the first hit.
- **nDCG@10** (normalised discounted cumulative gain) averages, over the
  answerable queries, the grades of the passages found in the first 10 hits,
  each divided by log2(1 + rank), relative to the best possible order of the
  query's passages. Each passage counts once, at its first hit. With one
  passage per query it rewards rank 1 fully, rank 2 with 0.63 and rank 10 with
  0.29; with graded passages it also rewards finding the best passage first.
- **element@10** is the share of the answerable queries with `element` whose
  element a relevant hit in the first 10 shows. It is reported only when a query names an
  element.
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
the evaluation that chose Laboro's defaults; [Evaluation](evaluation.md) explains
how to write a query set that tells setups apart.

## Costs

Embedding, enrichment and rerank endpoints report how many tokens each request
used (and rerank endpoints how many searches); OpenRouter also reports what it
charged. Laboro records these quantities and prices them with the prices you
configure, one `price` table per endpoint, in US dollars per million tokens
(`searches`: per thousand searches):

```toml
[embeddings.qwen3]
price = { input = 0.02 }

[embeddings.cohere]
price = { input = 0.08, image = 0.40 }     # image tokens of image vectors; image defaults to input

[models.flash]
# cached and cache_write default to input
price = { input = 0.10, output = 0.40, cached = 0.025, cache_write = 0.125 }

[rerankers.cohere]
price = { searches = 2.0, input = 0.05 }   # providers bill searches or tokens; set either or both
```

Chat providers report the prompt tokens they read from their prompt cache
(`usage.prompt_tokens_details.cached_tokens`) and, for explicit caching
(OpenRouter), those they wrote to it (`cache_write_tokens`). Both are parts of
the prompt tokens: Laboro records them with the rest and prices them at the
`cached` and `cache_write` prices, which default to `input`, so nothing
changes until you set them. Reports show them next to the input tokens when
there are any, e.g. `47.9K in (12K cached), 15.5K out`.

Without a `price` (or without the key a quantity needs), reports show the
tokens and an `unknown` cost. A cost the provider reported is used as is and
marked `(reported)`. Prices are applied when
a report runs, so changing one re-prices everything already recorded, and it
never re-indexes. A price applies only to usage of the model its endpoint names
now. MinerU's parsing is not costed.

Two numbers are kept apart:

- **Spent** is what a run requested from providers. `index sync` and `index
  rebuild` end with it, by index › vector › endpoint and enrichment target ›
  model per index;
  `index search` and `index eval` by profile › query embedding or reranker.
  Cache hits spend nothing, so a rebuild from the caches spends nothing.
- **Index cost** is what an index's points cost to make, whoever paid for it.
  Every point records the usage that produced it in `index.usage` (a batch's
  tokens are split over its texts by length), and the caches keep the usage of
  their entries, so a point served from a cache still records it.

`index status` sums `index.usage` per index and vector, divides it by the pages
of the indexed PDFs, and estimates the PDFs in scope that are not indexed or
due for re-indexing. A PDF whose MinerU result is cached is checked against the
caches: only the enrichment requests and texts without a cached answer count,
at the recorded rate per request or point. Other PDFs count by their pages,
document vectors per document to write. `all cached` means nothing is left to
pay for. Every estimated value is marked `≈`; recorded ones are not. From the
test library, with fictional prices:

```text
Index cost
  u › body › qwen3                     101K tokens in 319 points, $0.002; 1.1K tokens per page
    to index                           ≈ 16.7K tokens, ≈ $0.00033 for 15 pages
  u › paper › qwen3                    1.1K tokens in 7 points, $0.000022; 159 tokens per document
    to index                           ≈ 1.9K tokens, ≈ $0.000038 for 12 documents
  u › enrichment context › gemma4:e2b  47.9K in, 15.5K out tokens in 28 points, $0.011; 526 in, 171 out per page
    to index                           ≈ 7.9K in, ≈ 2.6K out tokens, ≈ $0.0018 for 15 pages
  u cost                               $0.013 for 7 PDFs (91 pages)
  u to index                           1 PDF (15 pages), 12 documents: ≈ $0.0022
```

A page count estimated from a file size is marked too: `(≈ 15 pages)`. Image
vectors count image tokens. A provider that reports only costs shows `tokens
not reported`, and its estimate is a cost per page.

The estimate is a rate, not a forecast: enrichment in particular depends on
how many chunks hold its targets (in the run above, the next four PDFs needed
about twice the enrichment tokens per page). With nothing indexed yet it is
unavailable. Points
without `index.usage` make the index's cost `unknown`. Usage recording came
with a new payload version, so the first sync after upgrading from a version
without it re-indexes every attachment, and embedding and enrichment cache
entries written before it have no usage and are computed again once.

### The usage log

![laboro usage after indexing and a search](assets/demo/usage.gif){ .demo loading=lazy }

*The costs shown come from made-up prices: these models run locally, for free. Yours depend on your providers.*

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
