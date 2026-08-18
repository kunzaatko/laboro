## 1. Rust indexing foundation

- [ ] 1.1 Apply the prerequisite `add-zotero-bounded-context` module boundary,
  then create the indexing module layout for ingest, OCR, chunking, state, and
  retrieval without moving or exposing Zotero client internals.
- [ ] 1.2 Generate the MinerU request client with Progenitor from `openapi/miner-u-api.json` and add domain-layer parsing for untyped success bodies and provider artifact bundles.
- [ ] 1.3 Define target-aware local path selection for OCR cache and SQLite state, using the state directory when available and a local data directory fallback on targets that do not expose state directories.
- [ ] 1.4 Define the phase-1 CLI surface for `mcp`, `index add`, and `index sync`, including selector handling for `--collection`, `--item`, and `--all`.

## 2. Extraction, rich-document, rendering, and chunking contracts

- [ ] 2.1 Define concrete `ExtractionResult`, `ProviderArtifactBundle`, `RichDocument`, semantic-node/relation, and typed semantic-location contracts; identify the metadata that must flow through them.
- [ ] 2.2 Define narrow runtime seams for document providers, synchronous `Chunker`, and synchronous `DocumentRenderer`; use enum-selected built-in configuration rather than a plugin system.
- [ ] 2.3 Implement the first MinerU `content_list_v2` to RichDocument mapper and a structure-aware chunker that produces stable chunk identities from semantic paths, ordered nodes, page anchors, and available bboxes.
- [ ] 2.4 Implement deterministic Markdown and text renderers from RichDocument for retrieval on demand.
- [ ] 2.5 Define the extraction transport abstraction so synchronous and asynchronous MinerU flows yield the same ExtractionResult and RichDocument domain types.
- [ ] 2.6 Define the managed `uvx` process-supervisor contract: pinned argv, loopback endpoint, readiness, diagnostics, bounded restart, shutdown, and child reaping; retain external HTTP mode.
- [ ] 2.7 Define the canonical nested provenance model and ensure its purpose is limited to invalidation and synchronization decisions.

## 3. Ingestion pipeline

- [ ] 3.1 Implement the source-priority pipeline that prefers rich provider extraction,
  then obtains Zotero full-text and metadata-only fallback values through the
  curated Zotero read capability.
- [ ] 3.2 Implement managed `uvx` MinerU session supervision and external HTTP selection, then obtain structured artifacts through the synchronous flow.
- [ ] 3.3 Implement local caching of MinerU ZIP artifact bundles with deterministic keys based on attachment bytes, provider/version/configuration, and mapper schema.
- [ ] 3.4 Define and implement the local SQLite indexing-state ledger so restart-safe indexing decisions do not depend on Qdrant introspection.
- [ ] 3.5 Attach full Zotero-native metadata, explicit provenance, and semantic node/location references to every indexed chunk payload.
- [ ] 3.6 Implement metadata-only payload resync as a full payload overwrite for existing deterministic point IDs.
- [ ] 3.7 Add contract validation so the Rust indexing pipeline refuses to write into an incompatible Qdrant collection.

## 4. Verification

- [ ] 4.1 Add tests or fixtures for each source tier: rich MinerU extraction, Zotero full-text fallback, and metadata-only fallback.
- [ ] 4.1a Add boundary tests proving ingestion does not import MCP schemas,
  generated Zotero SDK types, raw clients, or local/remote routing types.
- [ ] 4.2 Add tests that prove generated MinerU request models and manual response parsing work against the current schema and sample responses.
- [ ] 4.3 Add golden mapper tests proving `content_list_v2` maps semantic kinds, ordering, page anchors, bboxes, and relations deterministically; retain native artifacts separately.
- [ ] 4.4 Add tests for structure-aware chunking, deterministic semantic locations, chunk identity stability, and renderer changes that do not alter chunk IDs.
- [ ] 4.5 Add supervisor tests for `uvx` readiness, diagnostics, bounded failure/restart behavior, cancellation, shutdown, and child reaping.
- [ ] 4.6 Add tests that prove cache reuse and invalidation behave correctly across attachment-byte, provider-option, provider-version, mapper-schema, chunker, and renderer changes.
- [ ] 4.7 Add tests that prove the SQLite ledger preserves enough state to detect metadata-only resyncs separately from extraction/chunk invalidation.
- [ ] 4.8 Add tests that prove metadata-only changes trigger full payload overwrite against existing point IDs without rerunning extraction.
- [ ] 4.9 Add idempotency tests that prove reindexing unchanged RichDocument content reuses logical chunk identities instead of creating duplicates.
- [ ] 4.10 Add tests that prove phase-1 CLI selectors behave correctly for `index add --collection`, `index add --item`, `index add --all`, and default `index sync` behavior.
- [ ] 4.11 Add integration tests or scripted CLI verification that exercise `index add` and `index sync` end-to-end against controlled fixtures, SQLite state, managed MinerU, and Qdrant.
- [ ] 4.12 Add comparison-harness tests that run selected provider/chunker profiles against a fixed corpus and report structural retention, chunk counts, latency, cache reuse, provenance completeness, and deterministic stability.
