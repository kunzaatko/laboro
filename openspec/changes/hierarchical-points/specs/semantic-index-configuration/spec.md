## ADDED Requirements

### Requirement: Vectors SHALL support element levels and image vectors
`[vectors.NAME].level` SHALL also accept `equation`, `figure` and `table`, and `type` SHALL also accept `image`. Element text vectors SHALL compose from `parts` (`content`, `description`; both by default; in the configured order) and `context` (`title`, `abstract`, `headings`, `preceding`: at most 300 characters before the element in its chunk, from the last sentence boundary); image vectors SHALL embed the element's image crop.

#### Scenario: Equation text vector
- **WHEN** an equation vector has `parts = ["description", "content"]` and `context = ["headings", "preceding"]`
- **THEN** each equation point stores the embedding of its headings, the sentence before it, its description and its LaTeX

#### Scenario: Bare LaTeX
- **WHEN** a dense equation vector has `parts = ["content"]`
- **THEN** loading fails, naming the vector and the missing `description`; a `bm25` vector with the same parts loads

#### Scenario: Figure image vector
- **WHEN** a vector has `type = "image"`, `level = "figure"` and an endpoint with image support
- **THEN** each figure point stores the embedding of its image crop

### Requirement: Chunk vectors MAY fold in element descriptions
A chunk-level vector MAY add `element_descriptions` to `context`, adding the descriptions of the chunk's elements to its context lines. `parts` SHALL be rejected on chunk and document levels, and `preceding` on every level but the element levels.

#### Scenario: Folded descriptions
- **WHEN** a chunk vector has `context = ["title", "headings", "element_descriptions"]` and the chunk holds an enriched equation
- **THEN** its text includes the equation's description

### Requirement: Endpoints SHALL declare image and vision input
An OpenAI-compatible URL says nothing about the model behind it, so `[embeddings.NAME]` SHALL accept `image` (default false: the endpoint also embeds images) and `[models.NAME]` SHALL accept `vision` (default false: the model reads images). A `type = "image"` vector on an endpoint without `image = true`, or `[enrichment.figures]` naming a model without `vision = true`, SHALL fail at load, naming both.

#### Scenario: Image vector on a text endpoint
- **WHEN** an `image` vector names `[embeddings.qwen3]`, which does not set `image = true`
- **THEN** loading fails, naming the vector and the endpoint

#### Scenario: Figures on a text model
- **WHEN** `[enrichment.figures]` names `[models.local]`, which does not set `vision = true`
- **THEN** loading fails, naming `enrichment.figures` and the model

### Requirement: Chat models SHALL be named
`[models.NAME]` SHALL describe one OpenAI-compatible `/chat/completions` model: `base_url` (default `http://localhost:11434/v1`), `model` (required), `api_key_env`, `vision`, `reasoning_effort` (optional, sent as is), `concurrency` (requests in flight to this model, 1–64, default 4), `timeout_seconds` (default 120) and `price` (`input`, `output`, `cached`, `cache_write` per million tokens; `cached` and `cache_write` default to `input`). Names SHALL be lowercase letters, digits, `-` and `_`.

#### Scenario: Missing model
- **WHEN** `[models.flash]` has no `model`
- **THEN** loading fails, naming `models.flash.model`

### Requirement: Enrichment SHALL be configured per target
`[enrichment.TARGET]`, `TARGET` from `context`, `equations`, `figures` and `tables`, SHALL enable that target with `model` (required, a `[models.NAME]`) and `window_chars` (the text given to the model; default 6,000 for `context`, 1,500 for the element targets). Without any target table, enrichment SHALL be disabled. Keys directly under `[enrichment]` SHALL fail loading.

#### Scenario: Undefined model
- **WHEN** `[enrichment.equations]` names `model = "missing"`
- **THEN** loading fails, naming `enrichment.equations.model` and the model

#### Scenario: Former flat keys
- **WHEN** `[enrichment]` sets `model = "gemma4:e2b"`
- **THEN** loading fails, naming the unknown key

## MODIFIED Requirements

### Requirement: Configuration SHALL use strict namespaces
The TOML configuration SHALL accept only `[zotero]`, `[storage]`, `[mcp]`, `[mineru]`, `[chunking]`, `[embeddings.*]`, `[vectors.*]`, `[indexes.*]`, `[models.*]`, `[enrichment.*]`, `[qdrant]`, `[rerankers.*]`, `[retrieval]` with `[retrieval.*]`, `[translator]` and `[usage]`, each rejecting unknown keys. The file location keeps its discovery rules and the global `--config` override.

#### Scenario: An unknown namespace or key is present
- **WHEN** the configuration contains `[search]`, `[embedding]`, `[providers.mineru]`, or an unknown key inside a known namespace
- **THEN** loading fails with an error naming the offending key

#### Scenario: Only Zotero is configured
- **WHEN** the configuration contains only `[zotero]`
- **THEN** the MCP server starts with Zotero tools, and `zotero_semantic_search` and `index sync` report that an index and a retrieval profile must be configured

#### Scenario: Namespaces with defaults
- **WHEN** `[mcp]`, `[mineru]`, `[chunking]`, `[qdrant]`, `[translator]` or `[usage]` is absent
- **THEN** it resolves entirely from built-in defaults; indexing and search are unavailable until an index and a profile are configured, and enrichment is disabled without an `[enrichment.TARGET]` table

### Requirement: Remote services SHALL have concurrency settings
`[mineru]` SHALL accept `concurrency` (MinerU tasks in flight, 1–64, default 2), each `[embeddings.NAME]` SHALL accept `concurrency` (requests in flight to that endpoint, 1–64, default 4) and each `[models.NAME]` SHALL accept `concurrency` (requests in flight to that model, 1–64, default 4). They only change scheduling, never what is written, so they SHALL NOT be fingerprint inputs.

#### Scenario: Raising concurrency
- **WHEN** an endpoint's `concurrency` changes from 4 to 16 and `index sync --all` runs
- **THEN** every attachment that was up to date is reported as unchanged

#### Scenario: Out of range
- **WHEN** `[mineru].concurrency = 0`
- **THEN** loading fails, naming `mineru.concurrency` and the accepted range

### Requirement: Model endpoints SHALL accept prices
`[embeddings.NAME]`, `[models.NAME]` and `[rerankers.NAME]` SHALL accept an optional inline table `price` of non-negative US dollars: `input` per million tokens; `image` per million image tokens (embeddings, default `input`); `output`, `cached` and `cache_write` per million tokens (chat models); `searches` per thousand searches (rerankers). Other keys SHALL fail loading. Prices SHALL NOT be part of any fingerprint.

#### Scenario: Negative price
- **WHEN** `price = { input = -1 }`
- **THEN** loading fails, naming the key

#### Scenario: Price change
- **WHEN** an endpoint's price changes between two syncs
- **THEN** nothing is re-indexed and reports use the new price

#### Scenario: Former price key
- **WHEN** `[embeddings.qwen3]` sets `price_per_million_tokens = 0.02`
- **THEN** loading fails, naming the unknown key

#### Scenario: Image price
- **WHEN** `[embeddings.cohere]` sets `price = { input = 0.08, image = 0.40 }` and a sync embeds one million image tokens
- **THEN** their cost is 0.40

### Requirement: Rerankers SHALL be named endpoints
`[rerankers.NAME]` SHALL declare `api`, `base_url`, `model`, optional `api_key_env` and `concurrency` (1–64, default 4). `api` SHALL be `cohere` (default; `model`, `query`, `documents`, `top_n` in, `results[].relevance_score` out) or `tei` (`query`, `texts` in, a bare array of `{index, score}` out), both at `POST {base_url}/rerank`. A profile's `rerank` SHALL name a reranker and MAY set `candidates` (1–1,000, default 50) and `text`.

#### Scenario: Undefined reranker
- **WHEN** a profile's rerank names `reranker = "missing"`
- **THEN** loading fails, naming the profile and the reranker

#### Scenario: Rerank text
- **WHEN** a profile sets `rerank.text = ["title", "headings", "element_descriptions", "text"]`
- **THEN** the reranker reads each candidate chunk's title, headings, the descriptions of its elements and its text, in that order; `abstract` is also accepted

#### Scenario: TEI response
- **WHEN** a reranker with `api = "tei"` answers `[{"index": 1, "score": 0.9}, {"index": 0, "score": 0.2}]`
- **THEN** the second candidate ranks first

## REMOVED Requirements

### Requirement: The enrichment namespace SHALL describe one OpenAI-compatible chat endpoint
**Reason**: Each target names its own chat model (`[models.NAME]`, `[enrichment.TARGET]`), so a target can use a vision model and another a small local one.
**Migration**: Move `base_url`, `model`, `api_key_env`, `timeout_seconds`, `concurrency` and `price` to a `[models.NAME]` table and add one `[enrichment.TARGET]` table with `model = "NAME"` per former entry of `targets`; the chunk-level `equations`, `tables` and `figures` targets become the element targets of the same names.

### Requirement: Enrichment SHALL accept cache prices
**Reason**: Prices of chat models are on `[models.NAME].price`, which keeps `cached` and `cache_write`.
**Migration**: Move `price` to the `[models.NAME]` table.
