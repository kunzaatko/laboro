## Why

The project needs a clear, reviewable foundation for Zotero-facing MCP behavior before semantic indexing and deployment concerns are layered on top. The core MCP must formalize the hybrid Zotero access model already established in exploration: use the local Zotero API for reads and search-oriented retrieval, and use the Zotero web API for metadata edits that require write support and optimistic concurrency handling.

## What Changes

- Add a Rust MCP core that exposes Zotero-native read and metadata search tools over a stable MCP interface.
- Add Zotero metadata editing tools that route writes through the Zotero web API rather than the local API.
- Define request and response behavior for item retrieval, item children retrieval, saved-search access, and metadata patch/update flows.
- Define how MCP tools surface Zotero version headers, write preconditions, and conflict errors.
- Establish the boundary between Zotero-native search tools and later semantic retrieval tooling.

## Capabilities

### New Capabilities
- `zotero-read-tools`: Read items, child items, and native Zotero metadata/full-text search inputs from the local Zotero API through MCP tools.
- `zotero-write-tools`: Update Zotero metadata through the web API using explicit write-precondition and conflict-handling semantics.

### Modified Capabilities
None.

## Impact

- Affects the Rust MCP server architecture and tool contracts.
- Depends on the OpenAPI-driven Zotero client generation strategy and the official Zotero write semantics.
- Establishes the non-semantic search plane that later Qdrant and indexing changes must integrate with, but not replace.
