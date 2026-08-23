## ADDED Requirements

### Requirement: Indexing configuration SHALL select one explicit compatible source mode and provider-owned capability profile
The indexing configuration SHALL select exactly one explicit source mode, an extractor/provider profile when that mode requires extraction, and a compatible provider-owned chunking profile. It SHALL NOT expose an independently resolved source-selector component, infer a source fallback, or permit a global provider/chunker compatibility matrix.

#### Scenario: A MinerU profile is selected
- **WHEN** the user selects a MinerU indexing profile and supported chunking configuration
- **THEN** the job plan reports that selected source mode, extractor, and chunking configuration and uses only the compatible MinerU-native document-to-chunk pipeline

### Requirement: Indexing SHALL use only the selected source mode
The system SHALL use only the source mode selected in the indexing configuration. A rich-provider mode SHALL invoke that provider's native document-to-chunk pipeline; a Zotero-full-text mode or metadata-only mode SHALL use only its corresponding curated Zotero domain values. The system SHALL NOT substitute another source mode automatically.

#### Scenario: MinerU structured output is available
- **WHEN** the Rust indexing pipeline has valid MinerU structured artifacts for a document
- **THEN** it constructs MinerUDocument and uses its MinerU-native chunker as the primary source for chunking and embedding

#### Scenario: Selected source is unavailable
- **WHEN** the selected source mode cannot provide valid content for a target
- **THEN** the target fails with a structured error identifying the selected mode and underlying cause, and the system does not attempt another source mode

### Requirement: Stored provenance SHALL identify the explicitly selected source mode used
The system SHALL store which explicit source mode produced each indexed chunk or metadata-only record.

The recorded source tier SHALL distinguish rich provider extraction, Zotero full-text,
and metadata-only content. It SHALL NOT change meaning based solely on whether
the curated Zotero read capability selected the local or remote backend.

#### Scenario: Query returns a semantically indexed chunk
- **WHEN** a downstream consumer inspects the result payload
- **THEN** it can determine whether that chunk originated from provider extraction, Zotero full text, or metadata-only indexing
