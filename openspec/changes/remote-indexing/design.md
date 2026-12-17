## Context

`sync::run` plans targets, then awaits `process()` for each target in turn: extract (cache or MinerU) → chunk → enrich (sequential chat requests) → embed (sequential batch requests) → write. `index extract` loops the same way. All services are reached over HTTP; only chunking is CPU work. The user will run MinerU on a rented remote GPU and use hosted embedding and enrichment providers, so the wall time is dominated by waiting, and GPU idle time costs money.

## Goals / Non-Goals

**Goals:** keep the MinerU server busy from the first to the last uncached PDF; overlap all remote waiting; bound load on each remote service by configuration; progress and estimates proportional to work; unchanged convergence, idempotency, failure isolation and deletion rules.

**Non-goals:** distributing work across machines; a persistent job queue (Qdrant stays the only index state); adaptive rate limiting beyond the existing retry policies; changing what is written.

## Decisions

### D1. Two lanes: extraction runs ahead, processing follows
- **Extraction lane.** All targets that need extraction, in plan order, run through `buffer_unordered([mineru].concurrency)`: download the PDF, run the MinerU task, publish the result ZIP to the cache. It emits only a small completion message (target index, success or error) on an unbounded channel. Because results go to the disk cache and messages are tiny, extraction is never held back by slower stages: the GPU works through the whole queue at its own pace.
- **Processing lane.** Each target that is cached or has just been extracted becomes a processing task: read `structured_content.json` from the cache, chunk (in `spawn_blocking`), enrich, embed, write. At most `DOCUMENTS_IN_FLIGHT` (internal constant, 16) processing tasks run at once, which bounds memory (chunks and vectors). Cached targets enter this lane immediately, so a sync of a mostly cached library starts embedding at once.
- `index extract` runs only the extraction lane.
- **Alternatives:** one task per attachment gated by service semaphores is simpler, but when processing tasks wait on slow enrichment they hold their slots and starve extraction, exactly the idle GPU we want to avoid. Fixed stage pools connected by bounded channels give backpressure from embedding into extraction, the same problem.

### D2. Shared request limits per remote service
- `Enricher` and `EmbeddingClient` own a `tokio::sync::Semaphore` sized by their `concurrency`. Every chat request and every embedding batch request acquires a permit, whichever attachment it belongs to. Within one attachment, enrichment requests run concurrently up to the limit (results keep their chunk order); embedding batches likewise.
- Retries (`RETRY_DELAYS`, `is_retryable`) are unchanged and happen inside a held permit, so a rate-limited provider is not hit harder.
- Qdrant writes run inside the processing task; Qdrant is local or cheap, so no separate limit.

### D3. Per-attachment guarantees
- An attachment's points are upserted only after all its chunks are embedded; then its stale points are deleted (`delete_stale`), as today. A failed extraction, empty extraction, enrichment or embedding failure fails that attachment only and writes nothing for it.
- Deletions of absent attachments (`sync --all`) still run after every target has finished.
- Ctrl-C cancels both lanes: in-flight requests are dropped, unfinished targets are reported as cancelled, nothing partial is written for them.
- The lock, the plan, fingerprints and the dry run are unchanged.

### D4. Work weights and estimates
- **Pages.** For each target that needs extraction, the page count is read from the local PDF during planning with `lopdf::Document::load_metadata` (reads the trailer and page tree, not the content; justified: counting pages of arbitrary PDFs with object and cross-reference streams by hand is error-prone). Web-only attachments without a local file, and PDFs that fail to parse, get an estimate from the file size (`ESTIMATED_BYTES_PER_PAGE`, 100 KB) that is replaced by the real count once MinerU's result is read. For cached targets the page count comes from the cached result.
- **Units per stage:** extract = pages; enrich = requests (known once a target is chunked, so the bar's total grows; before that the display shows the number of targets not yet chunked); embed = chunks; write = attachments.
- **Overall bar** = pages of targets that are written (or failed) over all pages; its estimate comes from the extraction rate while extraction is the bottleneck and from the overall page rate otherwise. Concretely: remaining time = the larger of the extract lane's remaining pages over its measured page rate and the remaining pages over the overall measured page rate.

### D5. Progress events and display
- `Progress` events carry a `TargetId` (index in the plan) so concurrent targets are told apart: `planned(&[TargetWeight])`, `started(id, label)`, `stage(id, stage)`, `advance(lane, units)`, `finished(id, line)`, `note(line)`. The trait stays object-safe and observation-only; `NoProgress` remains a complete implementation.
- The terminal renderer uses indicatif `MultiProgress` with one bar per lane plus the overall bar. Each lane bar's message lists up to three targets in flight (shortened titles and their size, e.g. `Optics notes (12 p)`), then `+N more`. Result lines are printed above the bars as now. Without a terminal, output stays line-oriented: result lines (in completion order) and the summary; no periodic progress lines.
- The header gains the concurrency settings: `mineru  https://gpu.example:8000, tier standard, 2 in flight`.

### D6. Directory environment overrides
- `LABORO_CONFIG_DIR`: when set and non-empty, discovery looks only at `$LABORO_CONFIG_DIR/config.toml` (absent file = defaults, as with discovery). `--config` still takes precedence. Relative values are resolved against the current directory.
- `LABORO_CACHE_DIR`: when set and non-empty, it is the cache directory, overriding `[storage].cache_dir` and the platform default, consistent with the existing environment overrides that beat file values.
- `config path` shows when a value came from the environment.

## Risks / Trade-offs

- **Ordering of output changes** (completion order). Acceptable; lines carry title and key, and the summary is unchanged.
- **Provider limits:** concurrency defaults (4) may exceed some free tiers; the retry policy absorbs short 429 bursts, and the keys let users lower them.
- **MinerU queueing:** a MinerU API server may process tasks one at a time internally; `concurrency = 2` still overlaps upload, polling and download with GPU work. Higher values help only if the server runs tasks in parallel.
- **Memory:** bounded by `DOCUMENTS_IN_FLIGHT`; the extraction lane holds no document data.
- **Estimates** are approximate (pages differ too), but proportional to work, unlike per-attachment counts.
