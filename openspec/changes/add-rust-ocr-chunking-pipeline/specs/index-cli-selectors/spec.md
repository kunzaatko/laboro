## ADDED Requirements

### Requirement: The Rust application SHALL separate `mcp` and `index` concerns by subcommand
The Rust application SHALL expose an `mcp` subcommand for serving the MCP interface and an `index` subcommand for managing the RAG index.

#### Scenario: Start MCP server
- **WHEN** the user invokes the `mcp` subcommand
- **THEN** the application starts the MCP-serving concern rather than an indexing workflow

#### Scenario: Manage the index
- **WHEN** the user invokes the `index` subcommand
- **THEN** the application runs index-management behavior rather than starting the MCP server

### Requirement: The `index` concern SHALL expose `extract`, `add`, and `sync` workflows
The phase-1 indexing surface SHALL expose explicit extraction, add/upsert planning, and synchronization behavior as separate subcommands.

#### Scenario: Explicit extraction request
- **WHEN** the user invokes `index extract` for a selected scope
- **THEN** the application resolves the same targets used by indexing, persists successful extraction artifacts and extraction-stage state, and does not chunk, embed, or vector-upsert solely because of that command

#### Scenario: Explicit indexing request
- **WHEN** the user invokes `index add`
- **THEN** the application performs explicit indexing or upsert behavior for the selected scope

#### Scenario: Synchronize existing index state
- **WHEN** the user invokes `index sync`
- **THEN** the application synchronizes content that is already represented in local indexing state

### Requirement: Phase-1 indexing SHALL support collection and item selectors
The phase-1 indexing surface SHALL support selectors for a Zotero collection and for a specific Zotero item.

#### Scenario: Index a collection
- **WHEN** the user invokes `index add --collection <name>`
- **THEN** the application indexes or upserts all items reachable through that Zotero collection selector

#### Scenario: Index a specific item
- **WHEN** the user invokes `index add --item <id-or-key>`
- **THEN** the application indexes or upserts the selected item

### Requirement: `index add` SHALL support whole-library selection
The phase-1 indexing surface SHALL support a whole-library selector for explicit indexing requests.

#### Scenario: Index entire library
- **WHEN** the user invokes `index add --all`
- **THEN** the application indexes or upserts the full library scope

### Requirement: `index sync` SHALL default to the currently indexed scope
When no selectors are provided, `index sync` SHALL synchronize every target currently represented in local indexing state.

#### Scenario: Sync without selectors
- **WHEN** the user invokes `index sync` with no collection or item selector
- **THEN** the application syncs the set of targets currently tracked by the local indexing state ledger

### Requirement: Delivery SHALL render non-mutating dry-run reports from semantic orchestration plans
Each phase-1 index workflow SHALL accept `--dry-run`. The delivery layer SHALL invoke the same semantic orchestration planning method used by execution and render its structured plan without performing extraction, cache writes, ledger writes, embedding requests, vector writes, or vector-database reads. The semantic module SHALL provide deterministic plan data but SHALL NOT own CLI rendering or dry-run output formatting.

#### Scenario: Dry-run extraction
- **WHEN** the user invokes `index extract` with `--dry-run`
- **THEN** the application reports each resolved source path, file size, selected extractor configuration, and planned extraction/cache work without changing local state

#### Scenario: Dry-run add with a reusable artifact bundle
- **WHEN** the user invokes `index add` with `--dry-run` and a locally reusable extraction bundle exists
- **THEN** the delivery layer renders the semantic plan's in-memory provider-document/chunk results, including planned chunk count and selected source/chunker configuration, without contacting an embedding or vector service

#### Scenario: Dry-run add requires extraction
- **WHEN** the user invokes `index add` with `--dry-run` for a target without a reusable extraction bundle
- **THEN** the delivery layer renders the semantic plan's planned extraction and later chunk-materialization intent plus the selected source, extractor, and chunker configurations without running extraction
