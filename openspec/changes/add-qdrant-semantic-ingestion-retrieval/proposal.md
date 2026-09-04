## Why

ZoteroMCP needs a configurable Qdrant representation that preserves source-native metadata, supports multiple dense and sparse representations, and does not force every payload provider into one application-wide Rust payload type. The collection configuration must be the source of truth for which payload fields are embedded, which named vectors are stored, and how configured retrieval profiles query them.

## What Changes

- Define each Qdrant point as one deterministic Qdrant point ID, an untyped JSON payload assembled from independent payload-part providers, and configured named vectors.
- Establish the payload layout `zotero.parent_item`, `zotero.attachment`, and a flat `chunk` object supplied by the selected provider/chunker pipeline.
- Add a small payload-part provider trait that emits an owned JSON object plus Qdrant payload-index declarations for the fields it owns; no global application payload schema or full-point Rust struct is introduced.
- Reconcile provider-declared payload indexes against Qdrant collection information before ingesting points, creating missing compatible indexes and rejecting conflicting declarations.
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
None.

## Impact

- Replaces the prior typed `IndexChunk`-as-payload and single-static-vector design.
- Requires changes to semantic chunk materialization, point identity, payload assembly, embedding configuration, Qdrant collection reconciliation, and MCP semantic-search contracts.
- Adds or activates `qdrant-client`, FastEmbed, `async-openai`, and `tiktoken-rs`; each dependency must be pinned and justified.
- Depends on `add-rust-ocr-chunking-pipeline` for stable attachment targets, provider/extraction/chunker identities, and provider-owned chunk output.
