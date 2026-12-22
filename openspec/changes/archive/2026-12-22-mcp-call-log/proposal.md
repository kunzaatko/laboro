## Why

To improve the tools for agents, the user needs to see what an agent asks for and what it gets back: which results are too large, which calls fail, and which calls are followed by more reads.

## What Changes

- An opt-in call log (`[mcp].log_calls`, `laboro mcp --log-calls`): one JSON line per tool call and resource read in `<cache_dir>/mcp-calls.jsonl`, with session, sequence, arguments, result, error flag, duration, size and estimated tokens.
- Each line is serialised with `serde_json`, arguments and results as nested objects, and appended through a `tracing-appender` non-blocking file writer, so handlers never wait on file I/O.

## Impact

- `src/delivery/mcp/call_log.rs` (new), `src/delivery/mcp/tools.rs` (the `ServerHandler`), `src/delivery/mcp/server.rs`, `[mcp]` grammar, `laboro mcp` flag; `docs/mcp-clients.md`.
- New dependencies: `tracing-appender` (with `crossbeam-channel`, `time`); `http` (already in the lockfile).
