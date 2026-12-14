## Why

The two semantic changes (`add-rust-ocr-chunking-pipeline`, `add-qdrant-semantic-ingestion-retrieval`) and the schema-maintenance change (`generate-schema-driven-maintenance`) specify a single-user local indexer as if it were a distributed exactly-once system: durable job ledgers with compare-and-set completion, target and schema generations, replay snapshots, plan digests, repair intents, physical-binding fences, cursor-based deletion evidence, per-key cache lock protocols, eleven identities, and two example-derived code-generation pipelines. About a quarter of the repository (≈11–12k lines including tests and scripts) implements that machinery, most of it unreachable from production, while the user-visible goal — semantic search over a Zotero library — still does not exist.

The root cause is a missing observation: Qdrant upserts keyed by deterministic point IDs are idempotent, and the desired index state is always recomputable from Zotero plus the extraction cache. A rerun converges, so crash recovery, job replay, and generation fencing are unnecessary.

Separately, MinerU 4.x removed the one-shot `mineru -p … -o …` CLI the current provider runs through `uvx`. MinerU is now operated as a separately run API server (`mineru-api` / `mineru-kit api-server`) exposing an asynchronous `/v1/tasks` API that returns a result ZIP.

## What Changes

- **BREAKING** Supersede and delete the active changes `add-rust-ocr-chunking-pipeline`, `add-qdrant-semantic-ingestion-retrieval`, and `generate-schema-driven-maintenance`. Git history retains them.
- **BREAKING** Replace the uvx MinerU CLI provider with an HTTP client of a separately operated MinerU 4.x API server (`mineru-service-provider`).
- **BREAKING** Remove the SQLx ledger, migrations, offline query metadata, writer guard and catalog replay. Qdrant point payloads are the only index state; one advisory file lock serialises writing `index` commands.
- Replace job/generation/CAS orchestration with one idempotent sync loop keyed by a per-attachment content fingerprint (`semantic-index-sync`).
- Replace collection-schema reconciliation, repair intents and fences with an idempotent `ensure_collection` and an explicit `index rebuild`.
- Replace `/deleted?since=` cursor reconciliation and the removal-evidence taxonomy with a diff against a complete attachment listing guarded by a mass-deletion cap.
- Collapse eleven identities to two hashes: the extraction cache key and the index fingerprint (from which UUIDv5 point IDs derive).
- **BREAKING** Shrink configuration to `[zotero]`, `[storage]`, `[mineru]`, `[embedding]`, `[qdrant]`: one collection per configuration, one OpenAI-compatible embedding endpoint, one dense vector. Remove logical collections, `--into`, named vector bindings, profiles, retrieval profiles, and unused operational knobs.
- Replace the raw Qdrant REST filter grammar (and the parked `removal.patch`) with flat curated search filters.
- Replace the Zotero catalog snapshot/overlay/curated-DTO generator with a constant field allowlist over item `data` JSON; generate the Zotero SDK from the checked-in OpenAPI document alone.
- Replace the MinerU example-derived schema/Typify pipeline with small hand-written, unknown-tolerant serde types.
- Add `index sync` execution (extract → chunk → embed → upsert) and the `zotero_semantic_search` MCP tool so the product is usable end to end.
- Remove Phase-5 guard requirements, review-remediation and process prose from specs, `prepare_state_queries.py`, `test_qdrant_recipes.py`, and single-implementation traits.

## Capabilities

### New Capabilities
- `semantic-index-configuration`: the trimmed TOML namespaces for MinerU, embedding and Qdrant.
- `mineru-service-provider`: the MinerU 4.x API client, the result-ZIP cache, and document parsing.
- `semantic-index-sync`: the `index extract | sync | rebuild` commands, fingerprints, convergence, deletion, and locking.
- `semantic-point-payload`: chunking, point identity, payload roots, Zotero field allowlist, and payload indexes.
- `semantic-search`: the `zotero_semantic_search` MCP tool and its curated filters.

### Modified Capabilities
- `zotero-generated-schema-contract`: SDK generation reads only the checked-in OpenAPI document.

## Impact

- Deletes most of `src/semantic/{state,orchestration,planning,provenance,point_identity,qdrant/reconcile}`, the MinerU CLI/Typify modules, the Zotero reconciliation code in `src/zotero/indexing_service.rs`, `build_support/{mineru,zotero_schema}.rs`, `migrations/`, `.sqlx/`, `schemas/` MinerU inputs, and several Python scripts.
- Removes dependencies `sqlx`, `tonic`, `unicode-casefold` (if unused), and Typify build dependencies; adds no new runtime dependency (embeddings use `reqwest`, Qdrant uses the existing `qdrant-client`).
- Existing state databases become irrelevant and can be deleted; existing cache ZIPs from the CLI provider are not reused.
- `AGENTS.md` and `ARCHITECTURE.md` are rewritten to the new design.
