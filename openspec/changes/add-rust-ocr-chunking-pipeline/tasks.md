## 1. Rust indexing foundation

- [ ] 1.1 Create the single-crate Rust application structure and module layout for MCP, indexing, state, Zotero, MinerU, chunking, embeddings, and Qdrant access.
- [ ] 1.2 Generate the MinerU request client with Progenitor from `openapi/miner-u-api.json` and add domain-layer response parsing for untyped success bodies.
- [ ] 1.3 Define target-aware local path selection for OCR cache and SQLite state, using the state directory when available and a local data directory fallback on targets that do not expose state directories.
- [ ] 1.4 Define the phase-1 CLI surface for `mcp`, `index add`, and `index sync`, including selector handling for `--collection`, `--item`, and `--all`.

## 2. OCR and chunking abstractions

- [ ] 2.1 Define the `OcrOutput`, `Chunkable`, `Chunker`, and `Chunk` abstractions and identify the metadata that must flow through them.
- [ ] 2.2 Implement the first raw-Markdown OCR output type and a Markdown-aware chunker that produces stable chunk identities from the phase-1 chunk-location value based on normalized Markdown byte/span positions.
- [ ] 2.3 Define the OCR transport abstraction so both synchronous and asynchronous MinerU flows can yield the same OCR output domain types.
- [ ] 2.4 Define the canonical nested provenance model and ensure its purpose is limited to invalidation and synchronization decisions.

## 3. Ingestion pipeline

- [ ] 3.1 Implement the source-priority pipeline that prefers MinerU Markdown, then Zotero full-text, then metadata-only fallback.
- [ ] 3.2 Implement phase-1 MinerU integration using direct Markdown retrieval from the synchronous parse flow.
- [ ] 3.3 Implement local caching of MinerU ZIP artifact bundles with deterministic cache keys based on attachment bytes, MinerU options, and MinerU version.
- [ ] 3.4 Define and implement the local SQLite indexing-state ledger so restart-safe indexing decisions do not depend on Qdrant introspection.
- [ ] 3.5 Attach full Zotero-native metadata and explicit provenance fields to every indexed chunk payload.
- [ ] 3.6 Implement metadata-only payload resync as a full payload overwrite for existing deterministic point IDs.
- [ ] 3.7 Add contract validation so the Rust indexing pipeline refuses to write into an incompatible Qdrant collection.

## 4. Verification

- [ ] 4.1 Add tests or fixtures for each source tier: MinerU Markdown, Zotero full-text fallback, and metadata-only fallback.
- [ ] 4.2 Add tests that prove generated MinerU request models and manual response parsing work against the current schema and sample responses.
- [ ] 4.3 Add tests that prove cache reuse and invalidation behave correctly across attachment-byte changes, MinerU-option changes, and MinerU-version changes.
- [ ] 4.4 Add tests that prove the SQLite ledger preserves enough state to detect metadata-only resyncs separately from OCR/chunk invalidation.
- [ ] 4.5 Add tests that prove metadata-only changes trigger full payload overwrite against existing point IDs without rerunning OCR.
- [ ] 4.6 Add idempotency tests that prove reindexing unchanged content reuses logical chunk identities instead of creating duplicates.
- [ ] 4.7 Add tests that prove phase-1 CLI selectors behave correctly for `index add --collection`, `index add --item`, `index add --all`, and default `index sync` behavior.
- [ ] 4.8 Add integration tests or scripted CLI verification that exercise `index add` and `index sync` end-to-end against controlled fixtures, SQLite state, and Qdrant.
- [ ] 4.9 Add integration tests that verify OCR cache reuse and metadata-only payload refresh behavior by observing unchanged deterministic point IDs and avoiding redundant OCR work.
