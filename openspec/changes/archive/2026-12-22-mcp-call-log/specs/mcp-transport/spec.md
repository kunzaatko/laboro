## ADDED Requirements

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
