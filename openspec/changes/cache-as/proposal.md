## Why

The provider (base URL) and the model name key the enrichment and embedding caches and the fingerprints. Switching to another name of the same model, such as a cheaper `:flex` tier, or between a local and a hosted copy, requests every output and re-indexes every attachment again, although the model is the same.

## What Changes

- `model` in `[models.NAME]`, `[embeddings.NAME]` and `[rerankers.NAME]` takes either an ID or `{ id = "ID", cache_as = "NAME" }`.
- With `cache_as`, the caches and fingerprints identify the model by that name alone (embeddings: and their dimensions), not by base URL, adapter and ID, so every endpoint with the same `cache_as` shares them. Requests, usage records and prices still use the ID.
- Rerank results are not cached, so a reranker's `cache_as` is rejected.

## Impact

- `src/config/{grammar,mod,profiles}.rs`, `src/semantic/{enrich,embedding}.rs`, `docs/configuration.md`.
- Specs: `semantic-point-payload` (enrichment cache key), `semantic-index-sync` (embedding cache key).
