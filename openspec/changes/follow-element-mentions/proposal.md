## Why

The pipeline snapshots of arXiv:2212.07350 (`src/semantic/snapshots/pipeline/event_collapse/`) show the remaining slips of epic `ZoteroMCP-nb7`: table Markdown repeats spanned cells and takes a group row for the header (nb7.8).

## What Changes

- **Table Markdown** (nb7.8): a spanned cell's text stands once, in the first grid cell it covers. When a table opens with group rows (a cell spanning several columns), the row after them is the Markdown header and the group rows follow it.
- **Preprint venue** (nb7.11): `repository` and `archiveID` join the parent-item allowlist, and the `publication` filter field also matches `repository`, with a full-text payload index.
- **Mentions** (nb7.12): in-text mentions also resolve in lists (`Tables 1 and 2`, `Figs. 3–5`), without a period (`Fig 2`, `Eq 3`, the PLOS style) and for lettered equations (`Eq 10` for (10a), (10b)).
- **Placement** (nb7.12, nb7.10): a figure or table mentioned in exactly one prose chunk belongs to that chunk (its point's `chunk_id`, heading path and the chunk's `element_descriptions`); the chunk of its caption or table moves right after that chunk, under its heading path.
- **Element prompts** (nb7.12, nb7.9): a `<mentions>` block gives the sentences around the element's mentions elsewhere; other figures and tables are markers in the context; enrichment windows end between paragraphs, table rows or sentences. Element prompt version 5.
- `CHUNKER_VERSION` 7; `PAYLOAD_VERSION` unchanged (no payload field changes).

## Capabilities

### Modified Capabilities
- `semantic-point-payload`: table Markdown, cross-references, element placement, the parent allowlist and its indexes.
- `semantic-index-sync`: enrichment windows and element prompts.
- `semantic-search`: the `publication` filter field.

## Impact

- `src/semantic/mineru/table.rs`, `references.rs`, `chunker.rs`, `src/semantic/enrich.rs`, `src/semantic/payload.rs`, `src/semantic/filter.rs`, `src/semantic/qdrant.rs`, the pipeline, chunker and schema snapshots, `docs/chunking.md`, `docs/search.md`.
- Parent-item changes reach existing points as metadata updates, without re-embedding; the new payload index is created at the next sync.
- Every attachment is re-chunked and re-embedded at the next sync; element descriptions are requested again.
