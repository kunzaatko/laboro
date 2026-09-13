## ADDED Requirements

### Requirement: Provenance SHALL serve invalidation and synchronization decisions
The canonical provenance model SHALL exist to support invalidation, cache reuse, and synchronization decisions rather than to duplicate full Zotero metadata or generic chunk-location data.

Zotero transport selection is not a provenance dimension: choosing a validated
local or authenticated remote backend through the curated read capability SHALL
NOT by itself change content or OCR provenance semantics.

#### Scenario: Determine whether a semantic record is stale
- **WHEN** the application evaluates whether a semantic record must be refreshed or reindexed
- **THEN** it uses the provenance model to compare source-content and extraction-processing dependencies relevant to invalidation

### Requirement: Orchestration provenance SHALL distinguish invalidation concerns
The ledger-facing provenance model SHALL distinguish shared content provenance from extraction provenance and provider-specific provenance. The composed Qdrant payload SHALL NOT be required to reproduce that typed model; payload providers project relevant retrieval facts into their owned JSON fragments.

#### Scenario: Record content provenance
- **WHEN** the system records provenance for a chunk or indexed record
- **THEN** the content-provenance portion identifies which Zotero item, attachment, and relevant source version the record depends on

#### Scenario: Record extraction provenance
- **WHEN** the system records provenance for a chunk or indexed record
- **THEN** the extraction-provenance portion identifies provider kind, pinned provider package/version, effective processing configuration, and parser schema that produced the provider document

### Requirement: Parent orchestration SHALL own Zotero-derived provenance and metadata
Target resolution and orchestration SHALL own every Zotero metadata field exposed by the curated Zotero domain contract, configured library identity, item identity, attachment identity, and source version. “Full Zotero metadata” SHALL NOT mean raw generated-SDK objects, HTTP responses, or transport/backend internals. They SHALL construct the shared content-provenance input for the provider pipeline. Providers SHALL own only extraction facts and typed provider-local document provenance; they SHALL NOT reinterpret Zotero routing or item metadata.

#### Scenario: A provider-native chunk is materialized
- **WHEN** the selected provider produces a specialized chunk
- **THEN** materialization combines parent-supplied content provenance and Zotero metadata with provider-supplied extraction and provider-local provenance into the canonical persisted record

### Requirement: Provenance SHALL have typed provider-local and ledger forms
Provider-local processing SHALL represent common and provider-specific provenance through typed composition. SQLite SHALL persist concrete provenance needed for invalidation and synchronization. Qdrant SHALL receive only the relevant JSON facts projected by payload-part providers.

#### Scenario: Persist heterogeneous provider records
- **WHEN** SQLite stores chunks from more than one built-in provider
- **THEN** each ledger record carries the concrete provider identity required for invalidation decisions

#### Scenario: Common invalidation logic examines provider provenance
- **WHEN** invalidation logic needs provider-independent facts
- **THEN** it obtains them through the common provenance interface without interpreting provider-specific fields

### Requirement: Provenance SHALL exclude chunk-location and artifact-bundle fields
The canonical provenance model SHALL NOT be the primary container for chunk-location values or artifact-bundle references.

#### Scenario: Chunk location is needed for retrieval
- **WHEN** the application needs the location of a chunk within the source text surface
- **THEN** it obtains that information from the provider-owned chunk payload rather than from ledger provenance

#### Scenario: Cached artifact bundle is needed for OCR reuse
- **WHEN** the application needs to locate the cached OCR artifact bundle
- **THEN** it obtains that information from cache/state records rather than from the provenance model itself

### Requirement: Provenance SHALL distinguish provider-pipeline identity from execution diagnostics
`ProviderId` and extraction-processing identity SHALL identify which configured provider pipeline produced indexed content. Transient execution facts, including temporary workspace paths, process diagnostics, backend routing, and configured execution deadline, SHALL NOT change semantic provenance when the provider and extraction-processing identities are equivalent. V1 has no fallback chain, full-text provider, or metadata-only provider.

#### Scenario: Equivalent MinerU output has different transient execution details
- **WHEN** equivalent pinned MinerU CLI runs use different temporary workspaces or produce different process diagnostics
- **THEN** unchanged extraction-processing identity and equivalent provider-document content remain eligible for equivalent downstream reuse
