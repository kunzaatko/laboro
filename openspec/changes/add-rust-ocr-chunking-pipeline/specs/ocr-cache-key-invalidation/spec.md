## ADDED Requirements

### Requirement: Extraction artifact cache keys SHALL include Zotero attachment freshness and extraction processing identity
The extraction artifact cache key SHALL incorporate deterministic `AttachmentFreshnessIdentity` together with provider ID, pinned provider package/version, ordered effective extraction arguments, and provider-document parser-schema identity. Application-generated source/output workspace paths, execution deadline, diagnostics, and a locally computed full-file digest SHALL NOT affect the key.

Extraction-processing identity SHALL include exact canonical package-coordinate bytes `mineru[all]==3.4.5` and the accepted user extra-argument vector after rejecting application-owned input/output/API-routing flags. Every retained argument token SHALL be encoded byte-for-byte in original order as a UTF-8 string with unsigned 32-bit big-endian byte length. Tokens SHALL NOT be sorted, shell-parsed, alias-normalized, deduplicated, or reconstructed from display text. Two effective argument vectors are equivalent only when they have the same number of tokens and every token is byte-equal at the same index.

#### Scenario: Same attachment, same OCR configuration
- **WHEN** the same Zotero attachment freshness metadata is processed with the same provider ID/version, byte-identical ordered effective argument vector, and provider-document parser schema
- **THEN** the pipeline resolves the same extraction-artifact cache key and may reuse the existing cached artifact

#### Scenario: Same attachment, different OCR configuration
- **WHEN** the same attachment freshness identity is processed with a different provider, effective arguments, pinned provider version, or provider-document parser schema
- **THEN** the pipeline resolves a different cache key and does not treat the previous extraction artifact as equivalent

### Requirement: Extraction cache invalidation SHALL depend on extraction inputs
The system SHALL invalidate extraction artifact reuse based on attachment-freshness or extraction-processing identity changes. V1 explicitly accepts Zotero freshness metadata as the staleness authority and does not hash complete PDF bytes solely to discover changes.

#### Scenario: Attachment freshness changes
- **WHEN** any present component of `AttachmentFreshnessIdentity`—filename, `md5`, `mtime`, or known byte length—changes
- **THEN** the existing OCR cache entry is no longer valid for reuse for that indexed target

#### Scenario: Observation source changes without file freshness change
- **WHEN** local/Web source kind, `Zotero-Server-ID`, or source-specific object version changes while `AttachmentFreshnessIdentity` remains equivalent
- **THEN** cursor or metadata-refresh state may change but the extraction cache entry remains eligible for reuse

### Requirement: Cached extraction artifacts SHALL use cache-directory storage semantics
The system SHALL store regenerable extraction artifact bundles in the OS cache directory rather than in the durable indexing-state directory.

#### Scenario: Persist completed MinerU ZIP artifact
- **WHEN** the pipeline caches a completed MinerU ZIP artifact bundle
- **THEN** it stores that bundle under the configured application cache directory

### Requirement: Cache entries SHALL expose filesystem-derived lifecycle states
The cache adapter SHALL classify each deterministic key as `missing`, `publishing`, `valid`, or `invalid` from its final ZIP, unique temporary ZIPs, publication lock, and validation result. These states SHALL NOT require another SQLx table. A reader SHALL serve only a `valid` final ZIP; path existence alone SHALL NOT imply validity.

#### Scenario: Final ZIP exists but fails validation
- **WHEN** cache load finds a deterministic final path whose ZIP or required artifacts are invalid
- **THEN** the adapter classifies it as `invalid`, removes it, and treats the key as requiring regeneration

#### Scenario: No cache files exist
- **WHEN** a key has no final ZIP, live publication lock, or temporary publisher file
- **THEN** the adapter classifies it as `missing`

### Requirement: Artifact names SHALL be safe normalized relative paths
Every retained artifact name SHALL be a non-empty normalized relative POSIX path. Collection and cache loading SHALL reject absolute paths, parent traversal, platform drive prefixes, NUL, duplicate normalized names, non-regular files, and symbolic links. V1 SHALL NOT impose arbitrary artifact count or byte-size quotas.

#### Scenario: ZIP contains duplicate normalized names
- **WHEN** cache loading encounters two entries that normalize to the same artifact name
- **THEN** the cache entry is invalid rather than allowing one entry to overwrite another

### Requirement: Cache publication SHALL be atomic and concurrency-safe
The cache SHALL write a unique temporary ZIP in the final cache directory, finish and close it, call `sync_all`, and completely validate it before publication. A publisher SHALL acquire a same-key publication lock through atomic create-if-absent before finalization. While holding the lock it SHALL never overwrite a valid final ZIP: an existing final ZIP is validated and reused if valid, or removed if invalid before the temporary ZIP is atomically renamed. The lock SHALL contain owner/process and start-time diagnostics but SHALL NOT affect cache identity. Extraction-stage ledger completion SHALL occur only after the final ZIP validates successfully.

The cache SHALL treat a publication lock older than one hour as stale, remove stale lock/temporary files during cache open or publication, and permit a new publisher. Cache production and ZIP validation SHALL occur without holding a SQLx transaction.

#### Scenario: Process exits before publication
- **WHEN** ZIP construction fails or the process exits before atomic rename
- **THEN** no partial archive is visible at the deterministic cache destination and extraction-stage ledger completion is not recorded

#### Scenario: Two writers publish the same cache identity
- **WHEN** concurrent equivalent extractions race to publish one deterministic cache key
- **THEN** one valid archive is retained and the other writer validates and reuses it without overwriting the destination

#### Scenario: Publisher exits while holding a lock
- **WHEN** a publication lock and temporary ZIP exceed the stale-publication threshold
- **THEN** a later cache operation removes those orphaned files and may publish a newly validated archive

### Requirement: The provider artifact bundle SHALL be the canonical cached extraction artifact
The cache model SHALL treat the complete MinerU CLI output bundle as the canonical provider artifact bundle and SHALL treat parsed provider documents and materialized provider renderings as derivable outputs.

#### Scenario: Provider document or Markdown is needed after an output bundle was cached
- **WHEN** the indexing pipeline needs a parsed provider document, Markdown, or another derived output from a cached MinerU CLI output bundle
- **THEN** it may derive that output from the canonical bundle rather than treating a materialized path as the primary cached identity

### Requirement: Provider parsing SHALL validate reusable artifact bundles
The cache SHALL retain provider artifacts as opaque named entries. Cache loading SHALL complete ZIP traversal and CRC validation before provider parsing. A canonical MinerU bundle is valid for publication and reuse only when it contains one unambiguous canonical Markdown artifact and exactly one valid supported `content_list_v2` artifact. MinerU document construction and chunking consume only `content_list_v2`; Markdown remains a required retained bundle artifact for a later resource endpoint rather than a current chunking input. Missing, ambiguous, or malformed required artifacts invalidate the cache entry.

Required-artifact discovery SHALL operate on safe normalized relative POSIX paths and be case-sensitive. A Markdown candidate is any regular-file path whose basename ends exactly in `.md`. A structured candidate is any regular-file path whose basename ends exactly in `_content_list_v2.json`. Nested paths are eligible. Exactly one candidate of each kind is required; two or more candidates are ambiguous regardless of name preference or identical content, and no preferred-path guessing is permitted.

#### Scenario: Cached bundle is unavailable but source attachment remains available
- **WHEN** deterministic payload reconstruction finds a missing or invalid retained bundle and the resolved source PDF remains available
- **THEN** the orchestrator plans extraction, provider-document reconstruction, rechunking, complete payload replacement, and any affected vector synchronization

#### Scenario: Cached bundle and source attachment are unavailable
- **WHEN** deterministic payload reconstruction finds no valid retained bundle and cannot resolve the source PDF
- **THEN** the target fails without modifying its existing Qdrant points or advancing its successful ledger generation

#### Scenario: A cached MinerU bundle is malformed
- **WHEN** a cached MinerU bundle does not contain exactly the required supported structured artifact
- **THEN** the invalid cache entry is removed and is not treated as a reusable provider document; orchestration re-extracts when the source PDF remains available and otherwise preserves the last successful indexed generation

#### Scenario: Output contains two Markdown candidates
- **WHEN** two normalized regular-file basenames end in `.md`
- **THEN** extraction/cache validation fails as ambiguous even if their bytes are identical

### Requirement: Cache reuse SHALL not suppress required downstream rematerialization
A reusable extraction bundle SHALL not by itself make chunk materialization, planned embedding, or payload synchronization current. A changed chunker identity/configuration SHALL preserve extraction-bundle reuse while requiring new chunk planning and later ingestion.

#### Scenario: Chunker configuration changes after extraction
- **WHEN** attachment freshness and extraction processing remain equivalent but the selected chunker configuration changes
- **THEN** the pipeline reuses the valid extraction bundle and plans chunk rematerialization rather than rerunning extraction

### Requirement: Extraction cache identity SHALL support deterministic cleanup and debugging
The cache model SHALL preserve enough identity information to explain why a cached artifact was reused or invalidated.

#### Scenario: Investigate a cache miss
- **WHEN** the application needs to explain why an OCR artifact was not reused
- **THEN** the cache model can identify whether the mismatch came from attachment-freshness identity, provider identity/configuration/version, or provider-document parser-schema differences

### Requirement: Rendering cache identity SHALL remain independent of chunk identity
The system MAY cache deterministic document renderings, but rendering cache identity SHALL include renderer identity, version, and policy and SHALL NOT invalidate extraction artifacts or chunks by itself.

#### Scenario: Markdown renderer policy changes
- **WHEN** only the Markdown renderer version or policy changes
- **THEN** the system may regenerate the Markdown view while reusing the provider document and existing chunks
