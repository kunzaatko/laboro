## ADDED Requirements

### Requirement: Provenance SHALL serve invalidation and synchronization decisions
The canonical provenance model SHALL exist to support invalidation, cache reuse, and synchronization decisions rather than to duplicate full Zotero metadata or generic chunk-location data.

#### Scenario: Determine whether a semantic record is stale
- **WHEN** the application evaluates whether a semantic record must be refreshed or reindexed
- **THEN** it uses the provenance model to compare source-content and OCR-processing dependencies relevant to invalidation

### Requirement: Provenance SHALL be a nested model
The canonical provenance model SHALL be nested and SHALL distinguish content provenance from OCR provenance.

#### Scenario: Record content provenance
- **WHEN** the system records provenance for a chunk or indexed record
- **THEN** the content-provenance portion identifies which Zotero item, attachment, and relevant source version the record depends on

#### Scenario: Record OCR provenance
- **WHEN** the system records provenance for a chunk or indexed record
- **THEN** the OCR-provenance portion identifies which OCR pipeline implementation and OCR-processing identity produced the source text surface

### Requirement: Provenance SHALL exclude chunk-location and artifact-bundle fields
The canonical provenance model SHALL NOT be the primary container for chunk-location values or artifact-bundle references.

#### Scenario: Chunk-location is needed for stable chunk identity
- **WHEN** the application needs the location of a chunk within the source text surface
- **THEN** it obtains that information from the chunk-location value rather than from the provenance model

#### Scenario: Cached artifact bundle is needed for OCR reuse
- **WHEN** the application needs to locate the cached OCR artifact bundle
- **THEN** it obtains that information from cache/state records rather than from the provenance model itself
