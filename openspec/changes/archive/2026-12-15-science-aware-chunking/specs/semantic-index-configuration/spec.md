## RENAMED Requirements

- FROM: `### Requirement: Configuration SHALL use five strict namespaces`
- TO: `### Requirement: Configuration SHALL use strict namespaces`

## MODIFIED Requirements

### Requirement: Configuration SHALL use strict namespaces
The TOML configuration SHALL accept only the namespaces `[zotero]`, `[storage]`, `[mineru]`, `[chunking]`, `[embedding]`, `[enrichment]` and `[qdrant]`, each rejecting unknown keys. `[zotero]` keeps its existing keys (`library_type`, `library_id`, `local_base_url`, `web_base_url`, `api_key_env`). The configuration file location keeps its existing discovery rules and global `--config` override.

#### Scenario: An unknown namespace or key is present
- **WHEN** the configuration contains `[collections]`, `[retrieval]`, `[providers.mineru]`, or an unknown key inside a known namespace
- **THEN** loading fails with an error naming the offending key

#### Scenario: Only Zotero is configured
- **WHEN** the configuration contains only `[zotero]`
- **THEN** the MCP server starts with Zotero tools, and `zotero_semantic_search` and `index sync` report that `[embedding]` must be configured

#### Scenario: Namespaces with defaults
- **WHEN** `[mineru]`, `[chunking]` or `[qdrant]` is absent
- **THEN** it resolves entirely from built-in defaults; `[embedding]` is unavailable until configured, because `model` has no default, and enrichment is disabled while `[enrichment]` is absent

### Requirement: The MinerU namespace SHALL describe a server
`[mineru]` SHALL accept the following keys:
- `url`: absolute URL, default `http://127.0.0.1:8000`.
- `api_key_env`: optional environment variable name.
- `tier`: one of `flash`, `basic`, `standard`, `advanced`, default `standard`.
- `ocr_mode`: `auto`, `txt` or `ocr`, default `auto`.
- `timeout_seconds`: per-attachment deadline, default 1800.
- `poll_interval_ms`: default 1000.

There SHALL be no executable, argument passthrough, or uvx setting.

#### Scenario: Tier is invalid
- **WHEN** `tier = "fast"` is configured
- **THEN** loading fails, listing the accepted tiers

#### Scenario: Tier is absent
- **WHEN** `[mineru]` has no `tier`
- **THEN** tasks request the `standard` tier

### Requirement: The embedding namespace SHALL describe one OpenAI-compatible endpoint
`[embedding]` SHALL describe exactly one OpenAI-compatible embeddings endpoint and model, with `model` required when the namespace is present. There SHALL be no backend selector, profiles, or token accounting settings.

#### Scenario: Accepted keys
- **WHEN** `[embedding]` is loaded
- **THEN** it accepts `base_url` (absolute URL, default `http://localhost:11434/v1`), `model`, `api_key_env` (optional) and `dimensions` (optional positive integer)
- **AND** it accepts `batch_size` (default 32, range 1–2048)
- **AND** it accepts `query_prefix` and `document_prefix` (optional strings, default empty), prepended to query texts and document texts before embedding
- **AND** it accepts `embed_parts`, a list of distinct values from `title`, `headings`, `enrichment`, `references`, default `["title", "headings", "enrichment"]`

#### Scenario: Unknown embed part
- **WHEN** `embed_parts = ["abstract"]`
- **THEN** loading fails, listing the accepted parts

#### Scenario: Secret resolution
- **WHEN** `api_key_env` names an unset variable
- **THEN** the command that needs embeddings fails with an error naming the variable but never printing any secret value

## ADDED Requirements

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

### Requirement: The enrichment namespace SHALL describe one OpenAI-compatible chat endpoint
`[enrichment]` SHALL accept the following keys:
- `base_url`: absolute URL, default `http://localhost:11434/v1`.
- `model`: required.
- `api_key_env`: optional.
- `targets`: distinct values from `context`, `equations`, `tables`, `figures`, default `["context", "equations"]`.
- `window_chars`: default 6000.
- `timeout_seconds`: default 120.

When the namespace is absent, enrichment SHALL be disabled.

#### Scenario: Missing model
- **WHEN** `[enrichment]` is present without `model`
- **THEN** loading fails, naming `enrichment.model`
