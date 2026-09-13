## ADDED Requirements

### Requirement: Indexing configuration SHALL select one provider-owned capability profile
The indexing configuration SHALL select exactly one extraction-provider profile and its compatible provider-owned chunking configuration. MinerU is the only implemented V1 provider. The abstraction SHALL allow later changes to add additional complete provider-owned pipelines without introducing a global extractor/chunker compatibility matrix or an inferred fallback cascade.

Every provider pipeline SHALL expose a stable concrete `ProviderId` used by configuration, extraction-cache keys, provenance, artifact-storage dispatch, provider-document identity, and point-identity inputs. V1 `ProviderId` has one supported value, `mineru`. Removing the former provider/chunker selection matrix SHALL NOT remove provider identity.

#### Scenario: A MinerU profile is selected
- **WHEN** the user selects a MinerU indexing profile and supported chunking configuration
- **THEN** the job plan reports the selected provider, extractor, and chunking configuration and uses only the compatible MinerU-native document-to-chunk pipeline

#### Scenario: Provider identity participates in persistence
- **WHEN** MinerU extraction and materialization produce durable cache or ledger identities
- **THEN** they use the same stable `ProviderId::Mineru` rather than a transport mode, display name, or independently parsed string

### Requirement: Indexing SHALL use only the selected provider pipeline
The system SHALL invoke only the configured provider's extraction, document parsing, chunking, provenance, and payload-materialization behavior. It SHALL NOT substitute another provider automatically.

#### Scenario: MinerU structured output is available
- **WHEN** the Rust indexing pipeline has valid MinerU structured artifacts for a document
- **THEN** it constructs MinerUDocument and uses its MinerU-native chunker and payload materializer

#### Scenario: Selected provider is unavailable
- **WHEN** the configured provider cannot produce a valid artifact bundle or document for a target
- **THEN** the target fails with a structured error identifying that provider and underlying cause, and the system does not attempt another provider

### Requirement: Ledger provenance SHALL identify the configured provider pipeline
The system SHALL store provider, extraction-processing, provider-document, and chunker identities in orchestrator-owned ledger provenance for invalidation and deterministic point identity. These operational identities SHALL NOT be projected into the model-facing `chunk` payload. They SHALL NOT change meaning based solely on whether the curated Zotero read capability selected the local or remote backend.

#### Scenario: Orchestrator evaluates staleness
- **WHEN** orchestration compares current and applied provider processing
- **THEN** it obtains provider and processing identities from ledger provenance rather than the retrieved point payload
