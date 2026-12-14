## 1. Shear unreachable machinery

- [ ] 1.1 Delete the SQLx state module, migrations, `.sqlx/`, the `sqlx` dependency, the writer guard and the catalog replay.
- [ ] 1.2 Delete job orchestration, `VectorSyncPlan`/confirmation, collection-schema state, Qdrant reconcile, and the provenance/document-identity models.
- [ ] 1.3 Delete Zotero reconciliation: changed/deleted fetches, cursors, removal evidence, and stable-version retry.
- [ ] 1.4 Delete cache per-key locks and entry lifecycle states, keeping temp-file-plus-rename publication and safe artifact names.
- [ ] 1.5 Delete `index add`, `--into`, the Phase-5 guards, and single-implementation traits (`ExtractionBackend`, `Chunker`, and `BundleRehydrator` where unneeded).
- [ ] 1.6 Delete `deferred-qdrant-filter/`, `scripts/prepare_state_queries.py`, `scripts/tests/test_qdrant_recipes.py`, and related justfile recipes.
- [ ] 1.7 Remove the now-unused dependencies (`sqlx`, `tonic`, and others left without users) and the `ZoteroMCP-irh` dead-code allowances.

## 2. MinerU service provider

- [ ] 2.1 Replace the `[providers.mineru]` grammar with the `[mineru]` server namespace.
- [ ] 2.2 Implement the `/v1/tasks` client (create, upload, poll, download, cancel) with origin-scoped bearer auth, plus a health check.
- [ ] 2.3 Implement the result-ZIP cache key, validation, and atomic publication.
- [ ] 2.4 Write hand-written `structured_content.json` types and a parser; delete the uvx CLI provider, `build_support/mineru.rs`, the MinerU schema inputs, and the Typify output.
- [ ] 2.5 Implement the structure-aware chunker and contextual embed text.
- [ ] 2.6 Rewire `index extract` to the service provider and add the `just mineru-start`/`mineru-stop` recipes.

## 3. Zotero field allowlist

- [ ] 3.1 Implement parent and attachment projection from item `data` JSON with a constant allowlist and derived fields.
- [ ] 3.2 Delete the catalog snapshot, provenance, overlay, `build_support/zotero_schema.rs`, `refresh_zotero_schema.py` and its tests. Fold any fields the MCP tools need into `openapi/zotero-web-api.json`.

## 4. Vector sync

- [ ] 4.1 Add the `[embedding]` and `[qdrant]` namespaces.
- [ ] 4.2 Implement the OpenAI-compatible embedding client with batching, dimension probing, and bounded retry.
- [ ] 4.3 Implement the Qdrant store: `ensure_collection`, payload indexes, the state scroll, upsert, delete-by-filter, and set-payload.
- [ ] 4.4 Implement fingerprints, point IDs, and payload composition with four roots.
- [ ] 4.5 Implement `index sync` (scoped, `--all`, `--dry-run`, `--force`), `index rebuild`, the advisory lock, and progress output.

## 5. Semantic search

- [ ] 5.1 Implement the `zotero_semantic_search` MCP tool with curated filters and self-describing hits; update the tool-surface snapshots.

## 6. Documentation and verification

- [ ] 6.1 Rewrite `ARCHITECTURE.md`, `AGENTS.md`, and the README quick start (Qdrant, MinerU, Ollama, configuration example, commands).
- [ ] 6.2 Pass `cargo fmt -- --check`, clippy with `-D warnings`, `cargo nextest run --workspace --locked --all-features` (offline tests), and `openspec validate simplify-semantic-index-mvp --strict`.
- [ ] 6.3 Run a manual end-to-end smoke test against local Zotero, MinerU, Ollama and Qdrant.
