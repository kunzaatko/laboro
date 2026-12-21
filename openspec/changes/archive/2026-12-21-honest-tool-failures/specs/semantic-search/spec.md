## ADDED Requirements

### Requirement: Model requests SHALL back off when rate-limited
Embedding, rerank and enrichment requests SHALL retry transport errors, HTTP 429 and 5xx up to five times with capped exponential backoff and full jitter, waiting at least the response's `Retry-After`. A `Retry-After` over one minute SHALL fail the request at once. Other statuses SHALL fail at once.

#### Scenario: A burst of searches hits the reranker's limit
- **WHEN** the reranker answers 429 twice and then succeeds
- **THEN** the search returns its hits

#### Scenario: The limit persists
- **WHEN** the reranker answers 429 to all six attempts
- **THEN** the search fails with the rate limit named

### Requirement: A profile SHALL be unavailable only for what it needs
When an embedding endpoint's or reranker's `api_key_env` variable is not set, the profiles that use it SHALL be unavailable with that reason, and the other profiles SHALL run. Searching an unavailable profile SHALL fail with the reason before any request.

#### Scenario: The reranker key is missing
- **WHEN** the variable of the reranker of profile `reranked` is not set
- **THEN** `reranked` fails naming the variable, and a profile without a reranker searches
