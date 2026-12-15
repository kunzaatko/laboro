## Context

See `proposal.md` for motivation. The implemented command boundary is split across `src/main.rs`, `src/cli.rs`, `src/mcp_server.rs`, and `src/library_tools.rs`. In practice, `mcp_server.rs` is a re-export facade, while `library_tools.rs` owns the rmcp server startup, tool router, tool request/response models, response shaping, and error adaptation. The active compose topology change will add an HTTP MCP transport and needs one discoverable delivery ownership boundary.

The existing Zotero bounded context must remain independent of delivery code. Its driver and curated contracts are the interface that MCP handlers consume. The planned semantic pipeline is deliberately excluded; its module ownership will be determined by its own OpenSpec changes.

## Goals / Non-Goals

**Goals:**
- Establish `src/delivery/` as the internal home for command and MCP transport adapters.
- Make the MCP server, tool routing, and tool models discoverable beneath `delivery::mcp`.
- Preserve all runtime behavior and external CLI/MCP contracts.
- Preserve a one-way dependency direction: delivery adapts shared services; shared service and integration layers do not depend on delivery.

**Non-Goals:**
- Changing tool names, schemas, output envelopes, configuration, or transport behavior.
- Implementing MCP HTTP transport or modifying the active compose topology change.
- Restructuring Zotero, semantic indexing, Qdrant, MinerU, persistence, or future enrichment modules.
- Splitting the package into additional Cargo crates.

## Decisions

### 1. Use a `delivery` module with CLI and MCP subareas

The target internal layout is:

```text
src/
├── main.rs
├── delivery/
│   ├── mod.rs
│   ├── cli.rs
│   └── mcp/
│       ├── mod.rs
│       ├── server.rs
│       ├── tools.rs
│       └── models.rs
└── zotero/
```

`delivery::cli` owns argument parsing and subcommand dispatch. `delivery::mcp::server` owns server construction and transport startup. `delivery::mcp::tools` owns router handlers and adaptation to Zotero shared services. `delivery::mcp::models` owns MCP-specific request/response types and envelope helpers when they can be separated without artificial fragmentation.

This matches responsibility rather than the current filename history, and leaves a clear location for later stdio/HTTP transport selection.

Alternative considered: retain `library_tools.rs` as the tool module and only wrap it in `delivery`. Rejected because its name is misleading and would preserve two competing locations for the MCP surface.

### 2. Keep delivery internal and expose only curated entry points

`delivery` and its implementation submodules remain private or `pub(crate)`. `main.rs` uses a narrow internal entry point. Existing public MCP types needed externally retain only the visibility required by rmcp and the test-support boundary.

Alternative considered: make `delivery` a public library facade. Rejected because this package is a single binary and no reusable external API has been identified.

### 3. Preserve delivery-to-Zotero dependency direction

MCP tool handlers continue to use `ZoteroDriver`, selected read/write services, and curated Zotero contracts. They must not import generated SDK types or reconstruct transport/client selection. The Zotero module must not import delivery code.

Alternative considered: move shared response/error behavior into `zotero`. Rejected because MCP envelopes and tool errors are delivery protocol concerns, not Zotero domain contracts.

### 4. Apply a behavior-preserving file move before future delivery additions

The change relocates and renames code without combining it with HTTP transport or semantic implementation. Existing test coverage is retained and adjusted only for module paths/visibility. This gives subsequent work a stable location and makes regressions attributable.

Alternative considered: defer restructuring until HTTP transport implementation. Rejected because it combines topology/transport changes with a structural move, increasing review and rollback complexity.

## Risks / Trade-offs

- [Broad import/module-path churn] → Keep changes limited to delivery entrypoints and update compiler-reported imports incrementally.
- [Accidental visibility expansion] → Default new modules/items to private; retain existing public visibility only where required.
- [Behavioral drift while extracting helpers] → Prefer mechanical moves first; run MCP serialization and routing tests before optional file splitting.
- [Conflict with active HTTP transport work] → Do not implement HTTP transport here; document `delivery::mcp::server` as its intended extension point.

## Migration Plan

1. Introduce the `delivery` module declarations and relocate CLI code without changing CLI behavior.
2. Relocate MCP startup and router implementation beneath `delivery::mcp`; keep temporary re-exports only if needed for staged compilation.
3. Split server/tool/model code only where the resulting ownership is clear; otherwise retain a cohesive `tools` module.
4. Update internal imports, test-support re-exports, and unit-test module paths.
5. Run formatting, clippy, unit tests, integration-test compilation, and focused MCP serialization/routing tests.
6. Roll back by restoring the prior module declarations and file paths; no data, configuration, or wire-format migration is involved.
