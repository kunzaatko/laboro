## 1. Compose contract

- [ ] 1.1 Define the compose service inventory for Qdrant, the Rust MCP/indexing service, and the MinerU OCR service layer.
- [ ] 1.2 Define the shared environment variables for endpoints, collection
  names, embedding configuration, service-specific startup settings, and
  Zotero configuration inputs passed to the Rust service without duplicating
  its bounded client-routing policy.

## 2. Persistence and readiness

- [ ] 2.1 Add persistent volumes for Qdrant and any required model or cache directories.
- [ ] 2.2 Add readiness and health checks that reflect service dependencies and startup ordering.

## 3. MCP HTTP transport

- [ ] 3.1 Enable HTTP transport for the Rust MCP server within the compose-managed internal network.
- [ ] 3.2 Add service configuration and documentation that identify the MCP endpoint and readiness behavior for dependent services.

## 4. Operational hardening

- [ ] 4.1 Add snapshot, persistence, or backup guidance for the local Qdrant deployment.
- [ ] 4.2 Define optional future profiles or follow-up tasks for heavier OCR service variants, broader exposure, or stronger network hardening.
- [ ] 4.3 Add compose smoke tests or scripted verification that confirm Qdrant, MinerU, and MCP HTTP readiness and shared environment alignment after stack startup.
- [ ] 4.4 Add a smoke-validation entry point, such as a `just` recipe, that runs the compose-level health and reachability checks for the current phase.
- [ ] 4.5 Verify the compose topology passes Zotero configuration only to the
  Rust service and does not introduce an alternate client, routing, or raw HTTP
  implementation outside the bounded Zotero module.
