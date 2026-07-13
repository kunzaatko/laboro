## ADDED Requirements

### Requirement: OCR cache keys SHALL include attachment content identity and OCR processing identity
The OCR cache key SHALL incorporate the attachment bytes identity together with the MinerU processing configuration and MinerU version.

#### Scenario: Same attachment, same OCR configuration
- **WHEN** the same attachment bytes are processed with the same MinerU version and equivalent OCR options
- **THEN** the pipeline resolves the same OCR cache key and may reuse the existing cached artifact

#### Scenario: Same attachment, different OCR configuration
- **WHEN** the same attachment bytes are processed with different MinerU options or a different MinerU version
- **THEN** the pipeline resolves a different OCR cache key and does not treat the previous cached OCR artifact as equivalent

### Requirement: OCR cache invalidation SHALL be distinct from metadata-only invalidation
The system SHALL invalidate OCR cache reuse based on attachment-content or OCR-processing identity changes rather than on metadata-only Zotero changes.

#### Scenario: Zotero metadata changes only
- **WHEN** the indexed Zotero version changes but the attachment-content identity and OCR processing identity remain unchanged
- **THEN** the existing OCR cache entry may remain valid even if downstream vector payload metadata must be synchronized again

#### Scenario: Attachment content changes
- **WHEN** the attachment-content identity changes
- **THEN** the existing OCR cache entry is no longer valid for reuse for that indexed target

### Requirement: Cached OCR artifacts SHALL use cache-directory storage semantics
The system SHALL store regenerable OCR artifact bundles in the OS cache directory rather than in the durable indexing-state directory.

#### Scenario: Persist completed MinerU ZIP artifact
- **WHEN** the pipeline caches a completed MinerU ZIP artifact bundle
- **THEN** it stores that bundle under the configured application cache directory

### Requirement: The ZIP bundle SHALL be the canonical cached OCR artifact
The cache model SHALL treat the MinerU ZIP bundle as the canonical OCR artifact and SHALL treat extracted or materialized outputs as derivable from that canonical artifact.

#### Scenario: Markdown is needed after a ZIP artifact was cached
- **WHEN** the indexing pipeline needs Markdown or another derived file from a previously cached ZIP artifact
- **THEN** it may derive that materialized output from the canonical ZIP artifact rather than treating the extracted path as the primary cached identity

### Requirement: OCR cache identity SHALL support deterministic cleanup and debugging
The cache model SHALL preserve enough identity information to explain why a cached artifact was reused or invalidated.

#### Scenario: Investigate a cache miss
- **WHEN** the application needs to explain why an OCR artifact was not reused
- **THEN** the cache model can identify whether the mismatch came from attachment-content identity, MinerU option differences, or MinerU version differences
