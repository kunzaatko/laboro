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
The phase-1 indexing surface SHALL expose explicit extraction, add/upsert planning, and synchronization behavior as separate subcommands. `index extract` and `index add` SHALL each require exactly one of `--collection <name>`, `--item <id-or-key>`, or `--all`. `index add` SHALL additionally require `--into <configured-qdrant-collection>` so every new synchronization scope has one unambiguous collection binding. `index sync` SHALL accept neither target selectors nor `--into` in V1 and SHALL operate on every ledger-tracked library/target/collection scope.

#### Scenario: Explicit extraction request
- **WHEN** the user invokes `index extract` for a selected scope
- **THEN** the application resolves the same targets used by indexing, persists successful extraction artifacts and extraction-stage state, and does not chunk, embed, or vector-upsert solely because of that command

#### Scenario: Explicit indexing request
- **WHEN** the user invokes `index add` with one target selector and one configured `--into` collection
- **THEN** the application performs explicit indexing or upsert behavior for the selected scope

#### Scenario: Synchronize existing index state
- **WHEN** the user invokes `index sync`
- **THEN** the application synchronizes content that is already represented in local indexing state

#### Scenario: Explicit workflow has no selector
- **WHEN** the user invokes `index extract` or `index add` without exactly one target selector
- **THEN** delivery rejects the command before target resolution

#### Scenario: Explicit workflow has conflicting selectors
- **WHEN** the user supplies more than one of `--collection`, `--item`, and `--all`
- **THEN** delivery rejects the command as invalid rather than merging selector scopes

#### Scenario: Sync receives a selector
- **WHEN** the user supplies `--collection`, `--item`, `--all`, or `--into` to `index sync`
- **THEN** delivery rejects the unsupported V1 command shape

#### Scenario: Add omits or names an unknown Qdrant collection
- **WHEN** `index add` omits `--into` or names a collection absent from static configuration
- **THEN** delivery returns an invalid-request error before target resolution or side effects

### Requirement: Phase-1 indexing SHALL support collection and item selectors
The phase-1 `extract` and `add` surfaces SHALL support selectors for a Zotero collection name and for a specific Zotero parent item. A collection name SHALL resolve to exactly one stable Zotero collection key, include all descendant collections recursively, and deduplicate reachable parent items by stable item key. Ambiguous collection names SHALL fail without side effects.

#### Scenario: Index a collection
- **WHEN** the user invokes `index add --collection <name>`
- **THEN** the application resolves the unique collection key, traverses descendants, deduplicates parent items, and indexes all compatible PDF attachment targets

#### Scenario: Index a specific item
- **WHEN** the user invokes `index add --item <id-or-key>`
- **THEN** the application indexes or upserts the selected item

#### Scenario: Collection name is ambiguous
- **WHEN** more than one Zotero collection matches the supplied name
- **THEN** target resolution fails with guidance that the name must resolve uniquely

#### Scenario: Collection traversal reaches one item repeatedly
- **WHEN** descendant collections or memberships expose the same parent item more than once
- **THEN** the resolver plans that parent item once and resolves its compatible attachments once

### Requirement: `index add` SHALL support whole-library selection
The phase-1 indexing surface SHALL support a whole-library selector for explicit indexing requests.

#### Scenario: Index entire library
- **WHEN** the user invokes `index add --all`
- **THEN** the application indexes or upserts the full library scope

### Requirement: `index sync` SHALL default to the currently indexed scope
`index sync` SHALL synchronize every target currently represented in local indexing state, including targets marked stale because a configured collection gained a named vector or a provider payload version changed.

#### Scenario: Sync without selectors
- **WHEN** the user invokes `index sync` with no collection or item selector
- **THEN** the application syncs the set of targets currently tracked by the local indexing state ledger

### Requirement: Empty explicit selections SHALL produce a successful no-work plan
When a valid explicit selector resolves no parent items or no compatible PDF attachments, planning SHALL succeed with zero work and one brief warning. It SHALL NOT create ledger rows or side effects.

#### Scenario: Selected collection has no compatible PDF attachments
- **WHEN** `index extract` or `index add` resolves a valid scope with no compatible targets
- **THEN** delivery reports a successful no-work plan with a brief warning

### Requirement: Delivery SHALL render non-mutating dry-run reports from semantic orchestration plans
Each phase-1 index workflow SHALL accept `--dry-run`. The delivery layer SHALL invoke the same semantic orchestration planning method used by execution and render its structured plan without performing extraction, cache writes, ledger writes, embedding requests, vector writes, or vector-database reads. The semantic module SHALL provide deterministic plan data but SHALL NOT own CLI rendering or dry-run output formatting.

#### Scenario: Dry-run extraction
- **WHEN** the user invokes `index extract` with `--dry-run`
- **THEN** the application reports each resolved source path, file size, selected extractor configuration, and planned extraction/cache work without changing local state

#### Scenario: Dry-run add with a reusable artifact bundle
- **WHEN** the user invokes `index add` with `--dry-run` and a locally reusable extraction bundle exists
- **THEN** the delivery layer renders the semantic plan's in-memory provider-document/chunk results, including planned chunk count and selected source/chunker configuration, without contacting an embedding or vector service

#### Scenario: Dry-run reports synchronization collection
- **WHEN** `index add --dry-run --into <configured-qdrant-collection>` resolves one or more targets
- **THEN** each planned target reports the configured Qdrant collection that scopes its ledger generation and memberships

#### Scenario: Dry-run add requires extraction
- **WHEN** the user invokes `index add` with `--dry-run` for a target without a reusable extraction bundle
- **THEN** the delivery layer renders the semantic plan's planned extraction and later chunk-materialization intent plus the selected source, extractor, and chunker configurations without running extraction
