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

### Decision: Use a dedicated workspace tests member for Zotero verification
The implementation will evolve from a single-crate layout to a Cargo workspace that keeps the production application in the main crate and places integration-test support in a dedicated tests workspace member.

Rationale:
- The planned verification flow now includes test-only binaries, helper modules, and integration suites that should not blur the production CLI surface.
- A dedicated tests member provides a clear home for seeded fixtures, test-support binaries, and integration harness code without forcing test-only concerns into the runtime crate.
- The production-facing architecture remains centered on the main `zotero-mcp` binary even as the repository gains workspace structure for verification.

Alternatives considered:
- Keep a single crate and add test-only subcommands to the main binary: rejected because it mixes operator-facing verification tooling into the production CLI surface.
- Keep a single crate with only `tests/` integration crates: rejected because the read-fixture bootstrap/cleanup flow needs a first-class test-support binary and shared test harness code.

### Decision: Split read and write integration fixtures
Read integration tests and write integration tests will use different fixture lifecycle models.

Read integration tests use a seeded read collection that is prepared ahead of the test run by a test-support binary. Write integration tests create and mutate their own collections and items during the test run.

Rationale:
- Read-path validation needs stable, known content that can be verified through the local Zotero API after the user performs a sync.
- Write-path validation should avoid shared mutable fixtures so tests remain self-sustained and concurrency/conflict assertions are isolated.

Alternatives considered:
- Reuse one shared collection for both read and write integration tests: rejected because write tests would make read fixtures unstable and introduce cross-test coupling.

### Decision: Manage read fixtures through a logged helper binary with an explicit sync boundary
The tests workspace will ship a test-support binary with `read-tests-bootstrap` and `read-tests-cleanup` subcommands.

`read-tests-bootstrap` creates or refreshes the seeded read collection and logs each action it performs. At the end of bootstrap it prints a reminder that the user must sync Zotero before running the read integration suite. `read-tests-cleanup` removes the seeded read fixtures and logs the cleanup steps it performs.

Rationale:
- The read suite depends on content being visible through the local-read path, which may lag behind web writes until the user syncs.
- Logging the bootstrap actions makes the fixture lifecycle auditable when a test environment drifts.

Alternatives considered:
- Seed read fixtures inside the test process: rejected because the required sync boundary makes the setup partially operator-driven rather than purely test-driven.

### Decision: Use a hybrid explicit-cleanup plus RAII cleanup model for write tests
Write integration tests will create isolated test collections and items at runtime through a guard object that owns the cleanup contract.

The guard provides explicit cleanup so async/network teardown failures can be reported as test failures, and it also performs best-effort cleanup on drop as a panic-safety fallback.

Rationale:
- Remote-resource cleanup should be awaitable and error-reporting when tests complete normally.
- A drop-based fallback reduces fixture leaks when a test aborts mid-flow.

Alternatives considered:
- Rely only on `Drop`: rejected because async teardown cannot be awaited in `Drop` and cleanup failures would be silent or hard to report.
- Rely only on explicit cleanup calls: rejected because panics or early returns would leak resources more easily.

### Decision: Use Progenitor-generated HTTP mocks for client-level unit tests
Unit tests that exercise generated Zotero client interactions without live HTTP will use Progenitor's generated `httpmock` helpers from build output where that provides meaningful coverage.

Rationale:
- The repo already uses Progenitor for the Zotero web client, so generated typed mocks keep unit tests aligned with the OpenAPI surface.
- This keeps client-level unit tests fast and deterministic while live integration tests continue to exercise real Zotero behavior.

Alternatives considered:
- Hand-written ad hoc HTTP stubs for the same surface: rejected as a first choice because generated helpers reduce drift from the schema-defined API surface.

## Risks / Trade-offs

- [Read-after-write inconsistency between local and web views] → Document the split clearly and allow later changes to add stronger reconciliation behavior if needed.
- [Clients may misuse full-replacement updates] → Emphasize PATCH-style operations in the core tool surface and require explicit opt-in for full replacement.
- [Two API targets increase implementation complexity] → Keep the split architectural and explicit in the design rather than treating it as an implementation detail.
- [Shared service boundaries may tempt over-generalization] → Keep the internal service interfaces focused on actual reuse between MCP and indexing rather than building a generic repository abstraction too early.
- [Workspace test member adds repository-shape complexity] → Keep the production runtime boundary centered on the main crate and confine test-only binaries and harness code to the tests member.
- [Read fixture bootstrap may drift from local state] → Make bootstrap logging and post-bootstrap sync reminders explicit, and require cleanup commands for the seeded read collection.
- [Write tests may leak remote resources on hard failures] → Combine explicit async cleanup with a best-effort RAII fallback and isolate fixtures per test or per test run.
- [Workspace migration may break existing single-crate test commands] → Track documentation and command updates explicitly, including adding `--workspace` to commands meant to exercise all members.

## Migration Plan

1. Generate or adopt the Rust Zotero client boundary from the OpenAPI schema.
2. Implement read-only MCP tools against the local API.
3. Implement write tools against the web API with explicit precondition handling.
4. Introduce the workspace-based verification harness, including the tests member, seeded read fixture bootstrap flow, self-sustained write fixtures, and unit-test HTTP mocks.
5. Update architecture and contributor documentation so the workspace structure and workspace-aware test commands are explicit.
6. Validate that later semantic-search changes consume the core tool contracts without altering them.

Rollback is straightforward at the planning stage because this change defines contracts only.

## Open Questions

- Which initial read tools should ship in the first implementation slice beyond list/get/children/search?
- Should saved-search management remain in the core change or move to a later follow-up once the main item flows are implemented?
- Should the tests workspace use a dedicated crate name for the helper binary and harness library, or should those remain implementation details captured only in tasks?
