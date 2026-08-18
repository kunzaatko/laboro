## 1. Establish the delivery module boundary

- [ ] 1.1 Inspect current CLI, MCP startup, router, model, and test references; record the exact module-path and visibility changes required for a behavior-preserving move.
- [ ] 1.2 Create the private `delivery` module hierarchy and relocate CLI parsing/dispatch to `delivery::cli` without changing commands or arguments.
- [ ] 1.3 Replace the top-level MCP facade and `library_tools` layout with `delivery::mcp` module declarations and narrowly scoped entry-point re-exports where compilation requires them.

## 2. Organize MCP delivery responsibilities

- [ ] 2.1 Relocate MCP server construction and stdio startup to `delivery::mcp::server`, preserving configuration and startup behavior.
- [ ] 2.2 Relocate MCP tool routing, handler adaptation, and MCP-specific request/response models to `delivery::mcp::tools` and `delivery::mcp::models`, retaining cohesive code when a further split has no clear ownership benefit.
- [ ] 2.3 Update internal imports and visibility so delivery depends only on curated Zotero services/contracts and no Zotero module depends on delivery.

## 3. Preserve contracts and verify the refactor

- [ ] 3.1 Update affected unit tests and test-support re-exports for moved module paths without changing MCP tool schemas, serialized envelopes, or routing expectations.
- [ ] 3.2 Add or retain architectural tests that prevent direct generated-Zotero-SDK access from delivery handlers and prevent reverse dependencies from Zotero to delivery.
- [ ] 3.3 Run `cargo fmt -- --check`, `cargo clippy --locked --all-features --all-targets -- -D warnings --no-deps`, and `cargo nextest run --workspace --locked --all-features`; resolve regressions before marking the change complete.
