## Why

Indexing is moving to remote services: MinerU on a rented GPU server, embeddings and enrichment from hosted model providers. Today `index sync` processes one attachment at a time, so each service waits for the others: the GPU idles while a paper is enriched and embedded, and the rented server costs money for that idle time. Most of the run is network waiting that could overlap.

Progress is also counted in attachments, but a 4-page note and a 300-page thesis are not the same amount of work, so the estimate is unreliable exactly when it matters (deciding how long to rent the GPU).

Separately, testing against a Zotero test profile while also using the personal library needs two configurations and two caches side by side, selected without editing files.

## What Changes

- **Environment overrides for directories.** `LABORO_CONFIG_DIR` selects the directory holding `config.toml` (only that directory is searched; `--config` still wins). `LABORO_CACHE_DIR` overrides `[storage].cache_dir` and the platform default.
- **Concurrent, pipelined indexing.** `extract`, `sync` and `rebuild` run attachments through a pipeline instead of one by one:
  - an extraction lane keeps up to `[mineru].concurrency` MinerU tasks in flight and runs ahead of the rest, so the GPU stays busy while earlier papers are enriched, embedded and written;
  - enrichment and embedding requests from all attachments share limits of `[enrichment].concurrency` and `[embedding].concurrency` requests in flight;
  - per-attachment guarantees are unchanged: nothing of an attachment is written until all its chunks are embedded, a failure fails only that attachment, and stale points are removed after the new ones are written.
- **Per-stage progress weighted by work.** On a terminal, one bar per stage: extract (pages), enrich (requests), embed (chunks), write (attachments), and an overall bar by pages with an estimate of the remaining time. Each stage lists the attachments in flight; result lines still scroll above. Page counts come from the PDFs before extraction and from the MinerU result for cached attachments.
- **Planning feedback.** `index status` and the planning phase of the index commands show which step they are on (Qdrant, listing the library, inspecting attachments n/N, caches), and planning runs Zotero lookups concurrently, so a large library no longer sits silent.
- **Configuration:** new keys `[mineru].concurrency` (default 2), `[embedding].concurrency` (default 4), `[enrichment].concurrency` (default 4). They do not affect fingerprints.

## Capabilities

### New Capabilities
- None.

### Modified Capabilities
- `semantic-index-configuration`: directory environment overrides; concurrency keys in `[mineru]`, `[embedding]` and `[enrichment]`.
- `semantic-index-sync`: concurrent pipeline, per-stage progress weighted by pages.

## Impact

- **Code:** `src/config/` (env overrides, new keys, sample), `src/semantic/sync.rs` and `extract.rs` (pipeline), a new `src/semantic/pipeline.rs` (lanes and limits), `src/semantic/progress.rs` (events carry the target and its weight), `src/delivery/output.rs` (multi-bar display), `src/semantic/{enrich,embedding}.rs` (shared request limits).
- **Dependencies:** a PDF reader for page counts (`lopdf`, metadata-only load), justified in the design.
- **Behaviour:** result lines arrive in completion order instead of plan order; the summary is unchanged.
