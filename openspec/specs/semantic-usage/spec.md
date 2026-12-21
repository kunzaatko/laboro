# semantic-usage Specification

## Purpose

Record the model usage (tokens, rerank searches, provider-reported cost) that indexing and searching spend, price it in US dollars at report time, and report what runs spent, what indexes cost and what the rest of the library would cost to index. Usage is kept on points, in the caches and in an append-only log; none of it is index state.

## Requirements

### Requirement: Model calls SHALL report their usage
The embedding, enrichment and rerank clients SHALL return the usage each response reports: `usage.prompt_tokens` for embeddings, as image tokens when every input of the request was an image; `usage.prompt_tokens` and `usage.completion_tokens` for chat; `meta.billed_units.search_units`, `usage.search_units` or `usage.total_tokens` for rerank (one search per request when no units are reported); and `usage.cost` when present. A response without usage SHALL leave its quantities unknown.

#### Scenario: Provider cost
- **WHEN** an embedding response carries `usage.cost = 0.0004`
- **THEN** that cost is recorded and reported as provider-reported, instead of a cost computed from prices

#### Scenario: Image request
- **WHEN** a request of two figure images reports `usage.prompt_tokens = 716`
- **THEN** 716 image tokens are recorded and priced at the endpoint's `image` price

### Requirement: Costs SHALL be computed from configured prices at report time
A report SHALL price each recorded quantity with the endpoint's current `price` table when the endpoint still names the recorded model, use a provider-reported cost as is, and show the cost as unknown when a needed price is not configured. Costs SHALL be in US dollars, the unit every provider bills in.

#### Scenario: No price configured
- **WHEN** `[embeddings.qwen3]` has no `price`
- **THEN** reports show its tokens and an unknown cost

### Requirement: Caches SHALL keep the usage of their entries
Embedding cache entries SHALL store the tokens (and reported cost) of the request share that produced them, and enrichment cache entries their input and output tokens. Entries written before this change SHALL NOT be read.

#### Scenario: Rebuild from cache
- **WHEN** an index is rebuilt and every vector comes from the cache
- **THEN** no request is sent, the run's spend is zero, and every point records its usage

### Requirement: A usage log SHALL record spend
Unless `[usage].log` is false, every command run and MCP tool call that sends model requests SHALL append to `<cache_dir>/usage.jsonl` one JSON line per endpoint it used. A failed write SHALL warn and SHALL NOT fail the command or tool call.

#### Scenario: Line contents
- **WHEN** a line is written
- **THEN** it holds the time, command (and MCP tool), profile, index and vector where applicable, kind (`embedding`, `rerank`, `enrichment`), endpoint name, model, request count, tokens (input and output for enrichment), searches for rerank, and provider-reported cost
- **AND** it holds no query text, document text, keys or credentials

#### Scenario: MCP search
- **WHEN** the MCP server answers `zotero_semantic_search` with profile `hybrid`
- **THEN** one line records the query-embedding request with `command = "mcp"`, `tool = "zotero_semantic_search"`, `profile = "hybrid"` and its tokens

#### Scenario: Unwritable log
- **WHEN** the log cannot be written
- **THEN** the search still returns its hits and a warning is logged

### Requirement: Commands SHALL report their spend
`index sync`, `index rebuild`, `index search` and `index eval` SHALL print what they requested from providers, grouped for indexing by index, vector and endpoint (enrichment by index, target and model), and for searching by profile and endpoint or reranker: requests, tokens (image tokens apart) and cost. `--json` outputs SHALL carry the same as a `usage` object. Cache hits SHALL count as no spend.

#### Scenario: Sync summary
- **WHEN** a sync embeds 120 new chunks for `main` through `qwen3`, priced at 0.02 per million tokens
- **THEN** its summary shows the requests, tokens and cost for `main` › `body` › `qwen3`

#### Scenario: Enrichment per target
- **WHEN** a sync describes figures with `[models.flash]` and writes context notes with `[models.local]`
- **THEN** its summary shows `enrichment figures` › the flash model and `enrichment context` › the local model apart

#### Scenario: Eval
- **WHEN** `index eval --profile hybrid --profile reranked` runs
- **THEN** the report shows each profile's spend, including the reranker's searches

### Requirement: Status SHALL report index cost and estimate the rest
`index status` SHALL report per index, dense vector and enrichment target the recorded tokens and cost, the tokens per page, and an estimate for the PDFs in scope not indexed or due for re-indexing. A PDF with a cached MinerU result SHALL count only its enrichment requests and texts the caches lack, at the recorded rate per request or point; other PDFs count by pages, document vectors per document. With nothing indexed, the estimate is unavailable. Status SHALL send no model request.

#### Scenario: Partly indexed library
- **WHEN** `main` holds 100 indexed PDFs of 1,000 pages whose `body` usage totals 400,000 tokens, and 50 PDFs of 600 pages are not indexed
- **THEN** status reports 400 tokens per page for `body` and an estimate of 240,000 tokens and their cost for the rest

#### Scenario: Re-indexing served by the caches
- **WHEN** every PDF to re-index has a cached MinerU result and every enrichment answer and vector text it needs is cached
- **THEN** status estimates no tokens and no cost for them and shows them as all cached

### Requirement: The CLI SHALL sum the usage log
`laboro usage` SHALL sum the usage log, grouped by index and endpoint for indexing commands, by profile and endpoint for searches (CLI and MCP), and by endpoint overall, with `--since DATE` and `--json`. It SHALL read only the log.

#### Scenario: Month total
- **WHEN** `laboro usage --since 2026-12-01` runs
- **THEN** it prints the requests, tokens and costs since that date by profile, index and endpoint

### Requirement: Chat usage SHALL separate cached prompt tokens
The enrichment client SHALL record `usage.prompt_tokens_details.cached_tokens` and `usage.prompt_tokens_details.cache_write_tokens` when a response reports them, as parts of the prompt tokens, in the usage tally, the point's `index.usage`, the enrichment cache and the usage log. Computed input cost SHALL price uncached, cached and written prompt tokens at their own prices; a provider-reported cost SHALL still be used as is.

#### Scenario: A cache hit
- **WHEN** an enrichment response reports 2,000 prompt tokens of which 1,500 cached, with input price 0.10 and cached price 0.025 per million
- **THEN** its input cost is 500 × 0.10 / 10^6 + 1,500 × 0.025 / 10^6 dollars

#### Scenario: A provider without cache reporting
- **WHEN** a response reports no prompt token details
- **THEN** every prompt token is priced at the input price

### Requirement: Status SHALL report the tokens a vector's provider reported
`index status` SHALL count an image vector's image tokens as its tokens and label them as image tokens. A vector whose points record a cost but no tokens SHALL show that tokens were not reported, and its estimate SHALL scale the recorded cost without a token figure. An embedding response reporting 0 tokens SHALL count as reporting none.

#### Scenario: Image vector
- **WHEN** an image vector's points record 7,000 image tokens over 100 pages
- **THEN** status reports 7,000 image tokens and 70 image tokens per page, not 0 tokens

#### Scenario: Cost only
- **WHEN** a provider reports `usage.cost` but no tokens for a vector
- **THEN** status shows its cost with "tokens not reported" and estimates the rest by cost
