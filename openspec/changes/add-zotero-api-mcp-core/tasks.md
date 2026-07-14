## 1. Rust MCP foundation

- [x] 1.1 Create the Rust MCP crate structure and add the dependencies needed for rmcp, async HTTP access, and configuration.
- [x] 1.2 Generate or integrate the Zotero client layer from the OpenAPI schema and document the local-read/web-write routing boundary in code comments and configuration.

## 2. Read tools

- [x] 2.1 Implement the read-side client path for local Zotero item retrieval, child-item retrieval, and metadata-oriented search requests.
- [x] 2.2 Add MCP tools for the initial read surface and return structured responses that preserve Zotero version context.

## 3. Write tools

- [x] 3.1 Implement the web-API write path for partial metadata updates, including API-key handling and write-precondition forwarding.
- [x] 3.2 Add structured conflict and version-mismatch responses for write failures and success responses that surface updated version information.

## 4. Verification

- [x] 4.1 Add tests that prove read tools never use the web write path and write tools never attempt local API writes.
- [x] 4.2 Add tests or fixtures that verify partial-update behavior and explicit conflict handling semantics.
- [x] 4.3 Convert the repository to a Cargo workspace with a dedicated tests member that contains the integration harness, helper binary, and any shared test support code.
- [x] 4.4 Add the read-fixture helper binary in the tests workspace member with `read-tests-bootstrap` and `read-tests-cleanup` subcommands, action logging, and a post-bootstrap reminder to sync Zotero before running read integration tests.
- [x] 4.5 Add nextest-based read integration tests in the tests workspace member that validate the local read path against the seeded read collection and fail clearly when bootstrap or sync prerequisites are missing.
- [x] 4.6 Add a write-test guard that creates isolated write fixtures, supports explicit async cleanup, and performs best-effort RAII cleanup on drop.
- [x] 4.7 Add nextest-based write integration tests in the tests workspace member that exercise partial updates and optimistic-concurrency conflicts against self-created write fixtures and can be selected as a write-focused test group.
- [x] 4.8 Use Progenitor-generated `httpmock` helpers for generated-client unit tests where they improve coverage of request or error-mapping behavior without live HTTP.
- [x] 4.9 Audit and update cargo/nextest test commands that currently assume the main crate only so commands that should exercise the full repository test surface add `--workspace`, then expose the read-focused and write-focused suite entrypoints through `just` recipes.
- [x] 4.10 Update `ARCHITECTURE.md`, `CONTRIBUTING.md`, and other short documentation examples to describe the workspace tests member, the bootstrap/sync/cleanup workflow, and the revised `--workspace` test commands.
