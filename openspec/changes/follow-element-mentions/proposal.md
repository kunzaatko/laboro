## Why

The pipeline snapshots of arXiv:2212.07350 (`src/semantic/snapshots/pipeline/event_collapse/`) show the remaining slips of epic `ZoteroMCP-nb7`: table Markdown repeats spanned cells and takes a group row for the header (nb7.8).

## What Changes

- **Table Markdown** (nb7.8): a spanned cell's text stands once, in the first grid cell it covers. When a table opens with group rows (a cell spanning several columns), the row after them is the Markdown header and the group rows follow it.
- **Preprint venue** (nb7.11): `repository` and `archiveID` join the parent-item allowlist, and the `publication` filter field also matches `repository`, with a full-text payload index.
- `CHUNKER_VERSION` 7.

## Capabilities

### Modified Capabilities
- `semantic-point-payload`: table Markdown, the parent allowlist and its indexes.
- `semantic-search`: the `publication` filter field.

## Impact

- `src/semantic/mineru/table.rs`, `src/semantic/payload.rs`, `src/semantic/filter.rs`, `src/semantic/qdrant.rs`, the pipeline, chunker and schema snapshots, `docs/chunking.md`, `docs/search.md`.
- Parent-item changes reach existing points as metadata updates, without re-embedding; the new payload index is created at the next sync.
- Every attachment is re-chunked and re-embedded at the next sync.
