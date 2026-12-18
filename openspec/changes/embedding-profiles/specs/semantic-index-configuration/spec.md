## REMOVED Requirements

### Requirement: The embedding namespace SHALL describe one OpenAI-compatible endpoint
**Reason**: Replaced by named embedding endpoints and named vectors, so several models and compositions can be compared.
**Migration**: Move the keys to `[embeddings.NAME]` and declare a `[vectors.NAME]` with `type = "dense"` and `context` taking the old `embed_parts`; `laboro config init` prints the new layout.

## RENAMED Requirements

- FROM: `### Requirement: The Qdrant namespace SHALL select one collection`
- TO: `### Requirement: The Qdrant namespace SHALL describe the server`

## MODIFIED Requirements

### Requirement: The Qdrant namespace SHALL describe the server
`[qdrant]` SHALL accept `url` (gRPC URL, default `http://localhost:6334`) and `api_key_env` (optional). Collections SHALL be named by `[indexes.NAME].collection`.

#### Scenario: Collection key
- **WHEN** `[qdrant]` contains `collection`
- **THEN** loading fails, naming the key

#### Scenario: Two experiments
- **WHEN** a user wants to compare two embedding models
- **THEN** they declare two indexes in one configuration file, each with its own collection and vectors

### Requirement: Remote services SHALL have concurrency settings
`[mineru]` SHALL accept `concurrency` (MinerU tasks in flight, 1–64, default 2), each `[embeddings.NAME]` SHALL accept `concurrency` (requests in flight to that endpoint, 1–64, default 4) and `[enrichment]` SHALL accept `concurrency` (requests in flight, 1–64, default 4). They only change scheduling, never what is written, so they SHALL NOT be fingerprint inputs.

#### Scenario: Raising concurrency
- **WHEN** an endpoint's `concurrency` changes from 4 to 16 and `index sync --all` runs
- **THEN** every attachment that was up to date is reported as unchanged

#### Scenario: Out of range
- **WHEN** `[mineru].concurrency = 0`
- **THEN** loading fails, naming `mineru.concurrency` and the accepted range

## ADDED Requirements

### Requirement: Embedding endpoints SHALL be named
`[embeddings.NAME]` SHALL describe one endpoint and model: `api` (adapter, `openai` in this change), `base_url`, `model` (required), `api_key_env`, `dimensions`, `batch_size` (1–2048, default 32), `concurrency`, `query_prefix` and `document_prefix`. Names SHALL be lowercase letters, digits, `-` and `_`.

#### Scenario: Two models
- **WHEN** `[embeddings.qwen3]` and `[embeddings.nomic]` are configured
- **THEN** vectors can reference either by name

#### Scenario: Unknown adapter
- **WHEN** `api = "grpc"`
- **THEN** loading fails, listing the accepted adapters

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
