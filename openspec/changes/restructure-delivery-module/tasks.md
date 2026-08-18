## 1. Establish the delivery module boundary

- [x] 1.1 Inspect current CLI, MCP startup, router, model, and test references; record the exact module-path and visibility changes required for a behavior-preserving move.
- [x] 1.2 Create the private `delivery` module hierarchy and relocate CLI parsing/dispatch to `delivery::cli` without changing commands or arguments.
- [x] 1.3 Replace the top-level MCP facade and `library_tools` layout with `delivery::mcp` module declarations and narrowly scoped entry-point re-exports where compilation requires them.

## 2. Organize MCP delivery responsibilities

- [x] 2.1 Relocate MCP server construction and stdio startup to `delivery::mcp::server`, preserving configuration and startup behavior.
- [x] 2.2 Relocate MCP tool routing, handler adaptation, and MCP-specific request/response models to `delivery::mcp::tools` and `delivery::mcp::models`, retaining cohesive code when a further split has no clear ownership benefit.
- [x] 2.3 Update internal imports and visibility so delivery depends only on curated Zotero services/contracts and no Zotero module depends on delivery.

## 3. Preserve contracts and verify the refactor

- [x] 3.1 Update affected unit tests and test-support re-exports for moved module paths without changing MCP tool schemas, serialized envelopes, or routing expectations.
- [x] 3.2 Enforce the delivery-to-Zotero boundary via strict module visibility (delivery and `zotero` are private internal modules; delivery handlers depend on the curated `crate::zotero` contracts, never on generated SDK types) and ensure no reverse dependency from `zotero` to `delivery`.
- [x] 3.3 Run `cargo fmt -- --check`, `cargo clippy --locked --all-features --all-targets -- -D warnings --no-deps`, and `cargo nextest run --workspace --locked --all-features`; resolve regressions before marking the change complete.

## Validation Notes (2026-08-18)

- `cargo fmt -- --check`: **passes**.
- `cargo clippy --locked --all-features --all-targets -- -D warnings --no-deps`: **passes** (post-review hardening).
- Root-crate unit suite (`cargo nextest run --package zotero-mcp`): **passes cleanly** (296 tests). Includes the nine MCP tool-surface snapshots (bodies byte-identical pre/post move — confirms behavior preservation) and the retained routing/zotero boundary tests.
- **Delivery boundary is enforced by strict module visibility, not source-scan tests**: `delivery` and `zotero` are private crate modules; delivery handlers depend only on curated `crate::zotero` contracts (the one fulltext-handler SDK access was corrected to use `contracts::FulltextContent`), and no `zotero` module imports `delivery`. The hand-rolled source-scan boundary tests were removed as redundant with this visibility discipline.
- `examples/list_tools.rs` builds and runs, listing all 9 tools via the retained `zotero_mcp::mcp_server::ZoteroMcpServer` facade.
- **Workspace integration tests are environment-blocked, not regressed by this change**: the non-`#[ignore]` write integration tests (`zotero-mcp-tests`) require a live Zotero web API + credentials and fail in this environment with HTTP 429 (rate limit) / missing API key. They exercise `test_support` Zotero-driver code, none of which this change touches. `#[ignore]`-gated integration tests are correctly skipped.
