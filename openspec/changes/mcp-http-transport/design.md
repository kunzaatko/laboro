## Context

`delivery::mcp::server::serve` builds one `LaboroServer` (Zotero driver verified at startup, write backend, semantic search, translator client, usage log, document store) and runs rmcp's stdio transport until stdin closes. rmcp 3.14 also ships a Streamable HTTP server (`transport-streamable-http-server`): `StreamableHttpService`, a tower service that takes a factory producing one handler per session, with a `LocalSessionManager`, SSE streams, and built-in `Host` and `Origin` validation against DNS rebinding (`allowed_hosts`, loopback by default; `allowed_origins`, off unless set; a present but disallowed header is answered with 403, a missing `Origin` passes).

## Goals / Non-Goals

**Goals:** one long-running server reachable by several local clients over Streamable HTTP; the same tools, resources and instructions as over stdio; safe defaults for a server without authentication.

**Non-Goals:** authentication or authorization (bearer tokens, OAuth); TLS; non-loopback binds; the deprecated HTTP+SSE transport; stateless or JSON-only response modes; a session store that survives restarts.

## Decisions

### D1. Transport selection

`[mcp].transport` (`stdio` | `http`, default `stdio`), overridden by `laboro mcp --transport`. `[mcp].bind` is overridden by `--bind`. Precedence per key: flag, then configuration, then default. `--bind` while the effective transport is stdio is an error rather than silently ignored. `[mcp].path` (default `/mcp`) has no flag: it rarely changes and clients take a full URL anyway.

### D2. HTTP stack

rmcp's `StreamableHttpService` is a tower service; something has to accept connections. `axum` 0.8 with default features off and only `tokio` and `http1` is already compiled through `tonic` (Qdrant's gRPC client), so it adds no crate to the lockfile; `axum::serve` gives the accept loop and graceful shutdown, and `Router::route_service` mounts the service at exactly `[mcp].path` (other paths answer 404). A hand-written accept loop over `hyper-util` would be more code for the same result. The rmcp feature adds one crate, `sse-stream`.

### D3. Sessions share one server state

The `LaboroServer` is built once, exactly as for stdio, and the session factory clones it. Its parts are shared handles (the driver's verified clients and rate limiters, `Arc`s for search, translator, schema cache), so Zotero is verified once, the write backend is chosen once for the process, and the caches and request limits are common to all sessions. Sessions use rmcp's defaults (stateful sessions with `Mcp-Session-Id`, SSE keep-alive).

### D4. Loopback only

There is no authentication in this change, so the server must not be reachable from other machines: `bind` must be a loopback IP address (`127.0.0.0/8` or `::1`) with a port; `0.0.0.0`, `::` and any other address fail when the configuration is loaded (or, for `--bind`, before the server starts) with an error saying remote access needs authentication, which is not supported yet. A host name such as `localhost:23120` is not a socket address and fails parsing. Port `0` binds an ephemeral port; the printed URL shows the real one.

Default port `23120`: next to Zotero's `23119`, and clear of ports used by the other services (MinerU 8000, Qdrant 6333/6334, the translation server 1969) and of common local tools (8765 is Anki-Connect's).

### D5. DNS rebinding

rmcp's validation is used, not re-implemented: `allowed_hosts` is `localhost`, `127.0.0.1`, `::1` and the bound IP; `allowed_origins` is `http` and `https` with any port on the same hosts. A browser page from any other origin gets 403 before the request reaches a handler; requests without `Origin` (every non-browser client) pass.

### D6. Start and stop

On start the server prints `laboro mcp: listening on http://ADDR/PATH` to stderr (the default tracing filter shows only errors, so the URL is printed, not logged). Ctrl-C cancels one token that rmcp uses to close every session and axum uses for graceful shutdown; the command then exits 0. stdio keeps stdout for JSON-RPC and prints nothing.

## Risks / Trade-offs

- **Any local process can call the tools**, including writes, while the HTTP server runs. Mitigation: loopback-only binds, Origin and Host validation, stdio stays the default, the docs say so. Authentication is the follow-up that will allow remote binds.
- **One shared state across clients**: a local authorization prompt or a slow search in one session takes the shared request limits of the others; this matches the single-user design.
