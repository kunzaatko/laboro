## MODIFIED Requirements

### Requirement: Configuration SHALL use strict namespaces
The TOML configuration SHALL accept only the namespaces `[zotero]`, `[storage]`, `[mineru]`, `[chunking]`, `[embedding]`, `[enrichment]`, `[qdrant]` and `[search]`, each rejecting unknown keys. `[zotero]` keeps its existing keys (`library_type`, `library_id`, `local_base_url`, `web_base_url`, `api_key_env`). The configuration file location keeps its existing discovery rules and global `--config` override.

#### Scenario: An unknown namespace or key is present
- **WHEN** the configuration contains `[collections]`, `[retrieval]`, `[providers.mineru]`, or an unknown key inside a known namespace
- **THEN** loading fails with an error naming the offending key

#### Scenario: Only Zotero is configured
- **WHEN** the configuration contains only `[zotero]`
- **THEN** the MCP server starts with Zotero tools, and `zotero_semantic_search` and `index sync` report that `[embedding]` must be configured

#### Scenario: Namespaces with defaults
- **WHEN** `[mineru]`, `[chunking]`, `[qdrant]` or `[search]` is absent
- **THEN** it resolves entirely from built-in defaults; `[embedding]` is unavailable until configured, because `model` has no default, and enrichment is disabled while `[enrichment]` is absent

## ADDED Requirements

### Requirement: The search namespace SHALL select the retrieval mode
`[search]` SHALL accept:
- `mode`: `dense`, `hybrid` or `keyword`;
- `fusion`: `rrf` or `dbsf`, default `rrf`;
- optional `rrf_k`, at least 1, and only with `rrf`;
- `candidates`: 1 to 1,000, default 50;
- `keyword_language`: a non-empty Snowball language name, or `none`, default `english`;
- `keyword_stopwords`: lowercase single tokens, defaulting to LaTeX markup commands.

The default `mode` SHALL be the one the design's evaluation selects.

#### Scenario: Invalid fusion settings
- **WHEN** `fusion = "dbsf"` and `rrf_k = 10`
- **THEN** loading fails naming `search.rrf_k`

#### Scenario: Language disabled
- **WHEN** `keyword_language = "none"`
- **THEN** the BM25 index uses no stemmer and no language stopwords, only `keyword_stopwords`
