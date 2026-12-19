## Why

Prices are spread over long, unit-bearing keys (`price_per_million_tokens`, `price_per_million_input_tokens`, `price_per_million_cached_input_tokens`, `price_per_thousand_searches`, …), up to four per endpoint. They are hard to read next to each other, easy to misspell and differ between namespaces for the same quantity.

## What Changes

- **BREAKING:** each priced endpoint takes one inline table `price` instead of the `price_per_*` keys: `[embeddings.NAME].price = { input = … }`, `[enrichment].price = { input = …, output = …, cached = …, cache_write = … }`, `[rerankers.NAME].price = { searches = …, input = … }`. Token prices are US dollars per million tokens, `searches` per thousand searches.
- The former `price_per_*` keys fail loading as unknown keys, with a hint naming the `price` table. There is no migration.
- Pricing itself is unchanged: an absent `price` (or an absent needed key) leaves the cost unknown, `cached` and `cache_write` default to `input`, and a provider-reported cost still wins.

## Capabilities

### Modified Capabilities

- `semantic-index-configuration`: prices are one `price` table per endpoint.
- `semantic-usage`: reports price with the endpoint's `price` table.

## Impact

`src/config/{grammar,profiles,mod}.rs`, doc comments in `src/semantic/{embedding,enrich,rerank}.rs`, the sample configuration and the configuration, indexing and search docs. Configurations using the former keys must be rewritten.
