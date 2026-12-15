## Why

The current Zotero MCP core captures the read/write routing model and concurrency rules, but it does not yet specify the concrete MCP tool schemas for the core Zotero interface. This leaves room for implementation drift toward endpoint-shaped tools, request-scoped library selection, and markdown-only outputs, all of which would make the MCP surface harder for agents to use reliably.

## What Changes

- Define the core Zotero MCP tool catalog for v1 as a small set of domain-level tools rather than one tool per Zotero endpoint.
- Move library identity selection out of per-call tool parameters and treat it as MCP client/server configuration for the active Zotero context.
- Specify the request schema shape for core read, navigation, item mutation, collection mutation, and attachment workflows.
- Specify the response schema shape for core tools, including structured outputs, text mirrors, pagination metadata, provenance/context, warnings, and partial-failure reporting.
- Specify how read tools preserve Zotero version context and how write tools expose optimistic concurrency, conflict responses, and retry guidance.
- Define attachment read and attachment write behavior as part of the v1 core surface.
- Explicitly keep Zotero-native search separate from semantic retrieval and exclude semantic search concerns from this change.

## Capabilities

### New Capabilities
None.

### Modified Capabilities
- `zotero-read-tools`: Expand the read-tool requirements to define the v1 tool catalog, configuration-scoped library selection, structured output contracts, pagination/context rules, and attachment-read behavior.
- `zotero-write-tools`: Expand the write-tool requirements to define the v1 tool catalog, structured mutation outputs, attachment-write behavior, and explicit optimistic-concurrency/conflict contracts for item and collection mutations.

## Impact

- Affects `src/mcp_server.rs` tool boundaries, request/response structs, and error/result envelopes.
- Affects `src/zotero_read_service.rs` and `src/zotero_write_service.rs` because MCP-facing schemas must align with the shared-service contracts without leaking transport details.
- Constrains how client configuration is represented in `src/integrations.rs` and how active-library context is surfaced back in tool results.
- Establishes the contract that later implementation and tests must validate for Zotero-native search, enriched item retrieval, collection navigation, item/collection mutation, and attachment flows.
- Preserves the existing separation between Zotero-native search and the Qdrant-backed semantic-search capability.
