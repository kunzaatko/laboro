## 1. Configuration

- [x] 1.1 `min_relevance` on `[rerankers.NAME]` and in a profile's `rerank` table (override), `rrf_weights` on profiles, the two cache prices on `[enrichment]`; validation (D1, D4, D5); sample config.

## 2. Search

- [x] 2.1 Threshold after rerank; empty results with a summary naming the threshold in MCP and `index search` (D1, D2).
- [x] 2.2 Weighted RRF in the compiled Qdrant query (D5); a live Qdrant test where the live tests run.

## 3. Usage

- [x] 3.1 Cached and cache-write tokens in chat usage, tally, `index.usage`, the enrichment cache and the log; pricing and report text (D4).

## 4. Eval

- [x] 4.1 `answer = false` queries; empty-result and correct-abstention counts per profile; metrics over answerable queries (D3).

## 5. Documentation

- [x] 5.1 Configuration, search and costs pages; the point-schema resource if `index.usage` changes shape.
