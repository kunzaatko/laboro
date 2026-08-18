## 1. Boundary contracts and module ownership

- [ ] 1.1 Inventory MCP and generated SDK types crossing Zotero service,
  driver, or client boundaries.
- [ ] 1.2 Define concrete Zotero contracts for consumer-facing read options,
  results, content, versions/pages, write outcomes, conflicts, and errors.
- [ ] 1.3 Create private `zotero` submodules and a curated `pub(crate)` facade;
  keep SDK inclusion, request policy, typed clients, verification, and generic
  service internals private.
- [ ] 1.4 Move the completed driver implementation behind the boundary without
  changing typed composition, local-first selection, fallback, or write routing.

## 2. Consumer adaptation

- [ ] 2.1 Update `library_tools` to map MCP schemas to/from Zotero contracts;
  remove all MCP imports from Zotero services.
- [ ] 2.2 Map SDK responses to contracts before they leave `zotero`; remove SDK
  types from MCP schemas and consumer-facing contracts.
- [ ] 2.3 Expose only concrete capability methods/contracts required by future
  ingestion; do not expose raw clients, builders, or generic services.

## 3. Verification

- [ ] 3.1 Add tests proving MCP/SDK types do not cross the curated surface and
  indexing can use read capabilities without client access.
- [ ] 3.2 Preserve routing tests for local-first reads, remote fallback, no
  reselection after failure, and remote-only writes.
- [ ] 3.3 Add mapping tests for existing MCP fields, pages/versions, partial
  failures, and conflict results.
- [ ] 3.4 Run `cargo fmt -- --check`,
  `cargo clippy --locked --all-features --all-targets -- -D warnings --no-deps`,
  and `cargo nextest run --workspace --locked --all-features`.
