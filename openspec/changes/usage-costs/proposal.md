## Why

Indexing a large library and searching it through hosted models costs money: embedding tokens, reranker searches and enrichment tokens. Laboro reports none of it, so there is no way to compare profiles by cost, to know what a library cost to index, or to predict what indexing the rest will cost before renting a GPU or paying a provider.

## What changes

- Every model call records its usage: tokens (input and output for chat), rerank searches, and the provider's own cost when the response carries one (OpenRouter's `usage.cost`).
- Prices are configured per endpoint: `[embeddings.NAME]`, `[rerankers.NAME]` and `[enrichment]` accept price keys; a new `[usage]` namespace sets the currency label and whether the usage log is written. Costs are computed from recorded tokens and current prices when reported; a provider-reported cost wins over the computed one.
- Points record the usage that produced them in `index.usage` (per dense vector, and enrichment), so Qdrant stays the only index state and `index status` can sum what an index cost and estimate the rest by pages. The embedding and enrichment caches keep the usage of each entry, so a cache hit still records what the point cost to make.
- An append-only usage log, `<cache_dir>/usage.jsonl`, records what each command run and each MCP tool call spent, by endpoint, index and profile, without query text.
- `index sync`, `index rebuild`, `index search` and `index eval` print what they spent; `index status` reports, per index, what is indexed cost and an estimate for the PDFs not indexed or due for re-indexing; a new `laboro usage` sums the log by endpoint and by profile.
- MinerU GPU time is not costed.

## Impact

- New capability `semantic-usage`; changes to `semantic-index-configuration` (namespaces, price keys), `semantic-point-payload` (`index.usage`) and `semantic-index-sync` (search writes its log line; status and summaries report usage).
- `PAYLOAD_VERSION` and the embedding cache format change: existing indexes are re-indexed on the next sync; old embedding cache entries are not read.
