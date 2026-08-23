## ADDED Requirements

### Requirement: Provenance SHALL serve invalidation and synchronization decisions
The canonical provenance model SHALL exist to support invalidation, cache reuse, and synchronization decisions rather than to duplicate full Zotero metadata or generic chunk-location data.

Zotero transport selection is not a provenance dimension: choosing a validated
local or authenticated remote backend through the curated read capability SHALL
NOT by itself change content or OCR provenance semantics.

#### Scenario: Determine whether a semantic record is stale
- **WHEN** the application evaluates whether a semantic record must be refreshed or reindexed
- **THEN** it uses the provenance model to compare source-content and extraction-processing dependencies relevant to invalidation

### Requirement: Provenance SHALL be a nested model
The canonical provenance model SHALL be nested and SHALL distinguish shared content provenance from extraction provenance and provider-specific provenance.

#### Scenario: Record content provenance
- **WHEN** the system records provenance for a chunk or indexed record
- **THEN** the content-provenance portion identifies which Zotero item, attachment, and relevant source version the record depends on

#### Scenario: Record extraction provenance
- **WHEN** the system records provenance for a chunk or indexed record
- **THEN** the extraction-provenance portion identifies provider kind, pinned provider package/version, effective processing configuration, and parser schema that produced the provider document

### Requirement: Parent orchestration SHALL own Zotero-derived provenance and metadata
Target resolution and orchestration SHALL own full Zotero metadata, item identity, attachment identity, source version, and source-tier selection. They SHALL construct the shared content-provenance input for a provider pipeline. Providers SHALL own only extraction facts and typed provider-local document provenance; they SHALL NOT reinterpret Zotero routing, item metadata, or source-tier policy.

#### Scenario: A provider-native chunk is materialized
- **WHEN** the selected provider produces a specialized chunk
- **THEN** materialization combines parent-supplied content provenance and Zotero metadata with provider-supplied extraction and provider-local provenance into the canonical persisted record

### Requirement: Provenance SHALL have typed provider-local and concrete persisted forms
Provider-local processing SHALL represent common and provider-specific provenance through a generic `ChunkProvenance<T>` composition, where `T` supplies the common provider-provenance behavior. The SQLite and Qdrant contract SHALL persist one concrete explicitly tagged provider-provenance union rather than a trait object, untagged JSON, or a generic type whose parameter is unknown at deserialization.

#### Scenario: Persist heterogeneous provider records
- **WHEN** SQLite or Qdrant stores chunks from more than one built-in provider
- **THEN** each record carries an explicit provider discriminator and deserializes through the shared concrete provenance contract

#### Scenario: Common invalidation logic examines provider provenance
- **WHEN** invalidation logic needs provider-independent facts
- **THEN** it obtains them through the common provenance interface without interpreting provider-specific fields

### Requirement: Provenance SHALL exclude chunk-location and artifact-bundle fields
The canonical provenance model SHALL NOT be the primary container for chunk-location values or artifact-bundle references.

#### Scenario: Chunk-location is needed for stable chunk identity
- **WHEN** the application needs the location of a chunk within the source text surface
- **THEN** it obtains that information from the chunk-location value rather than from the provenance model

#### Scenario: Cached artifact bundle is needed for OCR reuse
- **WHEN** the application needs to locate the cached OCR artifact bundle
- **THEN** it obtains that information from cache/state records rather than from the provenance model itself

### Requirement: Provenance SHALL distinguish source-tier semantics from execution diagnostics
The source tier SHALL identify whether indexed content came from rich provider extraction, Zotero full text, or metadata-only fallback. Transient execution facts, including temporary workspace paths, process diagnostics, and configured execution deadline, SHALL NOT change semantic provenance when the extraction-processing identity is equivalent.

#### Scenario: Equivalent MinerU output has different transient execution details
- **WHEN** equivalent pinned MinerU CLI runs use different temporary workspaces or produce different process diagnostics
- **THEN** unchanged extraction-processing identity and equivalent provider-document content remain eligible for equivalent downstream reuse
