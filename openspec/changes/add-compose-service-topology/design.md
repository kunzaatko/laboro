## Context

The compose topology follows the prerequisite bounded Zotero module. Compose
provides the Rust service with configuration values, but the service retains
ownership of Zotero validation, local-first read selection, authenticated
remote fallback, remote-only write selection, and request-execution policy.
No compose service or topology helper recreates those client responsibilities.

The planned application spans multiple cooperating services: a Rust MCP/indexing service, Qdrant, and MinerU. Manual service startup would be fragile and make review and testing difficult. The project also wants the Rust MCP to support HTTP transport in the eventual deployed topology, while keeping the local development stack reproducible with Podman Compose.

The current architecture decision is that the Rust application is one binary with separate `mcp` and `index` subcommands. The compose topology therefore needs to support running that shared binary in different operational roles without implying that they are separate applications.

## Goals / Non-Goals

**Goals:**
- Define a compose-managed local topology that provisions the required services and their persistent state.
- Specify the environment contract that keeps the Rust service, Qdrant, and MinerU aligned.
- Provide a planning-level design for HTTP transport in the Rust MCP server.
- Capture service readiness, health, and persistence expectations.

**Non-Goals:**
- Finalize production-grade networking or public exposure.
- Replace service-specific documentation for Qdrant or MinerU.
- Solve deployment automation outside the compose-managed local stack.

## Decisions

### Decision: Use a compose-managed multi-service local stack
The local development and integration environment will be described as a compose stack rather than as ad hoc service startup instructions.

Rationale:
- The project spans multiple services with aligned configuration requirements.
- A single-command startup path reduces drift and onboarding complexity.

### Decision: Keep service contracts environment-driven
Collection names, embedding configuration, URLs, and transport settings will be aligned through explicit environment variables rather than implicit defaults.

Rationale:
- This makes cross-service configuration reviewable and less brittle.
- It supports later remote-hosting transitions more cleanly.

### Decision: Treat MCP HTTP transport as an internal service boundary first
The initial topology will focus on internal HTTP transport suitable for local compose networking.

Rationale:
- It keeps the initial scope manageable while still enabling service-to-service integration and later externalization.

Alternatives considered:
- Public-by-default HTTP exposure: rejected because it adds unnecessary auth and perimeter concerns too early.

### Decision: Treat MinerU as a first-class external service in the compose topology
The local topology will provision MinerU as an explicit service dependency rather than hiding it behind a Python-owned wrapper.

Rationale:
- The indexing direction now assumes Rust owns orchestration while MinerU remains external.
- This keeps the OCR boundary visible and testable in the same way as Qdrant.

### Decision: Treat `mcp` and `index` as separate runtime roles of one image/binary
The compose topology will model `mcp` and `index` as distinct runtime commands of the same Rust application image rather than as independently designed services.

Rationale:
- The project wants one cohesive Rust application while still running the MCP server and indexing pipeline separately.
- This keeps deployment and configuration aligned while preserving operational separation.

### Decision: Make readiness depend on role-specific prerequisites
The `mcp` and `index` runtime roles will have different readiness expectations even though they share one binary.

Rationale:
- The MCP role primarily needs Zotero-facing clients and semantic query dependencies ready.
- The indexing role additionally depends on MinerU availability, cache/state paths, and collection validation before work begins.

## Risks / Trade-offs

- [Compose stack grows operationally heavy because of OCR services] → Start with a minimal viable stack and make heavier OCR profiles explicit.
- [Cross-service environment drift causes subtle failures] → Centralize environment variables and health checks in the compose contract.
- [HTTP transport semantics in rmcp may evolve during implementation] → Keep the spec focused on externally visible behavior and readiness rather than library-specific internals.
- [One image with multiple roles can hide role-specific failure modes] → Keep role-specific commands, health checks, and dependency assumptions explicit in compose.

## Migration Plan

1. Define the compose service inventory and environment contract.
2. Add persistent volumes and readiness checks.
3. Enable the Rust MCP server’s HTTP transport within the internal compose network.
4. Add optional hardening or profile-based service variants later.

Rollback at the planning stage is limited to revising the deployment contract; no implementation migration is required yet.

## Open Questions

- Which MinerU runtime profile should be the default local compose target for the first indexing slice?
- Which health checks need to be strict blocking dependencies versus advisory startup probes?
