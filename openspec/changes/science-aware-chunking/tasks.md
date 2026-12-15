## 1. Extraction defaults and parsing

- [x] 1.1 Default `[mineru].tier` to `standard`, and make `just mineru-serve` default to `standard`.
- [x] 1.2 Make `document.rs` keep every block type and read `continues_prev`.
- [x] 1.3 Fail an attachment that yields zero chunks, with a message that names the tier and the OCR mode.

## 2. Chunking

- [x] 2.1 Add the `[chunking]` namespace (`drop`, `bibliography`, `target_chars`, `max_chars`, `min_chars`) and validate it.
- [x] 2.2 Implement the element policy, heading depth from numbering, footnote reattachment and cross-page joins.
- [x] 2.3 Build the units: equation groups, statements, lists, tables, figures and code.
- [x] 2.4 Convert HTML tables to Markdown with span expansion, and split oversized tables by row groups, repeating the caption and header.
- [x] 2.5 Pack and split units as in design D4.
- [x] 2.6 Resolve cross-references into `chunk.references`.
- [x] 2.7 Apply the drop list in `page_markdown`.
- [x] 2.8 Write unit tests for every policy row and scenario, plus an insta snapshot of chunks from a synthetic math document.

## 3. Embedding and enrichment

- [x] 3.1 Add `[embedding].embed_parts` and compose the embedded text as in design D8.
- [ ] 3.2 Add the `[enrichment]` namespace and `semantic::enrich`: chat client, cache, targets and prompt version.
- [ ] 3.3 Run enrichment as a sync stage, store `chunk.enrichment`, and test it with httpmock.
- [x] 3.4 Extend the fingerprint. Bump `CHUNKER_VERSION` to "3" and `PAYLOAD_VERSION` to "4". Update the golden fingerprint.
- [x] 3.5 Add `references` to search hits, and update the point-schema documentation and the snapshots.

## 4. Evaluation and defaults

- [ ] 4.1 Implement `index eval`: TOML query file, metrics, table and `--json` output, with unit tests for the metrics and matching.
- [ ] 4.2 Write at least 40 hand-checked queries over the MCP Test library, outside the repository.
- [ ] 4.3 Index and evaluate the MVP baseline and the variants in design D9. Record the results table in design.md and adjust the defaults.
- [ ] 4.4 Update the README (tiers, `[chunking]`, `embed_parts`, `[enrichment]`, the query prefix, `index eval`) and ARCHITECTURE.md.

## 5. Verification

- [ ] 5.1 Pass fmt, clippy, nextest and `openspec validate science-aware-chunking --strict`.
