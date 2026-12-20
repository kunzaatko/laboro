## Context

Every rule is decided from MinerU's structure (block types, HTML table spans, captions, the document's own labels), never from one paper's strings. Synthetic unit tests pin each rule; the pipeline snapshots of both papers (PLOS ONE, no tables; arXiv:2212.07350, four tables) show the effect. Both keep 58 chunks and their elements (30 and 39) and send as many requests per target. The PLOS paper resolves 32 references (none before); in arXiv:2212.07350 Tables 1 and 2 move from 3.3.3 to the 4.2 chunk that discusses them, Table 3 and Figure 6 to 4.3, and Table 4, Figures 4 and 7 to their mentioning chunks in their own sections; in the PLOS paper Figure 2 moves to "3 Experimental setup", Figure 5 to 4.2, and Figures 1, 7, 10 and 11 to their mentioning chunks.

## Decisions

### D1. Table Markdown (nb7.8)

MinerU gives tables as HTML with `rowspan` and `colspan`. Repeating a spanned cell in every grid cell it covers made `Variance` appear five times in a row and `1 DOF` on seven rows: longer, noisier text for embeddings and prompts. A spanned cell's text now stands once, in the first grid cell it covers, and the others are empty, as a reader sees the table.

Pipe tables have one header row. When the first rows are group rows (a row holding a cell that spans several columns), the row after them is the column header (`AEE`, `3PE`, …): it becomes the Markdown header and the group rows follow it as the first body rows, so the group labels are kept. A cell spanning down from the group rows into the header row (a corner label such as `Method`) shows its text in the header. A table without leading group rows keeps its first row as the header.

### D2. Preprint venue (nb7.11)

A Zotero `preprint` names its venue in `repository` (`arXiv`) and its identifier in `archiveID` (`arXiv:2212.07350`), not in `publicationTitle`. Both are copied into `zotero.parent_item`. The `publication` filter field gains the path `zotero.parent_item.repository` (full-text index), so `publication` matching `arXiv` finds preprints; `archiveID` is an identifier, not words of a venue, and stays out of it. The parent root changes only through the allowlist, so `PAYLOAD_VERSION` stays: changed parent hashes update existing points' metadata without re-embedding.

### D3. Mentions (nb7.12)

`Labels::mentions` returns every in-text mention of a labelled object with its position, and `chunk.references` is built from it as before (first mention, own objects skipped, at most 8). New forms, all grounded in how papers cite: a plural word (`Tables`, `Figures`, `Figs.`, `Eqs.`) names every label of its list (`,`, `and`, `&`), and a dash between whole numbers names the range (at most 20); a singular word names one label, so "Table 1 and 2 DOF" is only Table 1. `Fig 2` and `Eq 3` need no period (PLOS writes them so; before, the PLOS paper resolved no reference at all). A number that is not an equation label but whose lettered forms are (`Eq 10` for `(10a)`, `(10b)`) names those.

### D4. Placement (nb7.12, nb7.10)

Only prose counts: mentions in chunks that are not bibliography and not a table or figure, outside display equations. A caption's "Same notation as Table 1" says nothing about where Table 1 is discussed. A figure or table mentioned in exactly one chunk (however many times in it) goes to that chunk: its point's `index.chunk_id`, its `element.heading_path` and that chunk's `element_descriptions`, so a search that matches the table returns the passage that discusses it. Mentioned in no chunk or in several, it stays: several mentions name no single place. Equations stay where they stand, since an equation is part of the text around it.

The chunk where the layout put the float (its caption chunk, or every piece of a split table) keeps its text: it is still the best chunk for a query on the table's numbers. It moves right after the mentioning chunk and takes that chunk's heading path, since its old section (where the page break happened to put it) is wrong, and it no longer holds the element. If a float chunk held elements going to different chunks, it would stay. Chunk and element ordinals follow the new order; `element.page` and the chunk's pages stay those of the page it stands on. The mentioning chunk keeps the moved element in `references`, since its text does not contain it.

### D5. Mention windows (nb7.12)

The chunker records per element up to 3 windows around its mentions (any chunk, prose only, in document order): the sentence holding the mention and the next one when both fit 400 characters, otherwise 400 characters cut at words around the mention; a window inside an earlier one is skipped. The element prompt gives them in a `<mentions>` block after `<context>`, leaving out those the context already holds, so a figure discussed only in another section is still described from that discussion. Bounded at 1,200 characters. Element prompt version 5.

### D6. Windows (nb7.9)

The section window of context and element prompts is built from whole paragraphs around the focus, growing on both sides while the next paragraph fits. A focus paragraph longer than the window is cut between its lines (table rows, list items) or, for prose, its sentences; only one line or sentence longer than the window is cut at words. In an element prompt, the element and every other figure and table standing in the section are markers (`[Table 1]`), so the window holds the prose around the element rather than other tables. A chunk that is a piece of a split table becomes its marker too. Context-note windows keep the floats' text.

## Not fixed

- Sentences split after abbreviations (`et al.`, `e.g.`) can make a mention window shorter; a split inside the mention itself (`Fig.` then `2`) is bridged.
- A singular word before a list or range ("Fig. 3–5") names only the first label: a rule for it would misread "Table 1 and 2 DOF".

## Risks

- D1: a table whose real header itself has a spanned cell (rare) is read as opening with a group row, and its second row becomes the header.
- D4: a single mention far from the discussion (a forward reference in the introduction to a results figure mentioned nowhere else) moves the figure there; one mention is still the only placement the text gives.
- D4: chunk order is no longer page order where floats move; pages stay correct per chunk.
