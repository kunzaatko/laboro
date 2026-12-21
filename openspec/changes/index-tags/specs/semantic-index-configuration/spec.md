## MODIFIED Requirements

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

## ADDED Requirements

### Requirement: The tags namespace SHALL name the exclusion and state tags
`[tags]` SHALL accept `exclude` (default `laboro-exclude`), `states` (default `false`) and the state names `indexed`, `reindex`, `stale_metadata`, `not_indexed` and `failed` (defaults `laboro-indexed`, `laboro-reindex`, `laboro-stale-metadata`, `laboro-not-indexed`, `laboro-failed`). Empty, repeated or colliding names SHALL fail loading.

#### Scenario: Repeated name
- **WHEN** `indexed` and `failed` are both `done`
- **THEN** loading fails naming `[tags]`
