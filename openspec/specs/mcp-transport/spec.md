# mcp-transport Specification

## Purpose

Serve the Laboro MCP server over stdio or over MCP Streamable HTTP on a loopback address, sharing one server state between sessions and refusing foreign origins, so that local clients can connect either way without authentication.

## Requirements

### Requirement: The MCP server SHALL serve stdio or Streamable HTTP
`laboro mcp` SHALL serve over stdio unless the transport is `http`, then over MCP Streamable HTTP at `[mcp].path` on `[mcp].bind`, with the same tools, resources and instructions. `--transport` and `--bind` SHALL override `[mcp].transport` and `[mcp].bind` for that run; `--bind` with the stdio transport SHALL fail.

#### Scenario: Default transport
- **WHEN** a client starts `laboro mcp` without `[mcp]` and without flags
- **THEN** the server speaks JSON-RPC over stdin and stdout

#### Scenario: HTTP from the flag
- **WHEN** the user runs `laboro mcp --transport http --bind 127.0.0.1:9000` and a client sends `initialize` and `tools/list` to `http://127.0.0.1:9000/mcp`
- **THEN** the client receives the server's instructions and the tool list, including `zotero_search_items`

#### Scenario: Bind without HTTP
- **WHEN** the user runs `laboro mcp --bind 127.0.0.1:9000` and `[mcp].transport` is `stdio`
- **THEN** the command fails before serving, naming `--transport http`

### Requirement: HTTP sessions SHALL share one server state
The Zotero driver, the write backend, semantic search, the translator client and the caches SHALL be built once when the HTTP server starts; every session SHALL get a handler over that shared state.

#### Scenario: Two clients
- **WHEN** two clients initialize sessions with one running HTTP server
- **THEN** both list the same tools, and Zotero was verified once, at startup

### Requirement: The HTTP server SHALL listen only on loopback
The HTTP server SHALL bind only loopback addresses (`127.0.0.0/8`, `::1`). A non-loopback bind from the configuration or `--bind` SHALL fail before serving, saying remote access needs authentication, which is not supported yet.

#### Scenario: Wildcard bind
- **WHEN** the user runs `laboro mcp --transport http --bind 0.0.0.0:23120`
- **THEN** the command fails with that explanation and listens on nothing

#### Scenario: IPv6 loopback
- **WHEN** the user runs `laboro mcp --transport http --bind [::1]:23120`
- **THEN** the server listens at `http://[::1]:23120/mcp`

### Requirement: The HTTP server SHALL refuse non-local origins
A request whose `Origin` header is not `http` or `https` on `localhost`, `127.0.0.1`, `::1` or the bound address SHALL get 403 Forbidden without reaching a handler; a request without `Origin` SHALL be served. The `Host` header SHALL be restricted to the same names.

#### Scenario: Foreign origin
- **WHEN** a request to the MCP endpoint carries `Origin: https://evil.example`
- **THEN** it is answered with 403

#### Scenario: Local or missing origin
- **WHEN** a request carries `Origin: http://localhost:5173`, or no `Origin`
- **THEN** it is served

### Requirement: The HTTP server SHALL announce its URL and stop on Ctrl-C
On start, the HTTP server SHALL print the URL it listens on to stderr. On Ctrl-C it SHALL close every session, stop accepting connections and exit with status 0. Over stdio nothing but JSON-RPC SHALL be written to stdout.

#### Scenario: Start and stop
- **WHEN** the user runs `laboro mcp --transport http` and later presses Ctrl-C
- **THEN** stderr shows `http://127.0.0.1:23120/mcp`, and the process exits 0 after closing open sessions

### Requirement: The MCP server SHALL log calls on request
With `[mcp].log_calls = true` or `laboro mcp --log-calls`, the server SHALL append one JSON line per tool call and resource read to `<cache_dir>/mcp-calls.jsonl`: time, session (the HTTP session, else one per run), sequence number in the session, kind, tool name or URI, arguments, the content the model receives, the structured result, the error flag, duration, size in bytes and estimated tokens. Without either, nothing SHALL be logged.

#### Scenario: An agent's calls are logged
- **WHEN** a client calls `zotero_search_items` and then reads a document section on a server started with `--log-calls`
- **THEN** the log gains two lines of the same session, numbered 1 and 2, each with its arguments, result and size

#### Scenario: Logging is off by default
- **WHEN** the server runs without `log_calls` or `--log-calls`
- **THEN** no call log is written

### Requirement: The call log SHALL not change the stderr log
Call log lines SHALL go only to the call log file and the stderr log SHALL go only to stderr; writing the file SHALL not block a request.

#### Scenario: Logging with a verbose stderr log
- **WHEN** the server runs with `--log-calls` and `-v`
- **THEN** stderr shows no call log lines and the file holds no stderr log lines
