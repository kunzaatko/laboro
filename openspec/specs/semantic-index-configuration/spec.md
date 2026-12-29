# semantic-index-configuration Specification

## Purpose

Define the strict TOML configuration of Laboro: where the file and cache live, the Zotero, MinerU, Qdrant, translator and model endpoints, the vectors, indexes and retrieval profiles built from them, and the commands that print and locate it.

## Requirements

### Requirement: Configuration SHALL use strict namespaces
The TOML configuration SHALL accept only `[zotero]`, `[storage]`, `[mcp]`, `[mineru]`, `[chunking]`, `[embeddings.*]`, `[vectors.*]`, `[indexes.*]`, `[models.*]`, `[enrichment.*]`, `[qdrant]`, `[rerankers.*]`, `[retrieval]` with `[retrieval.*]`, `[translator]`, `[tags]` and `[usage]`, each rejecting unknown keys. The file location keeps its discovery rules and the global `--config` override.

#### Scenario: An unknown namespace or key is present
- **WHEN** the configuration contains `[search]`, `[embedding]`, `[providers.mineru]`, or an unknown key inside a known namespace
- **THEN** loading fails with an error naming the offending key

#### Scenario: Only Zotero is configured
- **WHEN** the configuration contains only `[zotero]`
- **THEN** the MCP server starts with Zotero tools, and `zotero_semantic_search` and `index sync` report that an index and a retrieval profile must be configured

#### Scenario: Namespaces with defaults
- **WHEN** `[mcp]`, `[mineru]`, `[chunking]`, `[qdrant]`, `[translator]`, `[tags]` or `[usage]` is absent
- **THEN** it resolves entirely from built-in defaults; indexing and search are unavailable until an index and a profile are configured, and enrichment is disabled without an `[enrichment.TARGET]` table

### Requirement: Storage SHALL default to platform directories
`[storage].cache_dir` SHALL be optional and default to `<platform cache directory>/laboro` (`~/Library/Caches/laboro` on macOS, `$XDG_CACHE_HOME/laboro` or `~/.cache/laboro` on Linux). A non-empty `LABORO_CACHE_DIR` environment variable SHALL override both. The cache directory holds the MinerU result ZIPs, the enrichment cache and the index lock file.

#### Scenario: No storage namespace
- **WHEN** `[storage]` is absent and `LABORO_CACHE_DIR` is unset
- **THEN** the platform cache directory for `laboro` is used and created on first write

#### Scenario: Cache directory from the environment
- **WHEN** `LABORO_CACHE_DIR=/tmp/laboro-test` is set and the file sets `[storage].cache_dir`
- **THEN** `/tmp/laboro-test` is the cache directory

### Requirement: The MinerU namespace SHALL describe a server
`[mineru]` SHALL accept the following keys:
- `url`: absolute URL, default `http://127.0.0.1:8000`.
- `api_key_env`: optional environment variable name.
- `tier`: one of `flash`, `basic`, `standard`, `advanced`, default `standard`.
- `ocr_mode`: `auto`, `txt` or `ocr`, default `auto`.
- `parse_timeout`: `{ per_page, minimum }` in positive seconds, default `{ per_page = 120, minimum = 600 }`.
- `poll_interval_ms`: default 1000.

There SHALL be no executable, argument passthrough, or uvx setting.

#### Scenario: Tier is invalid
- **WHEN** `tier = "fast"` is configured
- **THEN** loading fails, listing the accepted tiers

#### Scenario: Tier is absent
- **WHEN** `[mineru]` has no `tier`
- **THEN** tasks request the `standard` tier

#### Scenario: Only the per-page time is set
- **WHEN** `parse_timeout = { per_page = 30 }` is configured
- **THEN** a 100-page PDF may parse for 3000 s and a 10-page PDF for the default minimum of 600 s

### Requirement: The Qdrant namespace SHALL describe the server
`[qdrant]` SHALL accept `url` (gRPC URL, default `http://localhost:6334`), `rest_url` (REST URL for telemetry, default `url` on port 6333) and `api_key_env` (optional, used for both). Collections SHALL be named by `[indexes.NAME].collection`.

#### Scenario: Collection key
- **WHEN** `[qdrant]` contains `collection`
- **THEN** loading fails, naming the key

#### Scenario: Two experiments
- **WHEN** a user wants to compare two embedding models
- **THEN** they declare two indexes in one configuration file, each with its own collection and vectors

#### Scenario: REST address by default
- **WHEN** `[qdrant]` sets `url = "https://q.example:6334"` and no `rest_url`
- **THEN** the REST URL is `https://q.example:6333`

### Requirement: The chunking namespace SHALL tune the element policy and sizes
`[chunking]` SHALL accept the following keys:
- `drop`: a list of block type names. The default is `["header", "footer", "page_number", "aside_text", "index"]`.
- `bibliography`: `flag` or `drop`, default `flag`.
- `target_chars`: default 1600.
- `max_chars`: default 3200.
- `min_chars`: default 300.

The sizes SHALL satisfy `0 < min_chars < target_chars <= max_chars`.

#### Scenario: Inconsistent sizes
- **WHEN** `target_chars = 4000` and `max_chars = 3000`
- **THEN** loading fails, naming both keys

### Requirement: The configuration file SHALL be discovered in XDG and platform locations
Without `--config` and without `LABORO_CONFIG_DIR`, the application SHALL load the first existing file of:
1. `$XDG_CONFIG_HOME/laboro/config.toml`, or `~/.config/laboro/config.toml` when `XDG_CONFIG_HOME` is unset or empty;
2. `<platform configuration directory>/laboro/config.toml` (macOS: `~/Library/Application Support`).
If none exists, defaults and environment overrides apply. `--config PATH` SHALL bypass discovery and must be readable.

#### Scenario: Configuration in ~/.config on macOS
- **WHEN** `~/.config/laboro/config.toml` exists on macOS and `--config` is not given
- **THEN** that file is loaded

#### Scenario: Both locations exist
- **WHEN** both the XDG file and the platform file exist
- **THEN** the XDG file is loaded and the platform file is ignored

### Requirement: The CLI SHALL print a default configuration
`laboro config init` SHALL print to stdout a complete configuration in which every namespace and key appears with its default value or, where there is no default, a commented placeholder and an explanation. `[embedding]`, which has no default model, SHALL hold the recommended local setup (Ollama with `qwen3-embedding:0.6b`). The printed text SHALL load without error as the only configuration file, and SHALL contain no secrets. It SHALL NOT write files.

#### Scenario: Instantiating a configuration
- **WHEN** a user runs `laboro config init > ~/.config/laboro/config.toml`
- **THEN** the next command loads that file without error, resolves every other namespace to the built-in defaults, and can index with a local Ollama

#### Scenario: Configuration sample stays current
- **WHEN** a configuration key is added, removed or its default changes
- **THEN** a test fails until the `config init` output reflects it

### Requirement: The CLI SHALL show the configuration location
`laboro config path` SHALL print the configuration file that discovery selects, or the candidates when none exists, and the resolved cache directory.

#### Scenario: No configuration file
- **WHEN** no candidate file exists and `--config` is not given
- **THEN** it prints both candidate paths and the default cache directory

### Requirement: The configuration directory SHALL be selectable by environment
When `LABORO_CONFIG_DIR` is set and non-empty and `--config` is not given, the application SHALL load `$LABORO_CONFIG_DIR/config.toml` and search no other location; an absent file means defaults and environment overrides alone.

#### Scenario: Test profile selected by the environment
- **WHEN** `LABORO_CONFIG_DIR=~/laboro-test` is set and `~/.config/laboro/config.toml` also exists
- **THEN** `~/laboro-test/config.toml` is loaded and the file in `~/.config` is ignored

#### Scenario: Explicit file wins
- **WHEN** `LABORO_CONFIG_DIR` is set and `--config other.toml` is given
- **THEN** `other.toml` is loaded

### Requirement: Remote services SHALL have concurrency settings
`[mineru]` SHALL accept `concurrency` (MinerU tasks in flight, 1–64, default 2), each `[embeddings.NAME]` SHALL accept `concurrency` (requests in flight to that endpoint, 1–64, default 4) and each `[models.NAME]` SHALL accept `concurrency` (requests in flight to that model, 1–64, default 4). They only change scheduling, never what is written, so they SHALL NOT be fingerprint inputs.

#### Scenario: Raising concurrency
- **WHEN** an endpoint's `concurrency` changes from 4 to 16 and `index sync --all` runs
- **THEN** every attachment that was up to date is reported as unchanged

#### Scenario: Out of range
- **WHEN** `[mineru].concurrency = 0`
- **THEN** loading fails, naming `mineru.concurrency` and the accepted range

### Requirement: The translator namespace SHALL describe a translation server
`[translator]` SHALL accept `base_url` (default `http://127.0.0.1:1969`, http or https), `timeout_seconds` (default 60, at least 1) and `concurrency` (default 2, 1–64: lookups in flight). The translation server is external; Laboro never starts it.

#### Scenario: Translator defaults
- **WHEN** `[translator]` is absent
- **THEN** lookups go to `http://127.0.0.1:1969` with a 60-second timeout and at most 2 in flight

#### Scenario: Translator values out of range
- **WHEN** `[translator]` sets `concurrency = 0` or `timeout_seconds = 0`
- **THEN** loading fails with an error naming the key

### Requirement: Embedding endpoints SHALL be named
`[embeddings.NAME]` SHALL describe one endpoint and model: `api` (adapter, `openai` in this change), `base_url`, `model` (required), `api_key_env`, `dimensions` (required, a positive integer: the vector size, sent with every request; a response of another size fails the request), `batch_size` (1–2048, default 32), `concurrency`, `query_prefix` and `document_prefix`. Names SHALL be lowercase letters, digits, `-` and `_`.

#### Scenario: Two models
- **WHEN** `[embeddings.qwen3]` and `[embeddings.nomic]` are configured
- **THEN** vectors can reference either by name

#### Scenario: Unknown adapter
- **WHEN** `api = "grpc"`
- **THEN** loading fails, listing the accepted adapters

#### Scenario: Dimensions missing
- **WHEN** `[embeddings.qwen3]` has no `dimensions`
- **THEN** loading fails, naming `dimensions`

### Requirement: Vectors SHALL be named compositions
`[vectors.NAME]` SHALL declare `type` (`dense` or `bm25`) and `level` (`chunk` or `document`). A `dense` vector SHALL name an embedding endpoint in `embedding`. Chunk-level vectors SHALL accept `blocks` (MinerU block types, default all kept) and `context` (from `title`, `headings`, `enrichment`, `references`, `abstract`; default none). Document-level vectors SHALL accept `fields` (Zotero field names of the payload, `tags`, `creators` and `year`; default `title` and `abstractNote`).

#### Scenario: Equations only
- **WHEN** a chunk vector has `blocks = ["equation"]` and `context = ["headings"]`
- **THEN** its embedded text is the heading path, a blank line and the chunk's display equations

#### Scenario: Undefined endpoint
- **WHEN** a dense vector names `embedding = "missing"`
- **THEN** loading fails, naming the vector and the endpoint

#### Scenario: Level mismatch
- **WHEN** a document-level vector sets `blocks`
- **THEN** loading fails, naming the key and the level

### Requirement: BM25 vectors SHALL carry the keyword settings
A `bm25` vector SHALL accept `language` (a Snowball language name or `none`, default `english`) and `stopwords` (lowercase tokens, default the LaTeX markup commands), plus the composition keys of its level. It SHALL NOT name an embedding endpoint.

#### Scenario: Keyword text with headings
- **WHEN** a chunk-level `bm25` vector has `context = ["headings"]`
- **THEN** a query matching only a heading word finds the chunks under that heading

### Requirement: Indexes SHALL name a collection and its vectors
`[indexes.NAME]` SHALL declare `collection` (unique across indexes) and `vectors` (one or more defined vector names), and MAY override `[chunking]` keys in `chunking`. At least one index SHALL be configured for indexing and search.

#### Scenario: Shared collection
- **WHEN** two indexes name the same collection
- **THEN** loading fails, naming both indexes

#### Scenario: Chunking override
- **WHEN** `[indexes.small].chunking = { target_chars = 1000, max_chars = 2000 }`
- **THEN** that index is chunked with those sizes and the other `[chunking]` keys

### Requirement: Retrieval profiles SHALL describe one query
`[retrieval.NAME]` SHALL declare `description`, `index` and `prefetch` (one or more `{vector, candidates}` with vectors of that index and `candidates` 1–1,000, default 50; each prefetch searches its vector's level), and MAY declare `fusion` (`rrf` with optional `rrf_k`, or `dbsf`; required with several prefetches and rejected with one), `rerank` and `documents`. `group_by_item` SHALL fail loading as a removed key. `[retrieval].default` SHALL name a profile.

#### Scenario: Vector from another index
- **WHEN** a profile on index `main` prefetches a vector `main` does not hold
- **THEN** loading fails, naming the profile and the vector

#### Scenario: Fusion with one prefetch
- **WHEN** a profile has one prefetch and `fusion = "rrf"`
- **THEN** loading fails, naming the profile's `fusion`

#### Scenario: Missing default
- **WHEN** profiles are configured but `[retrieval].default` is absent
- **THEN** loading fails, naming `retrieval.default`

### Requirement: A documents stage SHALL name a document-level vector
A profile's `documents` SHALL be `{vector, candidates}` with a document-level vector of the profile's index and `candidates` 1–1,000 (default 10), and the profile SHALL have at least one chunk-level prefetch.

#### Scenario: Chunk vector as documents stage
- **WHEN** a profile's `documents.vector` is a chunk-level vector
- **THEN** loading fails, naming the profile's `documents` stage and the vector's level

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

### Requirement: The usage namespace SHALL configure reporting
`[usage]` SHALL accept `log` (boolean, default `true`, whether `<cache_dir>/usage.jsonl` is written).

#### Scenario: Log disabled
- **WHEN** `[usage].log = false`
- **THEN** no command writes the usage log, and commands still print their own spend

### Requirement: The Zotero namespace SHALL select the write backend
`[zotero]` SHALL accept `write_backend` with the values `auto` (default: local when write-capable and authorised, otherwise web), `local` (never the web API) and `web` (never the local API). The command-line `--write-backend` flag SHALL take precedence over it.

#### Scenario: Web-only writes
- **WHEN** `write_backend = "web"` and Zotero is running with a write-capable local API
- **THEN** writes go through the web API

### Requirement: Rerank thresholds SHALL be configurable per reranker and profile
`[rerankers.NAME]` SHALL accept an optional finite `min_relevance`, and a profile's `rerank` table SHALL accept one that overrides it for that profile. `min_relevance` outside a `rerank` table or reranker SHALL fail loading. Thresholds SHALL NOT be part of any fingerprint.

#### Scenario: Threshold without rerank
- **WHEN** a profile without `rerank` sets `min_relevance`
- **THEN** loading fails, naming the key

### Requirement: RRF weights SHALL match the prefetches
`[retrieval.NAME].rrf_weights` SHALL be accepted only with `fusion = "rrf"`, SHALL hold one positive finite number per prefetch, and SHALL fail loading otherwise, naming the key.

#### Scenario: Wrong count
- **WHEN** a profile with two prefetches sets `rrf_weights = [1, 2, 3]`
- **THEN** loading fails, naming `rrf_weights`

### Requirement: The MCP namespace SHALL select the server transport
`[mcp]` SHALL accept `transport` (`stdio`, the default, or `http`), `bind` (an IP address and port, default `127.0.0.1:23120`) and `path` (default `/mcp`: `/` followed by segments of letters, digits, `-`, `.`, `_` or `~`). A `bind` whose address is not loopback, or a malformed `path`, SHALL fail loading with an error naming the key.

#### Scenario: HTTP from the configuration
- **WHEN** `[mcp]` sets `transport = "http"` and `bind = "127.0.0.1:9000"`
- **THEN** `laboro mcp` serves Streamable HTTP at `http://127.0.0.1:9000/mcp`

#### Scenario: Invalid MCP values
- **WHEN** `[mcp]` sets `bind = "0.0.0.0:23120"`, `bind = "localhost:23120"` or `path = "mcp"`
- **THEN** loading fails with an error naming the key

### Requirement: The MCP namespace SHALL cap content responses
`[mcp].max_response_chars` (an integer of at least 1000, default 20000) SHALL be the most characters one document, fulltext, outline, section or page response of the MCP server returns. A smaller value SHALL fail loading with an error naming the key.

#### Scenario: Smaller responses
- **WHEN** `[mcp]` sets `max_response_chars = 8000`
- **THEN** a document read returns at most 8000 characters and a continuation

#### Scenario: Too small
- **WHEN** `[mcp]` sets `max_response_chars = 10`
- **THEN** loading fails with an error naming `mcp.max_response_chars`

### Requirement: Vectors SHALL support element levels and image vectors
`[vectors.NAME].level` SHALL also accept `equation`, `figure` and `table`, and `type` SHALL also accept `image`. Element text vectors SHALL compose from `parts` (`content`, `description`; both by default; in the configured order) and `context` (`title`, `abstract`, `headings`, `preceding`: at most 300 characters before the element in its block or the prose block before, from the last sentence boundary, whatever the chunk sizes); image vectors SHALL embed the element's image crop.

#### Scenario: Equation text vector
- **WHEN** an equation vector has `parts = ["description", "content"]` and `context = ["headings", "preceding"]`
- **THEN** each equation point stores the embedding of its headings, the sentence before it, its description and its LaTeX

#### Scenario: Bare LaTeX
- **WHEN** a dense equation vector has `parts = ["content"]`
- **THEN** loading fails, naming the vector and the missing `description`; a `bm25` vector with the same parts loads

#### Scenario: Figure image vector
- **WHEN** a vector has `type = "image"`, `level = "figure"` and an endpoint with image support
- **THEN** each figure point stores the embedding of its image crop

#### Scenario: Preceding text at any chunk size
- **WHEN** an equation starts a chunk at one chunk size and follows its introducing sentence in the chunk at another
- **THEN** its `preceding` is that sentence at both sizes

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
`[enrichment.TARGET]`, `TARGET` from `context`, `equations`, `figures` and `tables`, SHALL enable that target with `model` (required, a `[models.NAME]`) and `window_chars` (the text given to the model; default 6,000 for `context`, 1,500 for the element targets) and, for `context` only, `region_chars` (default 3,200). Without any target table, enrichment SHALL be disabled. Keys directly under `[enrichment]` SHALL fail loading.

#### Scenario: Undefined model
- **WHEN** `[enrichment.equations]` names `model = "missing"`
- **THEN** loading fails, naming `enrichment.equations.model` and the model

#### Scenario: Former flat keys
- **WHEN** `[enrichment]` sets `model = "gemma4:e2b"`
- **THEN** loading fails, naming the unknown key

#### Scenario: Region size on an element target
- **WHEN** `[enrichment.figures]` sets `region_chars = 2000`
- **THEN** loading fails, naming the unknown key

### Requirement: Removed keys SHALL name their release and replacement
A key that an earlier release accepted and the current grammar does not SHALL fail loading with one line naming its full path, the release that removed it and what to do instead. One table in code SHALL list these keys. Keys that were never valid SHALL keep the unknown-field error.

#### Scenario: Removed profile key
- **WHEN** `[retrieval.hybrid]` sets `group_by_item = true`
- **THEN** loading fails with `retrieval.hybrid.group_by_item: removed in 0.12.0; delete it`

#### Scenario: Removed namespace
- **WHEN** the configuration contains `[embedding]`
- **THEN** loading fails, naming `embedding`, release 0.7.0 and `[embeddings.NAME]`, `[vectors.NAME]` and `[indexes.NAME]`

#### Scenario: Never valid
- **WHEN** `[mineru]` sets `timeout = 1`
- **THEN** loading fails with the unknown-field error naming `timeout`

### Requirement: The CLI SHALL check the configuration
`laboro config check` SHALL load and resolve the configuration that `--config`, `LABORO_CONFIG_DIR` or discovery selects, without resolving secrets or contacting any service. It SHALL print the file and `ok` (or that built-in defaults apply), or the loading error and exit non-zero.

#### Scenario: Valid file
- **WHEN** the selected file loads
- **THEN** it prints `<file>: ok` and exits zero

#### Scenario: Invalid file
- **WHEN** the selected file sets a removed key
- **THEN** it prints the removed-key error and exits non-zero

### Requirement: The tags namespace SHALL name the exclusion and state tags
`[tags]` SHALL accept `exclude` (default `laboro-exclude`), `states` (default `false`) and the state names `indexed`, `reindex`, `stale_metadata`, `not_indexed` and `failed` (defaults `laboro-indexed`, `laboro-reindex`, `laboro-stale-metadata`, `laboro-not-indexed`, `laboro-failed`). Empty, repeated or colliding names SHALL fail loading.

#### Scenario: Repeated name
- **WHEN** `indexed` and `failed` are both `done`
- **THEN** loading fails naming `[tags]`

### Requirement: Image vectors SHALL respect an endpoint's image size limit
`[embeddings.NAME]` SHALL accept an optional positive `max_image_pixels` and an optional positive `max_image_bytes`. An image over either SHALL get no image vector from that endpoint, and the run SHALL note the attachment and element; its other vectors SHALL be unaffected. The limits SHALL be part of the definitions of the endpoint's image vectors, not of its embedding identity.

#### Scenario: Oversized figure
- **WHEN** `max_image_pixels = 50_000_000` and a figure's image has 57,392,433 pixels
- **THEN** the figure gets no image vector, the run notes it, and the attachment is indexed

#### Scenario: Figure file too large
- **WHEN** `max_image_bytes = 20_971_520` and a figure's image file has 24,569,277 bytes
- **THEN** the figure gets no image vector, the run notes it, and the attachment is indexed

#### Scenario: Limit changed
- **WHEN** `max_image_pixels` or `max_image_bytes` changes
- **THEN** the image vectors' indexes re-index, reusing cached embeddings

### Requirement: Enrichment answers SHALL be bounded
`[models.NAME]` SHALL accept a positive `max_output_tokens` (default 4096), sent as `max_tokens`. An answer that stops at it, or whose reported output tokens reach it, SHALL be dropped: its chunk gets no context note, or its element no description, and the run SHALL note it. The answer SHALL stay cached, so it is not requested again. The limit SHALL not be a cache key or fingerprint input.

#### Scenario: Model repeats itself
- **WHEN** a figure's answer stops with `finish_reason = "length"`
- **THEN** the figure gets no description, the run notes it, the attachment is indexed, and the next sync sends no request for it

#### Scenario: Cached runaway answer
- **WHEN** a cached answer reports more output tokens than `max_output_tokens`
- **THEN** it is dropped without a request

### Requirement: Chunk texts SHALL fit an endpoint's input limit
`[embeddings.NAME]` SHALL accept an optional positive `max_input_tokens`. A chunk vector's text estimated over it, at 2 characters per token, SHALL leave out element description lines from the last, then the context note, until it fits, and the run SHALL note how many. The chunk's own text SHALL stay. The limit SHALL not be a fingerprint input.

#### Scenario: Chunk with many descriptions
- **WHEN** a chunk's text with its element descriptions is estimated over `max_input_tokens`
- **THEN** its last descriptions are left out until it fits, and the attachment is indexed

### Requirement: Image requests SHALL stay within the endpoint's pixel limit
`max_image_pixels` SHALL bound the summed pixels, and `max_image_bytes` the summed decoded bytes, of the images in one embedding request: a batch SHALL close before the image that would take it over either limit, within `batch_size`. Image sizes SHALL be read from JPEG, PNG, WebP and GIF headers.

#### Scenario: Many figures under the limit each
- **WHEN** `max_image_pixels = 40_000_000` and 32 WebP figures of together 57,392,433 pixels are embedded
- **THEN** they are sent in requests of at most 40,000,000 pixels each, and the attachment is indexed

#### Scenario: Many large figure files
- **WHEN** `max_image_bytes = 20_971_520` and figures of together 24,569,277 bytes are embedded
- **THEN** they are sent in requests of at most 20,971,520 image bytes each, and the attachment is indexed
