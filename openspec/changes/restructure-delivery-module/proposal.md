## Why

The runtime delivery surface is split between `mcp_server.rs` and the misleadingly named `library_tools.rs`, while the CLI sits alongside them. This obscures the intended thin-adapter boundary and makes the repository harder to navigate before the MCP HTTP transport work expands that surface.

## What Changes

- Reorganize CLI and MCP transport/tool-adapter code under a single internal `delivery` module.
- Replace the current `mcp_server` facade and `library_tools` naming with locations that describe their actual responsibilities.
- Preserve the existing MCP tool names, request/response schemas, stdio behavior, and CLI command behavior.
- Keep delivery code dependent on shared Zotero services, rather than moving business or transport-client logic into handlers.

## Capabilities

### New Capabilities

None. This is a behavior-preserving internal refactor.

### Modified Capabilities

None.

## Impact

- Affects `src/main.rs`, `src/cli.rs`, `src/mcp_server.rs`, `src/library_tools.rs`, and module declarations/imports.
- May require test-path and internal visibility updates, while retaining the existing MCP and CLI public contracts.
- Establishes the delivery boundary that the active MCP HTTP transport change can extend without duplicating server or tool routing responsibilities.
