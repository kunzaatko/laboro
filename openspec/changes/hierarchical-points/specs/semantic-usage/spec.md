## MODIFIED Requirements

### Requirement: Model calls SHALL report their usage
The embedding, enrichment and rerank clients SHALL return the usage each response reports: `usage.prompt_tokens` for embeddings, as image tokens when every input of the request was an image; `usage.prompt_tokens` and `usage.completion_tokens` for chat; `meta.billed_units.search_units`, `usage.search_units` or `usage.total_tokens` for rerank (one search per request when no units are reported); and `usage.cost` when present. A response without usage SHALL leave its quantities unknown.

#### Scenario: Provider cost
- **WHEN** an embedding response carries `usage.cost = 0.0004`
- **THEN** that cost is recorded and reported as provider-reported, instead of a cost computed from prices

#### Scenario: Image request
- **WHEN** a request of two figure images reports `usage.prompt_tokens = 716`
- **THEN** 716 image tokens are recorded and priced at the endpoint's `image` price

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
