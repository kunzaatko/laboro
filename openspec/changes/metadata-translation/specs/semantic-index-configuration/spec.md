## MODIFIED Requirements

### Requirement: Configuration SHALL use strict namespaces
The TOML configuration SHALL accept only the namespaces `[zotero]`, `[storage]`, `[mineru]`, `[chunking]`, `[embedding]`, `[enrichment]`, `[qdrant]`, `[search]` and `[translator]`, each rejecting unknown keys. `[zotero]` keeps its existing keys (`library_type`, `library_id`, `local_base_url`, `web_base_url`, `api_key_env`). The configuration file location keeps its existing discovery rules and global `--config` override.

#### Scenario: An unknown namespace or key is present
- **WHEN** the configuration contains `[collections]`, `[retrieval]`, `[providers.mineru]`, or an unknown key inside a known namespace
- **THEN** loading fails with an error naming the offending key

#### Scenario: Only Zotero is configured
- **WHEN** the configuration contains only `[zotero]`
- **THEN** the MCP server starts with Zotero tools, and `zotero_semantic_search` and `index sync` report that `[embedding]` must be configured

#### Scenario: Namespaces with defaults
- **WHEN** `[mineru]`, `[chunking]`, `[qdrant]`, `[search]` or `[translator]` is absent
- **THEN** it resolves entirely from built-in defaults; `[embedding]` is unavailable until configured, because `model` has no default, and enrichment is disabled while `[enrichment]` is absent

## ADDED Requirements

### Requirement: The translator namespace SHALL describe a translation server
`[translator]` SHALL accept `base_url` (default `http://127.0.0.1:1969`, http or https), `timeout_seconds` (default 60, at least 1) and `concurrency` (default 2, 1–64: lookups in flight). The translation server is external; Laboro never starts it.

#### Scenario: Translator defaults
- **WHEN** `[translator]` is absent
- **THEN** lookups go to `http://127.0.0.1:1969` with a 60-second timeout and at most 2 in flight

#### Scenario: Translator values out of range
- **WHEN** `[translator]` sets `concurrency = 0` or `timeout_seconds = 0`
- **THEN** loading fails with an error naming the key
