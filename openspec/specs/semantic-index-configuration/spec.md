# semantic-index-configuration Specification

## Purpose

TBD - created by archiving change simplify-semantic-index-mvp. Update Purpose after archive.

## Requirements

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

### Requirement: The Qdrant namespace SHALL select one collection
`[qdrant]` SHALL accept the following keys:
- `url`: gRPC URL, default `http://localhost:6334`.
- `collection`: default `zotero`.
- `api_key_env`: optional.

One configuration file corresponds to exactly one collection. Using a different collection means using a different configuration file.

#### Scenario: Two experiments
- **WHEN** a user wants to compare two embedding models
- **THEN** they use two configuration files whose `[qdrant].collection` and `[embedding].model` differ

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
`[mineru]` SHALL accept `concurrency` (MinerU tasks in flight, 1–64, default 2), `[embedding]` SHALL accept `concurrency` (requests in flight, 1–64, default 4) and `[enrichment]` SHALL accept `concurrency` (requests in flight, 1–64, default 4). They only change scheduling, never what is written, so they SHALL NOT be fingerprint inputs.

#### Scenario: Raising concurrency
- **WHEN** `[embedding].concurrency` changes from 4 to 16 and `index sync --all` runs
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
