## ADDED Requirements

### Requirement: Extraction artifact cache keys SHALL include attachment content identity and extraction processing identity
The extraction artifact cache key SHALL incorporate attachment bytes identity together with provider kind, pinned provider package/version, the normalized effective extraction arguments, and provider-document parser schema version. Application-generated source and output workspace paths, execution deadline, and diagnostics SHALL NOT affect the key.

The cache MAY reuse an identical bundle across configured Zotero libraries because byte identity plus complete extraction-processing identity determines the provider artifact and no Zotero metadata is cached. Library identity SHALL remain mandatory in ledger targets and Qdrant point identity so shared artifact reuse cannot merge state or memberships.

#### Scenario: Same attachment, same OCR configuration
- **WHEN** the same attachment bytes are processed with the same pinned provider version, equivalent effective arguments, and provider-document parser schema
- **THEN** the pipeline resolves the same extraction-artifact cache key and may reuse the existing cached artifact

#### Scenario: Same attachment, different OCR configuration
- **WHEN** the same attachment bytes are processed with a different provider, effective arguments, pinned provider version, or provider-document parser schema
- **THEN** the pipeline resolves a different cache key and does not treat the previous extraction artifact as equivalent

#### Scenario: Two libraries contain byte-identical attachments
- **WHEN** two library-scoped targets have identical attachment bytes and extraction-processing identity
- **THEN** they may reuse one extraction artifact while retaining distinct library-scoped ledger targets and Qdrant point IDs

### Requirement: Extraction cache invalidation SHALL depend on extraction inputs
The system SHALL invalidate extraction artifact reuse based on attachment-content or extraction-processing identity changes.

#### Scenario: Attachment content changes
- **WHEN** the attachment-content identity changes
- **THEN** the existing OCR cache entry is no longer valid for reuse for that indexed target

### Requirement: Cached extraction artifacts SHALL use cache-directory storage semantics
The system SHALL store regenerable extraction artifact bundles in the OS cache directory rather than in the durable indexing-state directory.

#### Scenario: Persist completed MinerU ZIP artifact
- **WHEN** the pipeline caches a completed MinerU ZIP artifact bundle
- **THEN** it stores that bundle under the configured application cache directory

### Requirement: Artifact names SHALL be safe normalized relative paths
Every retained artifact name SHALL be a non-empty normalized relative POSIX path. Collection and cache loading SHALL reject absolute paths, parent traversal, platform drive prefixes, NUL, duplicate normalized names, non-regular files, and symbolic links. V1 SHALL NOT impose arbitrary artifact count or byte-size quotas.

#### Scenario: ZIP contains duplicate normalized names
- **WHEN** cache loading encounters two entries that normalize to the same artifact name
- **THEN** the cache entry is invalid rather than allowing one entry to overwrite another

### Requirement: Cache publication SHALL be atomic and concurrency-safe
The cache SHALL write a unique temporary ZIP in the final cache directory, finish and close it successfully, and atomically rename it to the deterministic destination. When an equivalent destination already exists because of a concurrent writer, the cache SHALL validate and reuse the existing entry rather than overwrite it. Extraction-stage ledger completion SHALL occur only after validated retention succeeds.

#### Scenario: Process exits before publication
- **WHEN** ZIP construction fails or the process exits before atomic rename
- **THEN** no partial archive is visible at the deterministic cache destination and extraction-stage ledger completion is not recorded

#### Scenario: Two writers publish the same cache identity
- **WHEN** concurrent equivalent extractions race to publish one deterministic cache key
- **THEN** one valid archive is retained and the other writer validates and reuses it without overwriting the destination

### Requirement: The provider artifact bundle SHALL be the canonical cached extraction artifact
The cache model SHALL treat the complete MinerU CLI output bundle as the canonical provider artifact bundle and SHALL treat parsed provider documents and materialized provider renderings as derivable outputs.

#### Scenario: Provider document or Markdown is needed after an output bundle was cached
- **WHEN** the indexing pipeline needs a parsed provider document, Markdown, or another derived output from a cached MinerU CLI output bundle
- **THEN** it may derive that output from the canonical bundle rather than treating a materialized path as the primary cached identity

### Requirement: Provider parsing SHALL validate reusable artifact bundles
The cache SHALL retain provider artifacts as opaque named entries. Cache loading SHALL complete ZIP traversal and CRC validation before provider parsing. A canonical MinerU bundle is valid for publication and reuse only when it contains one unambiguous canonical Markdown artifact and exactly one valid supported `content_list_v2` artifact. MinerU document construction and chunking consume only `content_list_v2`; Markdown remains a required retained bundle artifact for a later resource endpoint rather than a current chunking input. Missing, ambiguous, or malformed required artifacts invalidate the cache entry.

#### Scenario: Cached bundle is unavailable but source attachment remains available
- **WHEN** deterministic payload reconstruction finds a missing or invalid retained bundle and the resolved source PDF remains available
- **THEN** the orchestrator plans extraction, provider-document reconstruction, rechunking, complete payload replacement, and any affected vector synchronization

#### Scenario: Cached bundle and source attachment are unavailable
- **WHEN** deterministic payload reconstruction finds no valid retained bundle and cannot resolve the source PDF
- **THEN** the target fails without modifying its existing Qdrant points or advancing its successful ledger generation

#### Scenario: A cached MinerU bundle is malformed
- **WHEN** a cached MinerU bundle does not contain exactly the required supported structured artifact
- **THEN** the invalid cache entry is removed and is not treated as a reusable provider document; orchestration re-extracts when the source PDF remains available and otherwise preserves the last successful indexed generation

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
