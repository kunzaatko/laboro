## ADDED Requirements

### Requirement: Indexing SHALL prefer structured OCR-derived Markdown
The system SHALL prefer MinerU-derived Markdown as the source text for indexing when that representation is available and valid.

#### Scenario: MinerU Markdown is available
- **WHEN** the Rust indexing pipeline has valid MinerU-derived Markdown for a document
- **THEN** it uses that Markdown as the primary source for chunking and embedding

### Requirement: Indexing SHALL fall back through defined source tiers
The system SHALL use a deterministic fallback order of Zotero full-text and then metadata-only content when preferred structured Markdown is unavailable.

#### Scenario: OCR-derived Markdown is unavailable
- **WHEN** MinerU output is missing or unusable
- **THEN** the indexing pipeline attempts indexing from Zotero full-text before considering a metadata-only fallback

#### Scenario: Text extraction is unavailable
- **WHEN** both structured Markdown and Zotero full-text are unavailable
- **THEN** the indexing pipeline can still create a metadata-only index record if the change configuration allows it

### Requirement: Stored provenance SHALL identify the source tier used
The system SHALL store which source tier produced each indexed chunk or metadata-only record.

#### Scenario: Query returns a semantically indexed chunk
- **WHEN** a downstream consumer inspects the result payload
- **THEN** it can determine whether that chunk originated from MinerU Markdown, Zotero full-text, or metadata-only indexing
