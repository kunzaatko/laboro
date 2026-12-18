## REMOVED Requirements

### Requirement: The search namespace SHALL select the retrieval mode
**Reason**: Replaced by named retrieval profiles that combine any vectors of an index with fusion, reranking and grouping.
**Migration**: Declare `[retrieval.NAME]` profiles; `mode = "hybrid"` becomes a profile prefetching a dense and a `bm25` vector, `fusion` and `rrf_k` move into the profile, and `candidates` into each prefetch entry.

## MODIFIED Requirements

### Requirement: Configuration SHALL use strict namespaces
The TOML configuration SHALL accept only `[zotero]`, `[storage]`, `[mineru]`, `[chunking]`, `[embeddings.*]`, `[vectors.*]`, `[indexes.*]`, `[enrichment]`, `[qdrant]`, `[rerankers.*]`, `[retrieval]` with `[retrieval.*]`, and `[translator]`, each rejecting unknown keys. The file location keeps its discovery rules and the global `--config` override.

#### Scenario: An unknown namespace or key is present
- **WHEN** the configuration contains `[search]`, `[embedding]`, `[providers.mineru]`, or an unknown key inside a known namespace
- **THEN** loading fails with an error naming the offending key

#### Scenario: Only Zotero is configured
- **WHEN** the configuration contains only `[zotero]`
- **THEN** the MCP server starts with Zotero tools, and `zotero_semantic_search` and `index sync` report that an index and a retrieval profile must be configured

#### Scenario: Namespaces with defaults
- **WHEN** `[mineru]`, `[chunking]`, `[qdrant]` or `[translator]` is absent
- **THEN** it resolves entirely from built-in defaults; indexing and search are unavailable until an index and a profile are configured, and enrichment is disabled while `[enrichment]` is absent

## ADDED Requirements

### Requirement: Retrieval profiles SHALL describe one query
`[retrieval.NAME]` SHALL declare `description`, `index` and `prefetch` (one or more `{vector, candidates}` with vectors of that index and `candidates` 1–1,000, default 50; each prefetch searches its vector's level), and MAY declare `fusion` (`rrf` with optional `rrf_k`, or `dbsf`; required with several prefetches and rejected with one), `rerank`, `group_by_item` and `documents`. `[retrieval].default` SHALL name a profile.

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
`[rerankers.NAME]` SHALL declare `api` (`cohere`: `POST {base_url}/rerank` with `model`, `query`, `documents`, `top_n`), `base_url`, `model`, optional `api_key_env` and `concurrency` (1–64, default 4). A profile's `rerank` SHALL name a reranker and MAY set `candidates` (1–1,000, default 50) and `text` (from `title`, `headings`, `text`, `abstract`).

#### Scenario: Undefined reranker
- **WHEN** a profile's rerank names `reranker = "missing"`
- **THEN** loading fails, naming the profile and the reranker
