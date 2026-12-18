## ADDED Requirements

### Requirement: Chat usage SHALL separate cached prompt tokens
The enrichment client SHALL record `usage.prompt_tokens_details.cached_tokens` and `usage.prompt_tokens_details.cache_write_tokens` when a response reports them, as parts of the prompt tokens, in the usage tally, the point's `index.usage`, the enrichment cache and the usage log. Computed input cost SHALL price uncached, cached and written prompt tokens at their own prices; a provider-reported cost SHALL still be used as is.

#### Scenario: A cache hit
- **WHEN** an enrichment response reports 2,000 prompt tokens of which 1,500 cached, with input price 0.10 and cached price 0.025 per million
- **THEN** its input cost is 500 × 0.10 / 10^6 + 1,500 × 0.025 / 10^6 dollars

#### Scenario: A provider without cache reporting
- **WHEN** a response reports no prompt token details
- **THEN** every prompt token is priced at the input price
