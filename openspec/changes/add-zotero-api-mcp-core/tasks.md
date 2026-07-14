## 1. Rust MCP foundation

- [x] 1.1 Create the Rust MCP crate structure and add the dependencies needed for rmcp, async HTTP access, and configuration.
- [ ] 1.2 Generate or integrate the Zotero client layer from the OpenAPI schema and document the local-read/web-write routing boundary in code comments and configuration.

## 2. Read tools

- [ ] 2.1 Implement the read-side client path for local Zotero item retrieval, child-item retrieval, and metadata-oriented search requests.
- [ ] 2.2 Add MCP tools for the initial read surface and return structured responses that preserve Zotero version context.

## 3. Write tools

- [ ] 3.1 Implement the web-API write path for partial metadata updates, including API-key handling and write-precondition forwarding.
- [ ] 3.2 Add structured conflict and version-mismatch responses for write failures and success responses that surface updated version information.

## 4. Verification

- [ ] 4.1 Add tests that prove read tools never use the web write path and write tools never attempt local API writes.
- [ ] 4.2 Add tests or fixtures that verify partial-update behavior and explicit conflict handling semantics.
- [ ] 4.3 Add nextest-based integration tests against a dedicated Zotero test collection that exercise the read-path behavior and can be selected as a read-focused test group.
- [ ] 4.4 Add nextest-based integration tests against the same dedicated Zotero test collection that exercise the write-path behavior, including optimistic-concurrency conflicts, and can be selected as a write-focused test group.
- [ ] 4.5 Add `just` recipes that run the read-focused and write-focused Zotero integration suites independently.
