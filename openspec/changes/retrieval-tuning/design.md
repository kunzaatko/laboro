## Decisions

### D1. Threshold: reranker default, profile override

`[rerankers.NAME].min_relevance` (optional number) is the default for every profile using that reranker; `rerank = { reranker, candidates, min_relevance }` overrides it for one profile. The threshold applies to the reranker's scores after reranking and before `limit`: hits scoring below it are dropped. It is not range-checked beyond being finite, because self-hosted rerankers (TEI, vLLM, llama.cpp) may return raw logits instead of 0–1 scores; that is also why the default belongs to the reranker. A threshold without `rerank` is a configuration error.

### D2. Empty results are answers

When the threshold removes every hit, the search succeeds with no hits and a summary naming the threshold ("no passage reached relevance 0.4 with profile X"), so a model can tell "nothing relevant" from a failure. The MCP result and `index search` show it.

### D3. Eval for thresholds

A query in the eval file may set `answer = false` (no relevant item in the library) instead of naming relevant items. Per profile, eval reports: empty results among answerable queries (relevant hits the threshold removed, counted against recall as before), and among unanswerable queries how many correctly returned nothing. Recall, MRR and nDCG are computed over answerable queries only.

### D4. Cached and cache-write tokens

Chat usage reads `usage.prompt_tokens_details.cached_tokens` and `usage.prompt_tokens_details.cache_write_tokens` (OpenRouter) when present; both are subsets of `prompt_tokens`. They are recorded in the tally, `index.usage`, the enrichment cache and the usage log. Input cost = (prompt − cached − written) × input price + cached × cached price + written × cache-write price; the cached and cache-write prices default to the input price, so nothing changes without them. A provider-reported cost still wins. Reports show cached tokens next to input tokens when there are any (`47.9K in (12K cached), 15.5K out`).

### D5. Weighted RRF

`rrf_weights = [3, 1]` on a profile with `fusion = "rrf"`: one positive finite number per prefetch, in prefetch order; any other count, a non-RRF fusion or a single prefetch is a configuration error. It compiles to Qdrant's `rrf` query with weights (Qdrant ≥ 1.17; the pinned server is 1.20.3). Without it the query is unchanged.

### D6. Not part of the index

None of these settings changes what is indexed, so no fingerprint changes and nothing is re-indexed. The usage payload gains optional fields; older points without them read as zero cached tokens.
