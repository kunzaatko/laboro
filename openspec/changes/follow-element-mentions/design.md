## Context

Every rule is decided from MinerU's structure (block types, HTML table spans, captions, the document's own labels), never from one paper's strings. Synthetic unit tests pin each rule; the pipeline snapshots of both papers (PLOS ONE, no tables; arXiv:2212.07350, four tables) show the effect.

## Decisions

### D1. Table Markdown (nb7.8)

MinerU gives tables as HTML with `rowspan` and `colspan`. Repeating a spanned cell in every grid cell it covers made `Variance` appear five times in a row and `1 DOF` on seven rows: longer, noisier text for embeddings and prompts. A spanned cell's text now stands once, in the first grid cell it covers, and the others are empty, as a reader sees the table.

Pipe tables have one header row. When the first rows are group rows (a row holding a cell that spans several columns), the row after them is the column header (`AEE`, `3PE`, …): it becomes the Markdown header and the group rows follow it as the first body rows, so the group labels are kept. A cell spanning down from the group rows into the header row (a corner label such as `Method`) shows its text in the header. A table without leading group rows keeps its first row as the header.

### D2. Preprint venue (nb7.11)

A Zotero `preprint` names its venue in `repository` (`arXiv`) and its identifier in `archiveID` (`arXiv:2212.07350`), not in `publicationTitle`. Both are copied into `zotero.parent_item`. The `publication` filter field gains the path `zotero.parent_item.repository` (full-text index), so `publication` matching `arXiv` finds preprints; `archiveID` is an identifier, not words of a venue, and stays out of it. The parent root changes only through the allowlist, so `PAYLOAD_VERSION` stays: changed parent hashes update existing points' metadata without re-embedding.

## Risks

- D1: a table whose real header itself has a spanned cell (rare) is read as opening with a group row, and its second row becomes the header.
