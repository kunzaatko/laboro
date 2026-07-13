## Context

The repository currently contains the Zotero OpenAPI schema and planning infrastructure, but no Rust implementation. Research established a durable architectural constraint: the local Zotero API is appropriate for read-oriented operations, while metadata updates must use the Zotero web API because the local API is read-only. The core MCP therefore needs to define a hybrid routing model early, before semantic retrieval or deployment concerns are added.

## Goals / Non-Goals

**Goals:**
- Define the MCP tool surface for Zotero-native read and metadata-edit operations.
- Keep native Zotero search separate from future semantic search.
- Capture the web API write semantics that matter to clients, especially optimistic concurrency and conflict handling.
- Create a stable boundary for later Qdrant-backed semantic retrieval to build around.
- Establish shared internal Zotero service boundaries that both MCP handlers and indexing workflows can reuse.

**Non-Goals:**
- Implement semantic search or indexing.
- Finalize deployment topology or HTTP hosting details.
- Specify low-level Rust module layout beyond the boundaries needed for planning.

## Decisions

### Decision: Use a hybrid Zotero access model
The MCP core will route read-oriented tools to the local Zotero API and metadata writes to the Zotero web API.

Rationale:
- This matches the actual API capabilities discovered during research.
- It preserves the fast local-read workflow without blocking metadata edits.

Alternatives considered:
- Web API only: simpler, but weaker for local-first discovery and unnecessary for read flows.
- Local API for writes: rejected because the current local API is read-only.

### Decision: Model read and write tools as separate capability families
Read/search tools and write/update tools will be specified independently.

Rationale:
- The transport targets, authentication requirements, and failure semantics differ significantly.
- This reduces the risk of hiding write preconditions inside a generic “update item” abstraction.

Alternatives considered:
- A single Zotero tool family with internal routing: simpler on paper, but less explicit and harder to reason about in specs and client usage.

### Decision: Make MCP handlers thin adapters over shared Zotero services
The Rust implementation will expose MCP tools as thin adapters over shared internal Zotero read and write services rather than embedding Zotero business logic directly in the MCP layer.

Rationale:
- The indexing pipeline also needs Zotero read behavior for source selection and fallback tiers.
- Shared services reduce drift between MCP-visible behavior and indexing-visible behavior.
- This keeps the public MCP surface separate from internal orchestration concerns.

Alternatives considered:
- Let internal orchestration call MCP tools: rejected because it couples implementation internals to the public tool surface.

### Decision: Treat PATCH as the primary metadata-edit path
The change will center metadata edits on partial-update semantics and reserve full replacement for explicit flows.

Rationale:
- Zotero’s PUT semantics remove unspecified fields, which is dangerous for LLM-driven callers.
- PATCH better matches common metadata maintenance workflows.

Alternatives considered:
- PUT as the default write path: rejected because of accidental field loss risk.

### Decision: Surface Zotero versioning and conflicts explicitly
The MCP contract will carry forward write preconditions, version headers, and conflict/error states rather than hiding them.

Rationale:
- Zotero’s `If-Unmodified-Since-Version`, `Zotero-Write-Token`, and `Last-Modified-Version` semantics are core to safe writes.
- Hiding them would make clients less predictable and harder to recover.

## Risks / Trade-offs

- [Read-after-write inconsistency between local and web views] → Document the split clearly and allow later changes to add stronger reconciliation behavior if needed.
- [Clients may misuse full-replacement updates] → Emphasize PATCH-style operations in the core tool surface and require explicit opt-in for full replacement.
- [Two API targets increase implementation complexity] → Keep the split architectural and explicit in the design rather than treating it as an implementation detail.
- [Shared service boundaries may tempt over-generalization] → Keep the internal service interfaces focused on actual reuse between MCP and indexing rather than building a generic repository abstraction too early.

## Migration Plan

1. Generate or adopt the Rust Zotero client boundary from the OpenAPI schema.
2. Implement read-only MCP tools against the local API.
3. Implement write tools against the web API with explicit precondition handling.
4. Validate that later semantic-search changes consume the core tool contracts without altering them.

Rollback is straightforward at the planning stage because this change defines contracts only.

## Open Questions

- Which initial read tools should ship in the first implementation slice beyond list/get/children/search?
- Should saved-search management remain in the core change or move to a later follow-up once the main item flows are implemented?
