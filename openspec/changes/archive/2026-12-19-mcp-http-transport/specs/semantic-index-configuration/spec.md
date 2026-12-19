## MODIFIED Requirements

### Requirement: Configuration SHALL use strict namespaces
The TOML configuration SHALL accept only `[zotero]`, `[storage]`, `[mcp]`, `[mineru]`, `[chunking]`, `[embeddings.*]`, `[vectors.*]`, `[indexes.*]`, `[enrichment]`, `[qdrant]`, `[rerankers.*]`, `[retrieval]` with `[retrieval.*]`, `[translator]` and `[usage]`, each rejecting unknown keys. The file location keeps its discovery rules and the global `--config` override.

#### Scenario: An unknown namespace or key is present
- **WHEN** the configuration contains `[search]`, `[embedding]`, `[providers.mineru]`, or an unknown key inside a known namespace
- **THEN** loading fails with an error naming the offending key

#### Scenario: Only Zotero is configured
- **WHEN** the configuration contains only `[zotero]`
- **THEN** the MCP server starts with Zotero tools, and `zotero_semantic_search` and `index sync` report that an index and a retrieval profile must be configured

#### Scenario: Namespaces with defaults
- **WHEN** `[mcp]`, `[mineru]`, `[chunking]`, `[qdrant]`, `[translator]` or `[usage]` is absent
- **THEN** it resolves entirely from built-in defaults; indexing and search are unavailable until an index and a profile are configured, and enrichment is disabled while `[enrichment]` is absent

## ADDED Requirements

### Requirement: The MCP namespace SHALL select the server transport
`[mcp]` SHALL accept `transport` (`stdio`, the default, or `http`), `bind` (an IP address and port, default `127.0.0.1:23120`) and `path` (default `/mcp`: `/` followed by segments of letters, digits, `-`, `.`, `_` or `~`). A `bind` whose address is not loopback, or a malformed `path`, SHALL fail loading with an error naming the key.

#### Scenario: HTTP from the configuration
- **WHEN** `[mcp]` sets `transport = "http"` and `bind = "127.0.0.1:9000"`
- **THEN** `laboro mcp` serves Streamable HTTP at `http://127.0.0.1:9000/mcp`

#### Scenario: Invalid MCP values
- **WHEN** `[mcp]` sets `bind = "0.0.0.0:23120"`, `bind = "localhost:23120"` or `path = "mcp"`
- **THEN** loading fails with an error naming the key
