## ADDED Requirements

### Requirement: Indexing configuration SHALL select a compatible provider-owned capability profile
The indexing configuration SHALL select an extractor/provider profile and a compatible provider-owned chunking profile. It SHALL NOT expose an independently resolved source-selector component or a global provider/chunker compatibility matrix.

#### Scenario: A MinerU profile is selected
- **WHEN** the user selects a MinerU indexing profile and supported chunking configuration
- **THEN** the job plan reports that selected extractor and chunking configuration and uses only the compatible MinerU-native document-to-chunk pipeline

### Requirement: Indexing SHALL prefer a configured ContentProvider result when available
The system SHALL prefer a valid result from the configured ContentProvider as the source for chunking and later embedding when available. It SHALL invoke that provider's native chunking pipeline.

#### Scenario: MinerU structured output is available
- **WHEN** the Rust indexing pipeline has valid MinerU structured artifacts for a document
- **THEN** it constructs MinerUDocument and uses its MinerU-native chunker as the primary source for chunking and embedding

### Requirement: Indexing SHALL fall back through defined source tiers
The system SHALL use a deterministic fallback order of Zotero full-text and then metadata-only content when preferred rich extraction is unavailable.

When the pipeline needs Zotero full-text or metadata-only content, it SHALL
obtain concrete domain values through the curated Zotero read capability
defined by the prerequisite `zotero-module-boundary` capability. It SHALL NOT
depend on MCP schemas, generated SDK types, raw clients, or local/remote
backend-selection internals.

#### Scenario: Rich extraction is unavailable
- **WHEN** provider output is missing, unusable, or cannot construct the selected provider document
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
