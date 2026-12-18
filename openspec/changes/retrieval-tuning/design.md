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

## Implementation notes

- D1: the threshold is resolved at load time onto the profile's rerank stage (profile value, else the reranker's). Hits are kept when their reranker score is at least the threshold. The rerank step is a free function in `semantic::search`, so the threshold is tested against an httpmock reranker.
- D2: the MCP summary reads "Found no hits matching '…': no passage reached relevance 0.4 with profile X"; `index search` prints the same sentence, and with `--json` adds a `summary` member only in that case. The message appears only when the threshold dropped at least one hit and none is left; an empty result for other reasons keeps the usual summary.
- D3: an `answer = false` query must not name `item_key`, `attachment_key`, `pages` or `contains` (loading fails). The report gains `empty: {answerable, answerable_empty, unanswerable, abstained}` and each query result `hits` (and `answer: false` when unanswerable); per-kind recall also covers answerable queries only. The table shows `empty` as the rank of a query that returned no hits, marks unanswerable queries `[no answer]`, and adds the rows `empty answerable` and (with unanswerable queries) `abstained`. The proposal's "how many relevant hits the threshold removed" is not reported: the search does not return the hits it dropped, and the empty-answerable count carries the same signal at query level.
- D4: the new counts are `cached_input_tokens` and `cache_write_tokens` in `index.usage.enrichment`, enrichment cache entries, usage log lines and `--json` usage entries, omitted when zero; absent fields read as zero, so `PAYLOAD_VERSION` and the fingerprints are unchanged. `index status` shows the cached part in its enrichment line too.
- D5: `Fusion::Rrf` carries `k` and `weights` and is sent as Qdrant's `Rrf { k, weights }` message (qdrant-client 1.20.0); the weighted query is checked live against Qdrant 1.20.3 in `live_bm25_vectors`.
