## Context

The archived `add-zotero-api-mcp-core` change and the current `zotero-read-tools` / `zotero-write-tools` specs already establish the hybrid routing model: read-oriented Zotero MCP behavior uses the local API, while metadata writes use the web API with explicit concurrency controls. The current Rust implementation reflects that boundary through thin MCP handlers over `ZoteroReadService` and `ZoteroWriteService`, but the MCP-facing tool contracts still reflect an early shape with request-scoped `library_type` and `library_id` parameters and narrowly scoped tool functions.

Research into the Python Zotero MCP reference, the MCP tools specification, and the Zotero API documentation showed a consistent direction for a durable v1 contract:

- the MCP instance should operate against one active configured Zotero library rather than requiring per-call library selection,
- the tool surface should be a small set of domain-level workflows rather than a mirror of raw Zotero endpoints,
- outputs should be normalized structured results with a short text mirror rather than markdown-only payloads, and
- versioning, routing, pagination, and conflict behavior need to be specified explicitly so implementation does not drift into transport-shaped APIs.

## Goals / Non-Goals

**Goals:**
- Define the exact v1 core Zotero MCP tool catalog for non-semantic workflows.
- Make active library identity part of MCP client/server configuration rather than tool parameters.
- Define stable input-shape patterns for search, item retrieval, collection navigation, item/collection mutation, and attachment workflows.
- Define a common output pattern that preserves context, versioning, warnings, pagination, and partial failures.
- Preserve the existing architecture invariants: thin MCP adapters, local-read/web-write routing, and separation from semantic retrieval.
- Include attachment read and attachment write capabilities in the core v1 surface.

**Non-Goals:**
- Implement semantic search, embeddings, or Qdrant-backed retrieval.
- Expose every Zotero REST endpoint as a separate MCP tool.
- Support switching between user/group/feed libraries within one MCP session.
- Define saved-search CRUD, streaming notifications, or global tag-administration workflows in v1.
- Specify raw Rust type names or exact internal module layouts beyond the boundaries required by the public contract.

## Decisions

### Decision: Fix the active Zotero library in MCP configuration
The MCP server will be configured for one active Zotero library context, and core tools will not accept `library_id`, `library_type`, user IDs, or group IDs as per-call inputs.

Every core tool result will instead include structured execution context containing at least:

- the active library identity,
- the backend source used for the operation (`local-api` or `web-api`), and
- the most relevant Zotero version context available for the request.

Rationale:
- MCP guidance places connection and access-boundary concerns in configuration rather than in repeated tool inputs.
- The user explicitly selected the single-library model for this MCP.
- Repeating library identity in every call increases error-proneness and hides the true server boundary.

Alternatives considered:
- Session-level library switching tool: rejected for v1 because it introduces mutable session state and is unnecessary for the agreed deployment model.
- Per-call library parameters: rejected because they make tool schemas noisier and couple business requests to connection context.

### Decision: Use a compact domain-level core tool catalog
The v1 core surface will expose exactly eight domain tools:

- `zotero_search_items`
- `zotero_get_items`
- `zotero_list_collections`
- `zotero_list_tags`
- `zotero_get_attachment_content`
- `zotero_write_items`
- `zotero_write_collections`
- `zotero_write_attachments`

These tools intentionally group related Zotero operations behind domain concepts rather than mirroring one endpoint per route.

Rationale:
- A small tool set improves discoverability for MCP clients and LLMs.
- Zotero item workflows naturally combine tags, notes, relations, and collection membership instead of treating them as independent CRUD domains.
- Attachment access and file writes are important enough to be explicit first-class tools.

Alternatives considered:
- Endpoint-mirroring tool surface: rejected because it would create many thin tools, expose transport details, and degrade agent ergonomics.
- One generic `zotero_action` tool: rejected because it would collapse unrelated verbs into an ambiguous schema.

### Decision: Standardize read inputs around explicit domain objects
Read tools will use a small number of repeated schema patterns instead of flat endpoint-style argument bags.

The required input patterns are:

- `zotero_search_items`: `query`, `filters`, `sort`, `page`, `include`
- `zotero_get_items`: `item_keys`, `include`
- `zotero_list_collections`: `scope`, `page`, `include`
- `zotero_list_tags`: `filters`, `page`, `include`
- `zotero_get_attachment_content`: `target`, `content`, optional `page`

`target` for attachment reads will be an explicit discriminated object so the request can distinguish between attachment-key access and parent-item-based resolution without ambiguous unions.

Rationale:
- Research showed that flat permissive parameter bags are convenient in Python but drift toward weak validation and client ambiguity.
- MCP best practices favor explicit required structure, enums, and cursor pagination.

Alternatives considered:
- Flat parameter lists per tool: rejected because they become large optional bags as include/filter options grow.
- Free-form JSON passthrough to Zotero endpoints: rejected because it mirrors transport concerns instead of domain intent.

### Decision: Standardize writes around discriminated batch operation arrays
Write tools will accept arrays of explicit operation objects rather than one request shape per low-level write route.

The required mutation patterns are:

- `zotero_write_items`: `operations[]` over item-centric verbs such as `create`, `patch`, `trash`, `create_note`, `patch_note`, `set_relations`, `update_collections`, and tag mutations
- `zotero_write_collections`: `operations[]` over collection verbs such as `create`, `rename`, `reparent`, and `trash`
- `zotero_write_attachments`: `operations[]` over attachment/file verbs such as `attach_file`, `replace_file`, and `trash`

Each operation object will be discriminated by an explicit `op` field. Batch-level `options` may carry behavior such as `atomic`, `dry_run`, and create-time library preconditions where applicable.

Rationale:
- This preserves a small tool count while keeping mutation verbs explicit and validateable.
- Zotero batch limits and MCP ergonomics both favor a domain-batch model over many separate tools.

Alternatives considered:
- Separate tool per mutation verb: rejected because it expands the public surface too much.
- One untyped patch document: rejected because it hides operation semantics and makes conflict handling unclear.

### Decision: Require rich normalized outputs with a common envelope
All core tools will return structured normalized results plus a short text mirror. The primary structured result shape will include:

- `summary`
- `context` (library identity, backend source, relevant version context, and retrieval metadata)
- domain result data (`items`, `collections`, `tags`, `attachments`, or `results`)
- `warnings`
- `partial_failures`
- pagination metadata when applicable (`returned`, `next_cursor`, and counts when known)

The specification will require explicit `outputSchema` coverage for structured results and will forbid markdown-only primary outputs.

Rationale:
- MCP guidance strongly favors structured results with text compatibility mirrors.
- The Python reference shows the value of fused workflows but loses too much machine-readability by returning markdown-only payloads.

Alternatives considered:
- Markdown-only output: rejected because it is weaker for programmatic follow-up and self-correction.
- Raw Zotero JSON passthrough: rejected because it leaks backend payloads and omits MCP-oriented context.

### Decision: Preserve explicit routing and optimistic concurrency semantics
The tool contracts will preserve the existing routing boundary and make concurrency semantics explicit:

- read tools use the local API,
- write tools use the Zotero web API,
- write operations against existing objects require explicit expected-version inputs,
- successful writes return updated version context,
- conflicts return machine-readable retry information, and
- native Zotero search remains separate from semantic retrieval.

For creates, the design allows a request-level expected library version when the caller wants a library-wide precondition; when that is absent, the implementation may use write-token-based idempotency internally without surfacing transport headers as tool parameters.

Rationale:
- These constraints are already encoded in the project architecture and current shared services.
- Research showed that hiding version preconditions or routing details would make writes less predictable and harder to recover.

Alternatives considered:
- Let the server silently refetch and retry conflicts: rejected because it obscures conflict semantics and can overwrite concurrent user changes.
- Merge native and semantic search behind one tool: rejected because the project already treats them as separate retrieval planes.

### Decision: Keep v1 intentionally narrower than the full Zotero API
The spec will explicitly exclude saved-search CRUD, streaming notifications, global tag deletion, and other endpoint-specific or administrative behaviors from the v1 core surface.

Rationale:
- The goal is an assistant-optimized Zotero MCP, not a complete REST wrapper.
- A smaller, opinionated core is easier to validate and harder to misuse.

Alternatives considered:
- Expose everything up front: rejected because it would create scope creep before the core tool contracts stabilize.

## Risks / Trade-offs

- [A fixed active-library configuration reduces multi-library flexibility] → Accept the limitation in v1 and surface library context in every response so future multi-library support can be added deliberately rather than accidentally.
- [Domain-level tools may feel broader than raw endpoints] → Use discriminated operation objects and explicit include/filter sections so the schemas remain validateable and readable.
- [Rich structured outputs add schema-design overhead] → Treat that overhead as intentional because it prevents markdown-only drift and improves agent interoperability.
- [Attachment writes may reveal Zotero file-upload complexity] → Keep the public contract at the workflow level and allow the implementation to orchestrate the underlying upload protocol internally.
- [Batch write tools can mix successes and failures] → Require per-operation result reporting, warnings, and partial-failure structures instead of pretending the batch is all-or-nothing.
- [Current implementation already exposes request-scoped library parameters] → Make migration explicit in tasks and update handlers/service adapters together so old schemas do not linger.

## Migration Plan

1. Add proposal/design/spec deltas for `zotero-read-tools` and `zotero-write-tools` that define the new v1 tool catalog and schema rules.
2. Update the MCP-layer request/response structs to match the new public contract, removing request-scoped library identity from tool inputs.
3. Align shared-service adapters so they read active-library context from configuration while still surfacing version/routing context in results.
4. Implement normalized response envelopes, pagination metadata, warnings, and structured conflict results across the core tools.
5. Add or update tests to validate the exact tool names, schema-required fields, routing behavior, and conflict/output contracts.
6. Preserve separation from semantic retrieval by leaving Qdrant-related behavior in its own capability and implementation path.

Rollback is low-risk at the planning stage because this change defines contracts rather than deployed runtime migrations.

## Open Questions

- None for proposal approval. The design intentionally fixes the v1 direction so implementation can proceed without revisiting the core tool-shape decisions.
