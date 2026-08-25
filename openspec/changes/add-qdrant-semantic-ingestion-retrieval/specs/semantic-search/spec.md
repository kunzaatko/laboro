## ADDED Requirements

### Requirement: Semantic search SHALL use Qdrant as a separate retrieval plane
The system SHALL execute semantic search against Qdrant and SHALL keep that behavior distinct from Zotero-native metadata or full-text search.

#### Scenario: Caller performs semantic search
- **WHEN** a caller submits a semantic query
- **THEN** the MCP queries Qdrant rather than the Zotero APIs

#### Scenario: Caller performs Zotero-native search
- **WHEN** a caller requests a Zotero-native metadata or full-text search
- **THEN** the MCP does not route that request through the semantic-search capability

### Requirement: Semantic search SHALL support the initial typed filter set
The system SHALL allow semantic queries to be constrained by library identity, Zotero item identity, collection membership, attachment identity when present, and explicit source mode. V1 SHALL validate filter inputs against this fixed typed filter set and SHALL reject unsupported provenance, provider, page, and namespaced chunk-metadata filters.

The semantic retrieval plane SHALL use stored canonical payload contracts. It
SHALL NOT depend on MCP schemas, generated Zotero SDK types, raw Zotero
clients, or Zotero backend-selection behavior to execute a query.

#### Scenario: Filter by Zotero item key
- **WHEN** a semantic query includes an item-level filter
- **THEN** the MCP limits retrieval to chunks associated with that item

#### Scenario: Filter by collection membership
- **WHEN** a semantic query includes a collection filter
- **THEN** the MCP limits retrieval to chunks whose stored metadata matches that collection membership

#### Scenario: Unsupported future filter is requested
- **WHEN** a caller requests a provenance, provider, page, or namespaced chunk-metadata filter
- **THEN** the MCP returns a structured unsupported-filter error without issuing an unbounded Qdrant filter query

### Requirement: Semantic search results SHALL preserve chunk provenance
The system SHALL return semantic search results with chunk text, retrieval score, parent linkage, and sufficient provenance to identify the source document and Zotero item.

The provenance returned by semantic search SHALL retain the canonical
source-tier and invalidation meaning produced during ingestion; local versus
remote Zotero backend selection SHALL NOT alter that meaning by itself.

#### Scenario: Return a chunk match
- **WHEN** Qdrant returns a semantic match
- **THEN** the MCP response includes the matched chunk, score, parent attachment or item identity, and provenance fields required for follow-up processing without exposing embedding-profile or named-vector implementation details

### Requirement: Semantic retrieval integration validation SHALL be supported after the retrieval phase
The implementation SHALL support integration tests that verify dense semantic queries, metadata filters, and collection-contract failures against a real or compose-managed Qdrant instance.

#### Scenario: Run semantic-search integration tests
- **WHEN** the semantic retrieval phase is complete
- **THEN** the project can run integration tests that verify ingest-or-fixture-backed semantic queries, filter behavior, and contract mismatch failures before the phase is considered complete
