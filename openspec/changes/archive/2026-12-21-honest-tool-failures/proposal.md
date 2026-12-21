## Why

Parallel searches made the reranker answer 429. Two quick retries were not enough, and the failure went back as a JSON-RPC protocol error, which clients may not show the model, so the agent saw no results. A reranker key missing from the server's environment disabled all of semantic search, and the instructions then said it was not configured.

## What Changes

- Embedding, rerank and enrichment requests retry transport errors, 429 and 5xx up to five times with capped exponential backoff and full jitter, honouring `Retry-After` up to a minute. The policy is shared with the Zotero client.
- Every failure of a known tool is a tool result with `isError`; an unknown tool stays a protocol error.
- A rate-limited search says the provider rate-limited it and that it would have run otherwise.
- A missing API key variable leaves out only the profiles that need it. The instructions and the search error name the variable and say the user has to fix it.

## Impact

- `src/retry.rs` (new); `src/zotero/client.rs` uses it; `src/semantic/{embedding,rerank,enrich,search}.rs`; `src/delivery/mcp/{server,tools,resources}.rs`.
- `docs/troubleshooting.md`.
