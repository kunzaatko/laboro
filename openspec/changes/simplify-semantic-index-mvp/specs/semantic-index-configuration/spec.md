## ADDED Requirements

### Requirement: Configuration SHALL use five strict namespaces
The TOML configuration SHALL accept only the namespaces `[zotero]`, `[storage]`, `[mineru]`, `[embedding]`, and `[qdrant]`, each rejecting unknown keys. `[zotero]` keeps its existing keys (`library_type`, `library_id`, `local_base_url`, `web_base_url`, `api_key_env`). The configuration file location keeps its existing discovery rules and global `--config` override.

#### Scenario: An unknown namespace or key is present
- **WHEN** the configuration contains `[collections]`, `[retrieval]`, `[providers.mineru]`, or an unknown key inside a known namespace
- **THEN** loading fails with an error naming the offending key

#### Scenario: Only Zotero is configured
- **WHEN** the configuration contains only `[zotero]`
- **THEN** the MCP server starts with Zotero tools, and `zotero_semantic_search` and `index` commands report that the missing namespace must be configured

### Requirement: Storage SHALL default to platform directories
`[storage].cache_dir` SHALL be optional and default to the platform cache directory for the application. The cache directory holds the MinerU result ZIPs and the index lock file.

#### Scenario: No storage namespace
- **WHEN** `[storage]` is absent
- **THEN** the platform cache directory is used and created on first write

### Requirement: The MinerU namespace SHALL describe a server
`[mineru]` SHALL accept the following keys:
- `url`: absolute URL, default `http://127.0.0.1:8000`.
- `api_key_env`: optional environment variable name.
- `tier`: optional, one of `flash`, `basic`, `standard`, `advanced`.
- `ocr_mode`: `auto`, `txt` or `ocr`, default `auto`.
- `timeout_seconds`: per-attachment deadline, default 1800.
- `poll_interval_ms`: default 1000.

There SHALL be no executable, argument passthrough, or uvx setting.

#### Scenario: Tier is invalid
- **WHEN** `tier = "fast"` is configured
- **THEN** loading fails, listing the accepted tiers

### Requirement: The embedding namespace SHALL describe one OpenAI-compatible endpoint
`[embedding]` SHALL accept the following keys:
- `base_url`: absolute URL, default `http://localhost:11434/v1`.
- `model`: string, required when the namespace is present.
- `api_key_env`: optional.
- `dimensions`: optional positive integer.
- `batch_size`: default 32, range 1–2048.
- `query_prefix`: optional string, default empty; prepended to query texts before embedding.
- `document_prefix`: optional string, default empty; prepended to document texts before embedding.

There SHALL be no backend selector, profiles, or token accounting settings.

#### Scenario: Secret resolution
- **WHEN** `api_key_env` names an unset variable
- **THEN** the command that needs embeddings fails with an error naming the variable but never printing any secret value

### Requirement: The Qdrant namespace SHALL select one collection
`[qdrant]` SHALL accept the following keys:
- `url`: gRPC URL, default `http://localhost:6334`.
- `collection`: default `zotero`.
- `api_key_env`: optional.

One configuration file corresponds to exactly one collection. Using a different collection means using a different configuration file.

#### Scenario: Two experiments
- **WHEN** a user wants to compare two embedding models
- **THEN** they use two configuration files whose `[qdrant].collection` and `[embedding].model` differ
