## Why

The MVP chunker packs MinerU blocks by size, and the default `flash` tier turns every display equation into an image with no text. On mathematical and scientific papers and books this has four effects:

- equations are invisible to retrieval;
- an equation can be cut away from the sentence that introduces it and the "where …" sentence that defines its symbols;
- tables arrive as raw HTML;
- running headers, footers and footnote furniture compete with body text.

Users also want to choose how chunks are embedded without editing code, with defaults that suit math and science out of the box.

## What Changes

- **Default MinerU tier.** It becomes `standard` (with `ocr_mode = "auto"`), chosen from a benchmark of all four tiers and three OCR modes on five local PDFs. `just mineru-serve` defaults to `standard`.
- **Per-block-type policy.**
  - Page furniture and book indexes are dropped, through a configurable `drop` list.
  - Headings are section boundaries. Their depth is inferred from numbering such as `2.1`, because MinerU reports every heading at level 2.
  - Footnotes are reattached to the text on their page.
  - Paragraphs split across pages are merged, using MinerU's `continues_prev`.
- **Atomic units, packed inside one section:**
  - equation groups: the introducing text, the equation and the "where/with/…" continuation;
  - theorem-like statements with their proofs;
  - lists;
  - tables, converted to Markdown, with header and caption repeated when split;
  - figure captions;
  - code.
- **Chunk sizes.** Configurable, with a default target of 1,600 characters and a maximum of 3,200 (about 400 and 800 tokens). Overlap is used only when an oversized unit is split.
- **Cross-references (`jel.11`).** In-text references to equations (`\tag{N}`), figures and tables are resolved within the document and stored in `chunk.references`. They are returned on hits and can optionally be embedded.
- **Embedding text.** Configurable composition through `[embedding].embed_parts` (title, headings, enrichment, references). The recommended Qwen3 query instruction for scientific text is documented.
- **Optional LLM enrichment.** A new `[enrichment]` namespace selects an OpenAI-compatible chat endpoint and targets: `context`, `equations`, `tables`, `figures`. Outputs are cached on disk by content hash and stored in `chunk.enrichment`. It is off unless configured.
- **Fingerprint.** It covers the chunking options, the embed parts and the enrichment settings, so changing any of them re-indexes.
- **Empty extraction.** An attachment whose extraction yields no chunks is reported as failed instead of indexed as empty. This catches a scanned PDF parsed with `ocr_mode = "txt"`.
- **`zotero-mcp index eval --queries FILE`.** It reports recall@k and MRR of `zotero_semantic_search` for a query set with expected pages. It is used to choose the defaults and lets users compare configurations.

## Capabilities

### New Capabilities
- None.

### Modified Capabilities
- `semantic-point-payload`: element policy, atomic units, sizes, cross-references, enrichment, embed composition.
- `semantic-index-configuration`: `[chunking]` and `[enrichment]` namespaces, `embed_parts`, default tier.
- `semantic-index-sync`: fingerprint inputs, empty-extraction failure, `index eval`.
- `semantic-search`: hits carry `references`.
- `mineru-service-provider`: the parser keeps all block types and `continues_prev`; dropping moves to the chunking policy.

## Impact

- **Rewritten:** `src/semantic/mineru/chunker.rs` (split into unit building and packing; a table helper is added).
- **Touched:**
  - `src/semantic/mineru/document.rs`;
  - `src/semantic/index.rs`, with `CHUNKER_VERSION` "3" and `PAYLOAD_VERSION` "4";
  - `src/semantic/sync.rs`;
  - `src/semantic/search.rs`;
  - `src/semantic/docs.rs`;
  - `src/config/`;
  - `src/delivery/cli.rs`.
- **New:** `src/semantic/enrich.rs` (chat client and cache) and `src/semantic/eval.rs`.
- **Re-indexing.** Every attachment is re-indexed after upgrade, and re-extracted because the default tier changes.
- **Dependencies.** No new crates. `regex` is already a dependency.
