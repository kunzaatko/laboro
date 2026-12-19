## MODIFIED Requirements

### Requirement: Model endpoints SHALL accept prices
`[embeddings.NAME]`, `[enrichment]` and `[rerankers.NAME]` SHALL accept an optional inline table `price` of non-negative numbers in US dollars: `input` per million tokens for each, `output`, `cached` and `cache_write` per million tokens for enrichment, `searches` per thousand searches for rerankers. Other keys in `price`, and the former `price_per_*` keys, SHALL fail loading. Prices SHALL NOT be part of any fingerprint.

#### Scenario: Negative price
- **WHEN** `price = { input = -1 }`
- **THEN** loading fails, naming the key

#### Scenario: Price change
- **WHEN** an endpoint's price changes between two syncs
- **THEN** nothing is re-indexed and reports use the new price

#### Scenario: Former price key
- **WHEN** `[embeddings.qwen3]` sets `price_per_million_tokens = 0.02`
- **THEN** loading fails, naming the key and the `price` table

### Requirement: Enrichment SHALL accept cache prices
`[enrichment].price` SHALL accept optional `cached` (prompt tokens read from the provider's cache) and `cache_write` (prompt tokens written to it), each defaulting to `input`. They SHALL NOT be part of any fingerprint.

#### Scenario: Only the input price
- **WHEN** `[enrichment]` sets only `price = { input = 0.1 }`
- **THEN** cached and cache-write tokens are priced at 0.1 per million
