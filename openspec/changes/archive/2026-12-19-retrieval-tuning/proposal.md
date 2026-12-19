## Why

Three gaps showed up while tuning retrieval and costs:

- Calibrated rerankers (Cohere, Jina, Voyage) return a relevance score per document, but a reranked profile always returns `limit` hits, however poor. A threshold lets a search return fewer hits, or none, when the library has no good answer, which is itself a useful signal to the model.
- Chat providers report cached prompt tokens (`usage.prompt_tokens_details.cached_tokens`) and, for explicit caching, written ones (`cache_write_tokens`), billed at their own rates. Enrichment prices every prompt token at the input price, so its cost is overstated on cache hits.
- Qdrant (since 1.17) weights the prefetches of a reciprocal rank fusion; profiles expose only `rrf_k`, so hybrid profiles cannot be tuned against the eval set.

## What Changes

- `[rerankers.NAME].min_relevance` sets a default threshold; a profile's `rerank` table overrides it (`min_relevance`), the way `[indexes.NAME].chunking` overrides `[chunking]`. Hits scoring below it are dropped after reranking; an empty result says that no passage reached the threshold.
- `index eval` reports per profile how many queries returned no hits and how many relevant hits the threshold removed; eval queries may be marked as having no answer in the library.
- Chat usage records cached and cache-write prompt tokens; `[enrichment]` accepts `price_per_million_cached_input_tokens` and `price_per_million_cache_write_tokens`, each defaulting to the input price.
- `[retrieval.NAME]` accepts `rrf_weights`, one positive number per prefetch, sent as Qdrant's weighted RRF.

## Capabilities

### Modified Capabilities

- `semantic-search`: threshold after rerank; weighted RRF.
- `semantic-index-configuration`: `min_relevance`, `rrf_weights`, cache prices.
- `semantic-usage`: cached and cache-write tokens.
- `semantic-index-sync`: eval reports for thresholds and no-answer queries.

## Impact

`src/config/`, `src/semantic/{rerank,search,qdrant,eval,usage,enrich}.rs`, the MCP search result text, docs (configuration, search, indexing costs). No re-indexing: none of the new settings is part of a fingerprint.
