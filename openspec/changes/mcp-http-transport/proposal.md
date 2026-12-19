## Why

`laboro mcp` speaks MCP only over stdio, so every client starts its own server process: each one verifies Zotero again, builds its own clients and caches, and asks for a local write key on its own. Clients that cannot start subprocesses (browser-based tools, some agent frameworks), or a user who wants one long-running server shared by several clients, have no way in. The MCP specification's second transport, Streamable HTTP, covers both, and rmcp ships a server for it.

## What Changes

- **Streamable HTTP transport.** `laboro mcp --transport http` serves the same tools and resources over MCP Streamable HTTP at `http://127.0.0.1:23120/mcp`. stdio stays the default.
- **`[mcp]` namespace.** `transport` (`stdio` | `http`, default `stdio`), `bind` (socket address, default `127.0.0.1:23120`) and `path` (default `/mcp`). `--transport` and `--bind` override them for one run; `--write-backend` is unchanged.
- **One server state.** The Zotero driver, the write backend, semantic search, the translator client and the caches are built once at startup; each HTTP session gets a handler over that shared state.
- **Loopback only, no authentication yet.** A non-loopback `bind` is a configuration error explaining that remote access needs authentication, which Laboro does not support yet. Requests whose `Origin` (or `Host`) is not local are refused with 403 against DNS rebinding, as the MCP specification requires; requests without `Origin` pass.
- **Start and stop.** The server prints the URL it listens on to stderr and shuts down gracefully on Ctrl-C.

## Capabilities

### New Capabilities
- `mcp-transport`: the stdio and Streamable HTTP transports of `laboro mcp`, their selection, the loopback and Origin rules, start-up and shutdown.

### Modified Capabilities
- `semantic-index-configuration`: the `[mcp]` namespace.

## Impact

- Dependencies: rmcp gains the `transport-streamable-http-server` feature (it adds `sse-stream`, from rmcp's authors); `axum` 0.8 with only `tokio` and `http1`, already in the lockfile through `tonic`, serves the rmcp tower service with graceful shutdown.
- Code: `delivery::mcp::server` (transport selection and the HTTP server), `delivery::cli` (`--transport`, `--bind`), `config` (`[mcp]`, sample).
- Docs: the MCP clients page gains an HTTP section; configuration page, README, ARCHITECTURE.md and AGENTS.md no longer say stdio-only.
- Security: any local process of any user on the machine can call the tools, writes included, while the HTTP server runs. Authentication (and with it non-loopback binds) is deferred to a later change.
