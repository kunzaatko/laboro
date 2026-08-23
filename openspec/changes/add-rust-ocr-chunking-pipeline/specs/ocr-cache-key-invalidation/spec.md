## ADDED Requirements

### Requirement: Extraction artifact cache keys SHALL include attachment content identity and extraction processing identity
The extraction artifact cache key SHALL incorporate attachment bytes identity together with provider kind, pinned provider package/version, the normalized effective extraction arguments, and provider-document parser schema version. Application-generated source and output workspace paths, execution deadline, and diagnostics SHALL NOT affect the key.

#### Scenario: Same attachment, same OCR configuration
- **WHEN** the same attachment bytes are processed with the same pinned provider version, equivalent effective arguments, and provider-document parser schema
- **THEN** the pipeline resolves the same extraction-artifact cache key and may reuse the existing cached artifact

#### Scenario: Same attachment, different OCR configuration
- **WHEN** the same attachment bytes are processed with a different provider, effective arguments, pinned provider version, or provider-document parser schema
- **THEN** the pipeline resolves a different cache key and does not treat the previous extraction artifact as equivalent

### Requirement: Extraction cache invalidation SHALL be distinct from metadata-only invalidation
The system SHALL invalidate extraction artifact reuse based on attachment-content or extraction-processing identity changes rather than metadata-only Zotero changes.

#### Scenario: Zotero metadata changes only
- **WHEN** the indexed Zotero version changes but the attachment-content identity and OCR processing identity remain unchanged
- **THEN** the existing OCR cache entry may remain valid even if downstream vector payload metadata must be synchronized again

#### Scenario: Attachment content changes
- **WHEN** the attachment-content identity changes
- **THEN** the existing OCR cache entry is no longer valid for reuse for that indexed target

### Requirement: Cached extraction artifacts SHALL use cache-directory storage semantics
The system SHALL store regenerable extraction artifact bundles in the OS cache directory rather than in the durable indexing-state directory.

#### Scenario: Persist completed MinerU ZIP artifact
- **WHEN** the pipeline caches a completed MinerU ZIP artifact bundle
- **THEN** it stores that bundle under the configured application cache directory

### Requirement: The provider artifact bundle SHALL be the canonical cached extraction artifact
The cache model SHALL treat the complete MinerU CLI output bundle as the canonical provider artifact bundle and SHALL treat parsed provider documents and materialized provider renderings as derivable outputs.

#### Scenario: Provider document or Markdown is needed after an output bundle was cached
- **WHEN** the indexing pipeline needs a parsed provider document, Markdown, or another derived output from a cached MinerU CLI output bundle
- **THEN** it may derive that output from the canonical bundle rather than treating a materialized path as the primary cached identity

### Requirement: Provider parsing SHALL validate reusable artifact bundles
The cache SHALL retain provider artifacts as opaque named entries. Before a cached bundle is accepted for provider-document reuse, provider-local parsing SHALL validate the required supported artifacts and return a structured parsing failure for missing, ambiguous, or malformed inputs.

#### Scenario: A cached MinerU bundle is malformed
- **WHEN** a cached MinerU bundle does not contain exactly the required supported structured artifact
- **THEN** provider-document derivation fails structurally and the bundle is not treated as a valid reusable provider document

### Requirement: Cache reuse SHALL not suppress required downstream rematerialization
A reusable extraction bundle SHALL not by itself make chunk materialization, planned embedding, or payload synchronization current. A changed chunker identity/configuration SHALL preserve extraction-bundle reuse while requiring new chunk planning and later ingestion.

#### Scenario: Chunker configuration changes after extraction
- **WHEN** attachment content and extraction processing remain equivalent but the selected chunker configuration changes
- **THEN** the pipeline reuses the valid extraction bundle and plans chunk rematerialization rather than rerunning extraction

### Requirement: Extraction cache identity SHALL support deterministic cleanup and debugging
The cache model SHALL preserve enough identity information to explain why a cached artifact was reused or invalidated.

#### Scenario: Investigate a cache miss
- **WHEN** the application needs to explain why an OCR artifact was not reused
- **THEN** the cache model can identify whether the mismatch came from attachment-content identity, provider identity/configuration/version, or provider-document parser schema differences

### Requirement: Rendering cache identity SHALL remain independent of chunk identity
The system MAY cache deterministic document renderings, but rendering cache identity SHALL include renderer identity, version, and policy and SHALL NOT invalidate extraction artifacts or chunks by itself.

#### Scenario: Markdown renderer policy changes
- **WHEN** only the Markdown renderer version or policy changes
- **THEN** the system may regenerate the Markdown view while reusing the provider document and existing chunks
