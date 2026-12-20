## Why

The pipeline snapshots of arXiv:2212.07350 (`src/semantic/snapshots/pipeline/event_collapse/`) show the remaining slips of epic `ZoteroMCP-nb7`: table Markdown repeats spanned cells and takes a group row for the header (nb7.8).

## What Changes

- **Table Markdown** (nb7.8): a spanned cell's text stands once, in the first grid cell it covers. When a table opens with group rows (a cell spanning several columns), the row after them is the Markdown header and the group rows follow it.
- `CHUNKER_VERSION` 7.

## Capabilities

### Modified Capabilities
- `semantic-point-payload`: table Markdown.

## Impact

- `src/semantic/mineru/table.rs`, the pipeline and chunker snapshots, `docs/chunking.md`.
- Every attachment is re-chunked and re-embedded at the next sync.
