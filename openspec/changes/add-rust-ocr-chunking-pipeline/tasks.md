## 1. Rust indexing foundation

- [x] 1.1 Apply the prerequisite `add-zotero-bounded-context` module boundary, then establish `semantic` as the root module for document contracts, extraction, chunking, index materialization, storage, retrieval, and orchestration without moving or exposing Zotero client internals.
- [x] 1.2 Rename the planned `ocr` concern to `semantic::extraction`; add `semantic::extraction::mineru` as the first provider module, including all MinerU-specific chunker and artifact implementations, without leaking MinerU types into other semantic modules.
- [x] 1.3 Add version-controlled JSON Schemas for supported MinerU `content_list_v2` and `middle.json` outputs; use Typify from build.rs to emit private Rust types in `OUT_DIR` and rerun generation when schemas change.
- [x] 1.3a Add a deterministic MinerU `content_list_v2` schema-generation recipe that discovers sorted top-level `MineruElement.type` values from developer-local output examples with `jq`, writes one valid JSON block-array sample per type, and invokes the existing quicktype JSON-to-schema behavior for both the complete corpus and each type group; version-control ONLY the regenerated base and per-type schema artifacts (not the example corpus).
- [x] 1.3b Version-control the regenerated base `content_list_v2` schema and its per-type schema artifacts; make generation fail clearly for invalid corpus shape, missing discriminators, an empty discovered type set, or an inferred type group with no blocks.
- [x] 1.3c Add `json-patch` as a justified build dependency and compose the `content_list_v2` schema in `build.rs`: dynamically construct and atomically apply an RFC 6902 replacement of `MineruElement` with a `oneOf` of type-specific variants using required single-value `enum` tags before Typify runs.
- [x] 1.3d Adapt MinerU parsing and text extraction to the generated discriminated `MineruElement`/content shape without leaking generated provider types outside the MinerU module.
- [x] 1.4 Implement the manual MinerU HTTP client for only `POST /file_parse`, `POST /tasks`, `GET /tasks/{task_id}`, and `GET /tasks/{task_id}/result`; use shared execution facilities and provider-local response validation rather than Progenitor or the incomplete OpenAPI success schemas.
- [ ] 1.5 Define target-aware local path selection for extraction artifact cache and SQLx SQLite state, using the state directory when available and a local data directory fallback on targets that do not expose state directories; verify target-path tests cover both branches.
- [ ] 1.6 Define the phase-1 CLI surface for `mcp`, `index extract`, `index add`, and `index sync`, including selector handling for `--collection`, `--item`, `--all`, and `--dry-run`; verify CLI parsing and command-plan snapshots.

## 2. Semantic extraction, chunking, provenance, and rendering contracts

- [x] 2.1 Remove the V1 provider-neutral Document contracts and associated tests; define concrete provider-owned document/content contracts for MinerU and text-only Zotero full text, with canonical optional location enrichment only at specialized-chunk materialization.
- [x] 2.2 Remove ProviderKind, ChunkerKind, ChunkerSelection, compatibility resolution, and incompatible-pair errors; retain the typed Chunker<Input, Output> behavior seam and make runtime dispatch select complete provider-owned pipelines rather than provider/chunker combinations.
- [x] 2.3 Define generic `ProviderProvenance` behavior and `ChunkProvenance<T>` composition for typed provider-local chunks; define the one explicitly tagged concrete provider-provenance union used by IndexChunk, SQLite, Qdrant, and retrieval.
- [x] 2.4 Define provider-agnostic storage helpers over `impl RetainableArtifactBundle` and related trait bounds; make storage own provider dispatch to bundle operations without deserializing provider-native types.
- [x] 2.5 Implement the MinerU bootstrap: construct MinerUDocument from Typify-generated `content_list_v2`/`middle.json` parsing, implement its native chunker, typed provenance conversion, artifact retention traits, and optional deterministic renderings under the MinerU submodule, and retain all native artifacts.
- [x] 2.6 Implement a text-only provider-owned content model and chunker for Zotero full text; materialize text-only and MinerU-native specialized outputs into validated IndexChunks with stable identities and optional layout enrichment.
- [ ] 2.7 (deferred) Deterministic provider-owned Markdown/text renderers for retrieval on demand where the provider supports them — deferred per review: no runtime consumer yet; retrieval/on-demand rendering lands with the Qdrant retrieval change, and renderer identity already never affects chunk identity (`derive_chunk_id` takes no renderer).
- [x] 2.8 Define the extraction transport abstraction so synchronous and asynchronous MinerU flows yield the same ExtractionResult and provider-document domain types.
- [x] 2.9 Define the managed `uvx` process-supervisor contract: pinned argv, loopback endpoint, readiness, diagnostics, bounded restart, shutdown, and child reaping; retain external HTTP mode.
- [x] 2.10 Define the canonical nested provenance model and ensure its purpose is limited to invalidation and synchronization decisions.
- [x] 2.11 Define namespaced, versioned, validated chunk metadata maps and configurable Qdrant payload-index paths for provider/chunker metadata; derive the initial MinerU metadata schema and filterable fields from Typify-generated provider types.

## 3. Ingestion pipeline

- [ ] 3.1 Implement the configuration-selected provider profile and deterministic availability fallback that prefers configured ContentProvider extraction, then obtains Zotero full-text and metadata-only values through the curated Zotero read capability; verify providers never own Zotero-derived metadata or content provenance.
- [x] 3.2 ~~Implement managed `uvx` MinerU session supervision and external HTTP selection, then obtain structured artifacts through the synchronous flow.~~ SUPERSEDED by task group 5 (see the group-5 header): delivered instead via the bundle-first one-shot CLI extraction.
- [x] 3.3 Implement local caching of MinerU ZIP artifact bundles with deterministic keys based on attachment bytes, provider/version/configuration, and provider-document parser schema.
- [ ] 3.4 Define and implement the SQLx SQLite indexing-state adapter, versioned migrations, atomic orchestrator-owned extraction/chunk/vector stage records, and enumerable prior point membership for completed vector sync; verify migration, smaller-rechunk stale-point planning, and failed-stage retry behavior.
- [ ] 3.5 Implement immutable index job planning shared by execution and `--dry-run`, classifying unchanged, extraction-required, reusable-extraction/chunking, metadata-refresh, and unavailable targets; verify dry-run creates no cache, ledger, embedding, vector, or vector-database side effects.
- [ ] 3.6 Implement `index extract` from the shared resolver and plan, persisting only validated artifact bundles and extraction-stage ledger state; verify extract does not chunk, embed, or vector-upsert.
- [ ] 3.7 Defer Qdrant payload materialization, metadata-only vector resync, collection compatibility validation, and all embedding/vector execution until the later shared embedding/retrieval contract defines the common client, configuration, and collection schema.

## 4. Verification

- [ ] 4.1 Add tests or fixtures for each source tier: MinerU provider extraction, provider-owned Zotero full-text fallback, and metadata-only fallback.
- [ ] 4.1a Add boundary tests proving ingestion does not import MCP schemas,
  generated Zotero SDK types, raw clients, or local/remote routing types.
- [x] 4.2 Add build-generation and golden tests that prove Typify-generated MinerU document types deserialize supported schema fixtures, and manual four-endpoint client request/response handling works against controlled responses. (The four-endpoint HTTP client portion is SUPERSEDED by task group 5.)
- [x] 4.2a Add schema-generation tests proving the jq workflow discovers the corpus element types deterministically, every generated per-type schema has valid JSON-array input, regeneration is byte-stable, and the complete corpus is represented by the committed artifacts.
- [x] 4.2b Add composition tests proving the RFC 6902 patch produces a draft-06-compatible `oneOf` with required single-value discriminator enums, rejects a failed patch without changing the source schema value, and Typify emits/deserializes the expected tagged variants for every observed element type.
- [x] 4.3 Add schema/type and golden parsing tests proving supported `content_list_v2` and `middle.json` structures construct MinerUDocument deterministically and retain native artifacts separately.
- [x] 4.4 Add tests proving MinerU and text-only providers chunk their own native content without a shared Document or compatibility matrix; test canonical locations with and without layout, specialized-chunk materialization, chunk identity stability, and renderer changes that do not alter chunk IDs.
- [x] 4.4a Add serde round-trip and invalidation tests for `ChunkProvenance<T>` provider-local composition and the concrete tagged persisted provenance union, including heterogeneous provider records and explicit unknown-provider-tag failure.
- [x] 4.5 Add process-lifecycle tests for the CLI child (spawn, bounded diagnostics, nonzero exit, cancellation, timeout, reaping) — the prior `uvx` readiness/restart supervisor tests are SUPERSEDED by task group 5.
- [ ] 4.6 Add tests that prove cache reuse and invalidation behave correctly across attachment-byte, provider-option, provider-version, provider-document schema, chunker, and renderer changes.
- [ ] 4.7 Add tests that prove the SQLite ledger preserves enough state to detect metadata-only resyncs separately from extraction/chunk invalidation.
- [ ] 4.8 Add tests that prove metadata-only changes trigger full payload overwrite against existing point IDs without rerunning extraction.
- [ ] 4.9 Add idempotency tests that prove reindexing unchanged provider-document content reuses logical chunk identities instead of creating duplicates while different provider representations remain distinct.
- [ ] 4.10 Add tests that prove phase-1 CLI selectors and `--dry-run` behave correctly for `index extract`, `index add --collection`, `index add --item`, `index add --all`, and default `index sync` behavior.
- [ ] 4.11 Add integration tests or scripted CLI verification that exercise `index extract`, planning, cache reuse, and SQLx state transitions against controlled fixtures; defer Qdrant verification until its shared contract exists.
- [ ] 4.12 Add comparison-harness tests that run selected provider/chunker profiles against a fixed corpus and report structural retention, chunk counts, latency, cache reuse, provenance completeness, and deterministic stability.
- [ ] 4.13 Add metadata contract tests that validate schema namespaces, reserved-key rejection, value/size/nesting limits, configured Qdrant metadata filters, and mixed-provider metadata retrieval.
- [ ] 4.14 Add artifact-retention tests that prove provider-agnostic storage helpers operate through trait bounds, configuration dispatch selects MinerU correctly, and rehydrated MinerU bundles expose required named artifacts.
- [ ] 4.15 Add tests proving that full-text and metadata-only source tiers do not request artifact-bundle retention or retrieval while preserving their source-tier/content provenance.

## 5. MinerU CLI extraction replacement

The completed HTTP-client, sync/task transport, and managed-server-supervisor work in tasks 1.4, 2.8, 2.9, 3.2, 4.2, and 4.5 is superseded by this group. Preserve only reusable provider document, schema-generation, artifact-cache, and chunking contracts; remove the superseded implementation and its tests as part of this group.

- [x] 5.1 Replace the generic document-carrying extraction result with a bundle-first ExtractionBackend contract that returns extraction identity and a lossless artifact bundle; add a concrete MinerU bundle-to-document parser and verify a cached bundle can reconstruct MinerUDocument without invoking an extractor.
- [x] 5.2 Define the pinned `uvx --from mineru[all]==<version> mineru` invocation configuration and **extractor configuration** fields for ordered extra arguments and an optional timeout defaulting to none (these are extractor-owned config, not per-extraction request values); reject input-path, output-path, and API-redirection arguments (also in config) and verify accepted tokens are forwarded literally without a shell.
- [x] 5.3 Implement a one-shot Tokio child-process backend that creates an application-owned temporary workspace, invokes the configured `uvx` MinerU CLI for one source input, captures bounded diagnostics, and verifies spawn and nonzero-exit failures are distinct structured errors.
- [x] 5.4 Implement cancellation and opt-in deadline handling for the CLI child, including explicit termination and reaping; verify no deadline waits for completion while cancellation and configured timeout return distinct failures after cleanup.
- [x] 5.5 Collect every regular file in the MinerU private output tree into stable relative artifact names, require unambiguous Markdown and supported `content_list_v2` artifacts, and verify missing or ambiguous required outputs fail without guessing while other emitted files are retained.
- [x] 5.6 Derive MinerUDocument from the retained `content_list_v2` artifact, populate MineruArtifactBundle from the full output tree, and verify the resulting document and MinerU chunk identities match supported structured fixtures.
- [x] 5.7 Update extraction/cache identity to incorporate the pinned MinerU package version and normalized effective arguments while excluding generated input/output paths, diagnostics, and timeout; verify equivalent invocations reuse cache artifacts and changed effective arguments invalidate them.
- [x] 5.8 Remove the MinerU HTTP/OpenAPI input, manual client, sync/task transport, managed-server supervisor, and their tests/configuration; verify no MinerU HTTP endpoint, readiness probe, or external-server runtime remains reachable from the V1 extraction path.
- [x] 5.9 Run focused CLI extraction and schema/chunk/cache tests, then `cargo fmt -- --check`, `cargo clippy --locked --all-features --all-targets -- -D warnings --no-deps`, and `cargo nextest run --workspace --locked --all-features`; record any live-MinerU prerequisite separately from unit-fixture verification.
