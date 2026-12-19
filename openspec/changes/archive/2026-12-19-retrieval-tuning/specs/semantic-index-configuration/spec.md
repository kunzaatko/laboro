## ADDED Requirements

### Requirement: Rerank thresholds SHALL be configurable per reranker and profile
`[rerankers.NAME]` SHALL accept an optional finite `min_relevance`, and a profile's `rerank` table SHALL accept one that overrides it for that profile. `min_relevance` outside a `rerank` table or reranker SHALL fail loading. Thresholds SHALL NOT be part of any fingerprint.

#### Scenario: Threshold without rerank
- **WHEN** a profile without `rerank` sets `min_relevance`
- **THEN** loading fails, naming the key

### Requirement: RRF weights SHALL match the prefetches
`[retrieval.NAME].rrf_weights` SHALL be accepted only with `fusion = "rrf"`, SHALL hold one positive finite number per prefetch, and SHALL fail loading otherwise, naming the key.

#### Scenario: Wrong count
- **WHEN** a profile with two prefetches sets `rrf_weights = [1, 2, 3]`
- **THEN** loading fails, naming `rrf_weights`

### Requirement: Enrichment SHALL accept cache prices
`[enrichment]` SHALL accept optional non-negative `price_per_million_cached_input_tokens` and `price_per_million_cache_write_tokens` in US dollars, each defaulting to `price_per_million_input_tokens`. They SHALL NOT be part of any fingerprint.

#### Scenario: Only the input price
- **WHEN** `[enrichment]` sets only `price_per_million_input_tokens = 0.1`
- **THEN** cached and cache-write tokens are priced at 0.1 per million
