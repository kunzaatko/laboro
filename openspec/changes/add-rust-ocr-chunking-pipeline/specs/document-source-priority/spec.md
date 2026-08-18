## ADDED Requirements

### Requirement: Indexing SHALL prefer ContentProvider extraction results
The system SHALL prefer a valid ContentProvider result as the source for chunking and embedding when available. It SHALL select a compatible provider-native chunker or a versioned Document projection path.

#### Scenario: MinerU structured output is available
- **WHEN** the Rust indexing pipeline has valid MinerU structured artifacts for a document
- **THEN** it constructs MinerUDocument and uses either a compatible MinerU-native chunker or its Document projection as the primary source for chunking and embedding

### Requirement: Indexing SHALL fall back through defined source tiers
The system SHALL use a deterministic fallback order of Zotero full-text and then metadata-only content when preferred rich extraction is unavailable.

When the pipeline needs Zotero full-text or metadata-only content, it SHALL
obtain concrete domain values through the curated Zotero read capability
defined by the prerequisite `zotero-module-boundary` capability. It SHALL NOT
depend on MCP schemas, generated SDK types, raw clients, or local/remote
backend-selection internals.

#### Scenario: Rich extraction is unavailable
- **WHEN** provider output is missing, unusable, or cannot construct the selected compatible provider document or Document projection
- **THEN** the indexing pipeline attempts indexing from Zotero full-text before considering a metadata-only fallback

#### Scenario: Text extraction is unavailable
- **WHEN** both ContentProvider extraction and Zotero full text are unavailable
- **THEN** the indexing pipeline can still create a metadata-only index record if the change configuration allows it

### Requirement: Stored provenance SHALL identify the source tier used
The system SHALL store which source tier produced each indexed chunk or metadata-only record.

The recorded source tier SHALL distinguish rich provider extraction, Zotero full-text,
and metadata-only content. It SHALL NOT change meaning based solely on whether
the curated Zotero read capability selected the local or remote backend.

#### Scenario: Query returns a semantically indexed chunk
- **WHEN** a downstream consumer inspects the result payload
- **THEN** it can determine whether that chunk originated from provider extraction, Zotero full text, or metadata-only indexing
