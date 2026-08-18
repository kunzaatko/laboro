## Context

The completed driver change establishes correct interaction semantics:
`ZoteroDriver` owns configuration and verified typed clients; reads select a
validated local service first and authenticated remote service second; writes
remain remote-only. It does not by itself prevent MCP types or generated SDK
types leaking into shared services.

OCR/chunking needs attachment content and metadata, not HTTP clients. Qdrant
needs canonical payload values and provenance, not transport objects. MCP needs
protocol schemas while staying a thin adapter.

## Goals / Non-Goals

**Goals:** hide transport/generated-client details; expose concrete
capability-oriented read/write surfaces; preserve existing routing; separate
domain DTOs from MCP and SDK types; give pipeline work explicit dependency rules.

**Non-Goals:** change MCP tool envelopes; change routing/retries/verification;
introduce `dyn ReadService` or speculative traits; split into multiple crates;
implement OCR, Qdrant, Compose, or indexing features.

## Decision: Bounded `zotero` module with curated capability facade

The completed driver implementation SHALL be organized beneath a private
`zotero` module. Its root SHALL provide the only `pub(crate)` Zotero surface;
all implementation modules remain private.

```text
src/
├── cli.rs                         # parsing and thin dispatch
├── mcp_server.rs                  # MCP server composition
├── library_tools.rs               # MCP schemas and thin adapters
├── zotero/
│   ├── mod.rs                     # curated pub(crate) facade
│   ├── contracts.rs               # concrete DTOs, options, outcomes, errors
│   ├── driver.rs                  # ZoteroDriver and backend selection
│   ├── service.rs                 # generic service + selected read facade
│   ├── client.rs                  # generated SDK execution policy
│   ├── local.rs                   # LocalClient<Validated>
│   ├── remote.rs                  # RemoteClient<Authenticated>
│   └── generated.rs               # generated SDK inclusion/private adapters
└── indexing/
    ├── mod.rs                     # indexing orchestration facade
    ├── ingest.rs                  # Zotero capability consumer
    ├── ocr.rs
    ├── chunking.rs
    ├── state.rs
    └── retrieval.rs
```

This is an ownership map, not a requirement to move unrelated pipeline stubs in
this change. `zotero::mod` re-exports only `ZoteroDriver`, concrete read/write
capability methods, DTOs, outcomes, and domain errors. It does not re-export
SDK types, request builders, policy objects, local/remote client types, state
markers, or generic service internals.

## Decision: Own shared data at the Zotero domain boundary

`zotero::contracts` SHALL own concrete consumer-facing types for identifiers,
metadata, bundles and expansions, attachment/full-text content, read options,
versions/pages, write outcomes, partial failures, conflicts, and domain errors.
Generated types are mapped inside `zotero`. `library_tools` owns only MCP JSON
schema, protocol naming, and result-envelope assembly.

## Decision: Preserve concrete typed routing internally

```text
ZoteroDriver
  ├── ZoteroService<LocalClient<Validated>>
  └── ZoteroService<RemoteClient<Authenticated>>

read: concrete selected facade over local | remote
write: concrete remote-only facade
```

The selected-read enum preserves one-time local-first selection and remains;
it is not replaced by `dyn ReadService`. Traits stay restricted to justified
capability bounds and existing/future runtime seams.

## Decision: Constrain dependencies

```text
CLI / library_tools / indexing::ingest
                ↓
      zotero curated capability surface
                ↓
  zotero private driver/service/client/generated internals
```

- `zotero` SHALL NOT import MCP router/request/response models.
- `indexing::ingest` uses concrete Zotero contracts/capability methods only;
  never `library_tools`, MCP types, SDK types, request builders, or client types.
- OCR, chunking, state, and retrieval receive domain values from orchestration,
  not Zotero transport objects.

## Migration Plan

1. Complete and validate the driver change.
2. Inventory MCP and SDK types crossing Zotero boundaries.
3. Define contracts and map current behavior to them.
4. Establish private submodules and curated facade mechanically.
5. Convert `library_tools` to schema/domain mapping only.
6. Add boundary, mapping, and routing-regression tests.
7. Apply the amended pipeline changes.

## Risks

- DTO mapping can omit MCP fields: inventory fields and add mapping tests.
- A facade can become a god object: group concrete operations by capability.
- File moves can hide behavioral drift: stage contracts before mechanical moves.
