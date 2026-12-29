## Why

MCP clients use tool annotations to decide what needs the user's confirmation and what may run in parallel or be retried. Laboro's tools carry none, so clients must treat every tool as a possibly destructive, open-world write.

## What Changes

- Every tool carries a `title` and the MCP hints `readOnlyHint`, `destructiveHint`, `idempotentHint` and `openWorldHint`, set to its worst case.

## Capabilities

### Modified Capabilities

- `zotero-read-tools`: the requirement on tool annotations covers every tool, as the structured-output requirement does.

## Impact

`src/delivery/mcp/tools.rs` and the tool surface snapshots. No input or output changes.
