## MODIFIED Requirements

### Requirement: Configuration SHALL use strict namespaces
The TOML configuration SHALL accept only `[zotero]`, `[storage]`, `[mineru]`, `[chunking]`, `[embeddings.*]`, `[vectors.*]`, `[indexes.*]`, `[enrichment]`, `[qdrant]`, `[rerankers.*]`, `[retrieval]` with `[retrieval.*]`, `[translator]` and `[usage]`, each rejecting unknown keys. The file location keeps its discovery rules and the global `--config` override.

#### Scenario: An unknown namespace or key is present
- **WHEN** the configuration contains `[search]`, `[embedding]`, `[providers.mineru]`, or an unknown key inside a known namespace
- **THEN** loading fails with an error naming the offending key

#### Scenario: Only Zotero is configured
- **WHEN** the configuration contains only `[zotero]`
- **THEN** the MCP server starts with Zotero tools, and `zotero_semantic_search` and `index sync` report that an index and a retrieval profile must be configured

#### Scenario: Namespaces with defaults
- **WHEN** `[mineru]`, `[chunking]`, `[qdrant]`, `[translator]` or `[usage]` is absent
- **THEN** it resolves entirely from built-in defaults; indexing and search are unavailable until an index and a profile are configured, and enrichment is disabled while `[enrichment]` is absent

## ADDED Requirements

### Requirement: Model endpoints SHALL accept prices
`[embeddings.NAME]` SHALL accept `price_per_million_tokens`; `[enrichment]` SHALL accept `price_per_million_input_tokens` and `price_per_million_output_tokens`; `[rerankers.NAME]` SHALL accept `price_per_thousand_searches` and `price_per_million_tokens`. Each SHALL be an optional non-negative number in the `[usage].currency` unit. Prices SHALL NOT be part of any fingerprint.

#### Scenario: Negative price
- **WHEN** `price_per_million_tokens = -1`
- **THEN** loading fails, naming the key

#### Scenario: Price change
- **WHEN** an endpoint's price changes between two syncs
- **THEN** nothing is re-indexed and reports use the new price

### Requirement: The usage namespace SHALL configure reporting
`[usage]` SHALL accept `currency` (a display label, default `USD`) and `log` (boolean, default `true`, whether `<cache_dir>/usage.jsonl` is written).

#### Scenario: Log disabled
- **WHEN** `[usage].log = false`
- **THEN** no command writes the usage log, and commands still print their own spend
