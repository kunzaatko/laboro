## 1. Configuration and CLI

- [ ] 1.1 `[mcp]` namespace (`transport`, `bind`, `path`) with defaults, the loopback check and path validation; `src/config/sample.toml`.
- [ ] 1.2 `laboro mcp --transport stdio|http` and `--bind ADDR`, flag over configuration over default; `--bind` with stdio is an error.

## 2. Server

- [ ] 2.1 rmcp `transport-streamable-http-server` and `axum` (`tokio`, `http1`); the HTTP server in `delivery::mcp::server` with one shared `LaboroServer` cloned per session.
- [ ] 2.2 Host and Origin validation through rmcp (local names and the bound IP); the listen URL on stderr; graceful shutdown on Ctrl-C.
- [ ] 2.3 Tests: initialize and `tools/list` over HTTP on an ephemeral loopback port; a non-loopback bind is rejected; a foreign `Origin` gets 403.

## 3. Documentation

- [ ] 3.1 MCP clients page: HTTP section (start, Claude Code, generic JSON), security note; configuration page `[mcp]` row; README, ARCHITECTURE.md and AGENTS.md lines that say stdio-only.
- [ ] 3.2 Gates: `cargo fmt`, clippy, nextest `ci`, `just docs-build`, `openspec validate mcp-http-transport --strict`, `just test`.
