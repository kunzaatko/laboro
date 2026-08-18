## Why

The project needs a reproducible local deployment topology so development and testing do not depend on manually starting multiple services with mismatched configuration. A compose-managed stack should provision the vector backend and related services in a single command while leaving the architecture ready for later remote hosting and MCP HTTP transport.

## What Changes

- Add a compose-based service topology for the project's local development and integration environment.
- Define the required services, volumes, health checks, and network boundaries for Qdrant, MinerU, and the Rust MCP/indexing service.
- Add an HTTP transport plan for the Rust MCP server suitable for compose-based operation.
- Specify environment-variable contracts that keep collection names, embedding configuration, and service endpoints aligned across the stack.
- Define operational guidance for persistence, snapshots, and service readiness ordering.
- Treat Zotero configuration as an application-owned bounded capability: compose
  supplies configuration values but does not recreate Zotero client selection,
  request policy, or local/remote routing in topology logic.

## Capabilities

### New Capabilities
- `local-compose-stack`: Provision the local multi-service stack with Podman Compose using a single command.
- `mcp-http-transport`: Expose the Rust MCP server over HTTP transport within the service topology.

### Modified Capabilities
None.

## Impact

- Affects local development, integration testing, and service orchestration.
- Depends on Qdrant, MinerU service packaging, and Rust MCP/indexing transport decisions.
- Establishes the operational topology that later implementation work will target and validate.
- Depends on `add-zotero-bounded-context` for the Rust service's centralized
  Zotero configuration and capability boundary.
