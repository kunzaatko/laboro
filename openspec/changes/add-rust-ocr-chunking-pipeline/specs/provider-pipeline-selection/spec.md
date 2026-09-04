## ADDED Requirements

### Requirement: Indexing configuration SHALL select one provider-owned capability profile
The indexing configuration SHALL select exactly one extraction-provider profile and its compatible provider-owned chunking configuration. MinerU is the only implemented V1 provider. The abstraction SHALL allow later changes to add additional complete provider-owned pipelines without introducing a global extractor/chunker compatibility matrix or an inferred fallback cascade.

#### Scenario: A MinerU profile is selected
- **WHEN** the user selects a MinerU indexing profile and supported chunking configuration
- **THEN** the job plan reports the selected provider, extractor, and chunking configuration and uses only the compatible MinerU-native document-to-chunk pipeline

### Requirement: Indexing SHALL use only the selected provider pipeline
The system SHALL invoke only the configured provider's extraction, document parsing, chunking, provenance, and payload-materialization behavior. It SHALL NOT substitute another provider automatically.

#### Scenario: MinerU structured output is available
- **WHEN** the Rust indexing pipeline has valid MinerU structured artifacts for a document
- **THEN** it constructs MinerUDocument and uses its MinerU-native chunker and payload materializer

#### Scenario: Selected provider is unavailable
- **WHEN** the configured provider cannot produce a valid artifact bundle or document for a target
- **THEN** the target fails with a structured error identifying that provider and underlying cause, and the system does not attempt another provider

### Requirement: Stored provenance SHALL identify the configured provider pipeline
The system SHALL store the provider, extraction-processing, provider-document, and chunker identities required for invalidation and deterministic point identity. Those identities SHALL NOT change meaning based solely on whether the curated Zotero read capability selected the local or remote backend.

#### Scenario: Query returns a semantically indexed chunk
- **WHEN** a downstream consumer inspects the result payload
- **THEN** it can determine which configured provider and processing identities produced that chunk
