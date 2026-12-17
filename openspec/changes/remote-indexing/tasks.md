## 1. Directory overrides

- [x] 1.1 `LABORO_CONFIG_DIR` in discovery and `LABORO_CACHE_DIR` in storage resolution, with precedence tests on injected environments; `config path` names environment sources.

## 2. Configuration

- [x] 2.1 Add `concurrency` to `[mineru]`, `[embedding]` and `[enrichment]` with ranges and defaults; keep them out of fingerprints (test); update `src/config/sample.toml`.

## 3. Pipeline

- [ ] 3.1 Page counts: read from local PDFs during planning (`lopdf` metadata load), from cached results, size-based estimate otherwise; tests with small fixture PDFs.
- [ ] 3.2 Shared request limits in `Enricher` and `EmbeddingClient` (semaphores; concurrent requests within one attachment keep chunk order); tests that the in-flight maximum is respected (httpmock with delays).
- [ ] 3.3 `semantic::pipeline`: the extraction lane (`buffer_unordered` by `[mineru].concurrency`, unbounded completion channel) and the processing lane (`DOCUMENTS_IN_FLIGHT`), used by `sync`, `rebuild` and `extract`; cancellation; deletions after all targets.
- [ ] 3.4 Tests: extraction keeps running while processing is blocked; per-attachment failure isolation; nothing written before all chunks are embedded; summary counts unchanged.

## 4. Progress

- [ ] 4.1 Progress events with target ids, weights and lane advances; `NoProgress` stays complete.
- [ ] 4.2 Multi-bar terminal display (lanes with in-flight targets, overall by pages with estimate); line output unchanged off a terminal; header shows concurrency.

- [ ] 4.3 Planning steps on a terminal for `status`, `sync`, `rebuild` and `extract` (spinner naming the step, inspected/total attachments); concurrent Zotero lookups during planning with a fixed bound (`PLANNING_CONCURRENCY`, 8).

## 5. Documentation

- [ ] 5.1 Docs site: the Concurrency section (how the lanes work, choosing concurrency for a remote GPU and hosted providers, `index extract` first to shorten GPU rental), the env overrides, and the progress display.
