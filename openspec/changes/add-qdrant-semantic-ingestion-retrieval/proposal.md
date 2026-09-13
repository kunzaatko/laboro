## Why

ZoteroMCP needs a configurable Qdrant representation that preserves source-native metadata, supports multiple dense and sparse representations, and does not force every payload provider into one application-wide Rust payload type. The collection configuration must be the source of truth for which payload fields are embedded, which named vectors are stored, and how configured retrieval profiles query them.

## What Changes

- Define each Qdrant point as one deterministic Qdrant point ID, an untyped JSON payload assembled from independent payload-part providers, and configured named vectors.
- Establish the payload layout `zotero.parent_item`, `zotero.attachment`, and a flat `chunk` object supplied by the selected provider/chunker pipeline.
- Add a small payload-part provider trait that emits an owned JSON object plus Qdrant payload-index declarations for the fields it owns; no global application payload schema or full-point Rust struct is introduced.
- Create absent configured collections, add missing named vectors without blocking current synchronization, and reconcile provider-versioned payload indexes against Qdrant collection information before ingesting points; changed index schemas are rebuilt and affected payload/vector memberships are marked stale for `index sync`.
- Define separate local dense and sparse FastEmbed profile namespaces and remote dense embedding profiles. Model strings resolve through the corresponding FastEmbed catalog without an application-maintained model list.
- Let each configured collection vector select one required string payload path and one embedding profile. Profile-specific embedding input does not participate in Qdrant point identity.
- Add configured retrieval profiles that select one or more collection vectors. V1 supports single-vector retrieval and native Qdrant RRF fusion for configured dense/sparse combinations; multivectors are excluded.
- Let `zotero_semantic_search` select a configured retrieval profile and accept the official Qdrant REST filter shape through checked-in Typify-generated Serde/Schemars request types, followed by explicit conversion to the Rust client `Filter` type and no payload-schema validation.
- Add an explicit offline schema-maintenance workflow that pins the supported Qdrant server OpenAPI by immutable commit/checksum, extracts the recursive Filter component graph under `schemas/qdrant/`, and verifies checked-in generated Rust without network access during normal builds.
- Continue using `qdrant-client` with a Qdrant client/server deployment, `async-openai` for remote dense embeddings, FastEmbed for local dense/sparse embeddings, and `tiktoken-rs` for supported dry-run token accounting.

## Capabilities

### New Capabilities
- `qdrant-point-contract`: Configure payload-part assembly, provider-declared payload indexes, collection vectors, and collection compatibility.
- `semantic-search`: Query configured vectors and retrieval profiles through Qdrant while remaining separate from Zotero-native search.

### Modified Capabilities
- `ocr-chunking-abstractions`: Consume its authoritative `PointIdentityInputs`, provider-owned chunk payload/version/index declarations, and deterministic materialization boundary rather than the previous `IndexChunk` payload shape.
- `sqlite-index-state-contract`: Consume its collection-scoped memberships and `VectorSyncPlan`/`ConfirmedVectorSync` handoff while preserving orchestrator-only ledger ownership.

## Impact

- Replaces the prior typed `IndexChunk`-as-payload and single-static-vector design.
- Requires changes to semantic chunk materialization, point identity, payload assembly, embedding configuration, Qdrant collection reconciliation, and MCP semantic-search contracts.
- Adds or activates exact pinned and justified dependencies: `qdrant-client` 1.19.0, FastEmbed 6.0.2 with text-only Rustls/ORT-download features, `async-openai` 0.41.3 with Rustls embedding/middleware features, `tiktoken-rs` 0.12.0, Typify 0.7.0, and Schemars 1.2.2.
- Depends on `add-rust-ocr-chunking-pipeline` for stable attachment targets, provider/extraction/chunker identities, and provider-owned chunk output.
- Consumes the centralized typed application-configuration capability from `add-rust-ocr-chunking-pipeline`; embedding, Qdrant collection, and retrieval modules receive validated namespaced/resolved sub-configurations and never load TOML or configuration environment variables independently.
