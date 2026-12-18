## Context

OpenAI-compatible endpoints report `usage.prompt_tokens` (embeddings) and `usage.prompt_tokens`/`completion_tokens` (chat), checked against Ollama, which reports both. They do not report prices; OpenRouter adds `usage.cost`. Cohere-style rerank endpoints report `meta.billed_units.search_units` (Cohere) or `usage.total_tokens` (Jina, Voyage, llama.cpp). Index state lives only in Qdrant (no database), and the embedding and enrichment caches make re-indexing free, which hides what indexing actually cost.

## Decisions

### D1. Record quantities, price at report time

Calls record quantities (tokens, searches) and, when the provider sends one, its cost. Reports multiply quantities by the configured prices at the time they run, so a price change re-prices history, and a missing price shows tokens with cost "unknown" rather than zero. A provider-reported cost is used as is and marked as reported.

Price keys, all optional, non-negative numbers in the `[usage].currency` unit:
- `[embeddings.NAME].price_per_million_tokens`
- `[enrichment].price_per_million_input_tokens`, `price_per_million_output_tokens`
- `[rerankers.NAME].price_per_thousand_searches` and `price_per_million_tokens` (providers bill one or the other; both may be set). A rerank request without reported search units counts as one search.

`[usage]`: `currency` (display label, default `USD`), `log` (default `true`).

### D2. Usage per point, attributed proportionally

Providers report tokens per request, not per input. A batch's tokens are split over its inputs in proportion to their character length (largest-remainder rounding, so they sum to the reported total). Each point stores `index.usage`:

```json
{"vectors": {"body": {"tokens": 412}, "paper": {"tokens": 96}},
 "enrichment": {"input_tokens": 2100, "output_tokens": 64}}
```

Dense vectors only (BM25 is computed by Qdrant). Enrichment usage sits on the chunk it annotated. When a provider reports a cost, `cost` is stored next to `tokens` (proportional share). The endpoint is not stored: the vector names it through the configuration, and the fingerprint already changes when the endpoint does.

### D3. Caches keep usage

Embedding cache entries store the tokens (and cost, if reported) of the request share that produced them; enrichment cache entries store their input and output tokens. A cache hit writes the cached usage to the point, so `index.usage` always means "what this point cost to make", independent of what this run paid. The embedding cache format moves to a new directory version; entries without usage are not read. Usage that is unknown (a provider without `usage`) is stored as absent and reported as unknown.

### D4. Spend per run versus cost of the index

Two different numbers are reported and never mixed:
- **Spent**: what this run (or MCP call) actually requested from providers; cache hits spend nothing.
- **Index cost**: the sum of `index.usage` over an index's points; what the index cost to build, whoever paid.

### D5. Estimate by pages

`index status` scrolls `index.usage` with `chunk.pages` and the attachment key, and per index and dense vector computes tokens per page over indexed attachments (pages from the points' maximum page). The estimate for attachments not indexed or due for re-indexing is that rate times their page count (from the local PDF, as progress weighting already reads it; size-based fallback when unreadable). Document vectors are estimated per item (mean tokens per document point times documents to write). Enrichment is estimated per page the same way when enabled. With no indexed attachment yet, the estimate is absent rather than invented. Re-indexing that the caches will serve (same texts) still counts in the estimate: the estimate is of cost to make, and status cannot know which cache entries the new chunking will hit.

### D6. Usage log

`<cache_dir>/usage.jsonl`, one JSON object per line, appended with an exclusive open per write:

```json
{"at": "2026-12-18T10:00:00Z", "command": "mcp", "tool": "zotero_semantic_search", "profile": "hybrid",
 "index": "main", "kind": "embedding", "endpoint": "qwen3", "model": "qwen3-embedding:0.6b",
 "requests": 1, "tokens": 14, "cost": null}
```

One line per command run (or MCP call) per endpoint touched; `kind` is `embedding`, `rerank` or `enrichment` (`input_tokens`, `output_tokens`); rerank lines add `searches`. Never query text, document text, URLs with credentials, or keys. A failed write warns and never fails the command. `[usage].log = false` disables it. Eval logs one line per profile per endpoint with `command = "eval"`.

### D7. Hierarchies in reports

Indexing is grouped index → vector → endpoint (enrichment as its own row per index); searching is grouped profile → endpoint/reranker. `laboro usage [--since DATE] [--command C] [--json]` prints both groupings from the log, plus totals per endpoint across them.

### D8. Settled on contact with the code

- **Priced and charged quantities stay apart.** A tally keeps the quantities of responses without a provider cost (priced at report time) apart from those with one (their reported cost summed), so one report can mix both without double counting. The log writes them as separate lines, so a line's `cost` covers all of its requests or is `null`.
- **Prices follow the model.** A price applies to a logged line only when the configured endpoint still names the logged model; history from an earlier model of the same endpoint name shows its tokens with an unknown cost rather than the new model's price.
- **Log lines name the vector.** Indexing lines carry `vector` next to `index`, so `laboro usage` groups index › vector › endpoint like the run summaries. The enrichment endpoint is named `enrichment`.
- **Shared work is attributed once.** Indexes with the same chunking share enrichment; its spend is recorded under the first index of the group (the points of every index still record the usage). Dimension probes are spend without an index and are reported as their own group.
- **Cache formats.** Embedding cache entries move to `<cache_dir>/embeddings/v2/` (per vector: tokens, cost; unknown is stored as such). Enrichment entries become `{"output", "usage"}`; entries without `usage` are misses, so one re-enrichment refills them.
- **Status totals.** An index's recorded cost is unknown when it holds points but a part (a vector, enrichment) has no recorded usage, and points written before this change are counted and named. The estimate scales the recorded cost (tokens and provider cost alike) by pages, or documents for document vectors; enrichment points are counted per enriched chunk but estimated per page of all indexed attachments.
- **Search JSON.** `index search --json` changes from an array of hits to `{"hits": [...], "usage": {...}}`; `index eval --json` adds `usage` to each profile's report. A failed search (an error after the embedding request) writes no log line, since the error path carries no spend.
- **`laboro usage`** is a top-level command (it reads only the log, not any index), `--since` takes a date (midnight UTC) or an RFC 3339 time, and malformed lines are skipped and counted.
- **MinerU GPU time is not costed** (as proposed); the estimate covers model requests only.

## Risks

- Proportional attribution is an approximation per point; sums per attachment and per run are exact.
- Providers that report no usage (some self-hosted servers) leave tokens unknown; the reports say so.
- Prices change; the log keeps quantities, so totals follow the configured prices, and a provider-reported cost stays what was charged.
