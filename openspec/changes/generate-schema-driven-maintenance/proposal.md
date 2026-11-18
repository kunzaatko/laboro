# Proposal

## Why

The Phase-4 human follow-up (`ZoteroMCP-3z6.4.10`) identified three sources of schema drift: one build script owns unrelated generators; MinerU repeats container dispatch and invents rendering categories instead of retaining nested source discriminators; and Zotero payload serialization repeats a curated field table while the SDK and attachment contracts drop approved source values before serialization. Generate the repetitive parts from reviewed offline inputs without weakening typed parsing or capability boundaries.

## What Changes

- Split `build.rs` into a small entry point and focused build-support modules, preserving existing Progenitor client/httpmock and composed MinerU Typify generation.
- Generate MinerU container/bbox access and nested discriminator traversal from the same composed schema used for Typify, with checked correspondence to generated Rust names. Retain handwritten text extraction where it embodies provider behavior rather than schema structure.
- Apply an explicit draft-06 composition-time compatibility overlay (`type:["array","null"]`, integer items, bbox not required): missing/null bbox means no bbox; a present bbox must have four coordinates at document validation. Never fabricate `[0,0,0,0]`. Prove both composed schema shape and actual generated missing/null/array deserialization; use no OpenAPI nullable flag.
- Replace scalar guessed `content_type` with all actual nested `type` strings, excluding the outer node discriminator. Define deterministic traversal and first-seen deduplication; nodes without nested runs contribute no content types. Keep `chunk.content_types` a flat string array, omitted when empty. Bump the MinerU chunk payload version to 2.
- Check in an API-served `https://api.zotero.org/schema` snapshot and provenance, refreshable explicitly by a `just` recipe. Normalize its native catalog format and combine it with a small explicit overlay for the already-approved payload table, envelope sources, attachment fields, JSON types, and omission rules.
- Generate concrete curated Zotero DTOs, SDK-to-domain projections, and per-root serialization from that one approved registry; augment the in-memory OpenAPI generator input with missing approved read fields so values survive SDK decoding. Complete parent and attachment source plumbing, including all readable memberships/full ancestor paths in batched changed-parent reads. Omit invalid optional nested records rather than leave broken required shapes after empty-member removal; preserve zero only in valid records. Do not expand the payload allowlist.
- Approved developer-ergonomics follow-up: make the refresh and test scripts native executable uv/PEP 723 entry points (`#!/usr/bin/env -S uv run --script`, `requires-python = ">=3.11"`, `dependencies = []`), and align `just`/documentation/test invocations. Add selective Rust-construction `Default` support for exactly `ItemData`, `Item`, `CollectionData` and `Collection`, replacing evidenced optional-field boilerplate while callers explicitly supply required values, without relaxing schema/Serde required fields or deriving Default globally or on enums.

## Capabilities

### New Capabilities

- `mineru-source-projection`: schema-aligned typed container access, optional bbox compatibility, and source-native nested content-type facts for MinerU chunks.
- `zotero-payload-schema`: reviewed API catalog snapshot, explicit curated overlay, complete source projection, and generated per-root payload serialization.

### Modified Capabilities

- `zotero-generated-schema-contract`: deterministic offline generation from the checked-in OpenAPI input plus normalized approved catalog additions; client and httpmock helpers use the same augmented input and preserve existing shared schemas.

## Impact

Affected implementation areas: `build.rs`, new `build_support/` modules, `schemas/zotero/`, `justfile` and refresh tooling, private Zotero generated inclusion/curated indexing records and adapters, `src/semantic/zotero_payload.rs`, MinerU generated inclusion/element/document/chunker/materializer code, focused tests and contributor/architecture documentation. The approved follow-up also covers selective SDK construction defaults and existing fixture literals. No new runtime dependency is planned; Python >=3.11 and uv are developer-script requirements only, never Rust-build requirements. Refresh uses the standard library with no httpx or other script dependency; canonical entry points are `./scripts/refresh_zotero_schema.py` and `./scripts/tests/test_refresh_zotero_schema.py`.

This change refines the still-active `add-rust-ocr-chunking-pipeline` and `add-qdrant-semantic-ingestion-retrieval` contracts; it does not duplicate their orchestration or ingestion tasks. Their approved Zotero field tables, flat payload roots, optional location facts, point identity, and index declarations remain authoritative. Coordinate archive order so those prerequisite capabilities exist before this follow-up is archived. No archive is requested now.

## Non-goals

No production implementation during proposal creation; no new extraction provider, provider-neutral/raw-JSON document, global typed full payload, runtime schema fetching, schema-driven automatic allowlist growth, arbitrary modality inference, new Qdrant/SQLx/orchestration behavior, dependency/pin upgrades, or new Zotero write feature. Preserve the user's uncommitted `elements.rs` edits; implementation must reconcile that diff explicitly rather than overwrite it. `NonZeroU32` payload versions and Qdrant client/server pins already landed and are not work to redo. Do not close the human review issue or the standing blocked 1.10/2.9 chain as a consequence of planning.

## Execution Authorization

The user's existing authorization permits implementation after adversarial plan review/remediation; this change adds no separate implementation-request or human-approval gate. Escalate only actual unresolved product choices. This remediation handoff is artifacts-only and does not implement, stage, commit, push, archive or force-close issues.

## Housekeeping Status (2026-11-03)

The user approved the schema-maintenance slice and uv/selective-Default follow-up. Implementation and review work is complete at **28/29 tasks**; 6.2 remains unchecked because today's configured workspace run still had nine SDK write-guard HTTP 429 failures despite a successful single safe read-only preflight. Detailed results are recorded in tasks.md; no all-quality-gates-pass claim is made. Archival remains parked until the prerequisite OCR/Qdrant capabilities exist in main specs, even if the live gate later passes. The user will commit; this housekeeping does not archive, change the index, stage, commit, push, mutate Beads or alter human phase gates or 1.10/2.9.
