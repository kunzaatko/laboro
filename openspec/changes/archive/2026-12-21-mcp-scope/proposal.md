## Why

On a project, an agent should see only the project's part of the library. Today every tool reaches the whole library.

## What Changes

- `laboro mcp --scope <collection>` (repeatable; a key or a unique name) or `LABORO_MCP_SCOPE` (comma-separated) limits the server to those collections and their subcollections.
- Every tool and resource answers as if the library held only the items in scope. That covers search, semantic search, item and collection reads, tags, documents, writes, identifier lookups and enrichment. Out-of-scope items and collections look not found.
- Writes stay within the scope, and new items and collections are filed into it.
- The server instructions tell the agent it is scoped and nothing more; the tools are used as usual.
- The CLI commands are not affected.

## Impact

- `src/delivery/cli.rs` (flag), `src/delivery/mcp/{server,tools,resources}.rs`, the Zotero read paths the tools use, semantic search filtering.
- New capability `mcp-scope`.
