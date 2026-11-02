# Zotero schema inputs

This directory contains the offline inputs used by the build-time Zotero schema
generator. The snapshot describes Zotero's native API catalog; it is not itself
the application's payload schema or a complete JSON wire-type specification.

| File | Purpose |
|---|---|
| `api-schema.json` | Response body captured from the official API catalog endpoint |
| `api-schema.provenance.json` | Source URL, catalog version, response ETag (or `null`), and SHA-256 of the exact body bytes |
| `payload-overlay.json` | Reviewed allowlist and projection rules for the curated parent-item and attachment payload roots |

## Source of the catalog

The maintained source is the catalog served by
[`https://api.zotero.org/schema`](https://api.zotero.org/schema), not a catalog
copied from GitHub. Those sources can be at different revisions, so a GitHub
snapshot is useful for reference but is not a substitute for the API response.
The API response's own `version`, `itemTypes`, fields, and creator roles are
preserved. Native field names remain the wire names; a `baseField` relation does
not rename the field. The checked-in API snapshot is version **42**; its paired
provenance file records the exact ETag and SHA-256 for that snapshot.

The provenance file is paired with the body: `schema_version` must match the
body's `version`, and `sha256` must match the exact bytes in `api-schema.json`.
The build checks this pair offline and fails closed if it is inconsistent. Do
not manually combine a body and provenance from different fetches.

## What the overlay controls

The generator normalizes the native catalog, then intersects it with the
explicit `payload-overlay.json` registry. The overlay selects the approved
fields and records their wire spelling, curated Rust member, shape, and source
category. Its bounded categories distinguish:

- `catalog`: a field that must exist in the native API catalog;
- `protocol`: an API data value not listed as a catalog field;
- `envelope`: item-level identity/version/link values;
- `aggregate`: curated creators, tags, relations, or links;
- `resolved`: readable collection memberships produced by resolution.

This distinction matters because the API catalog is not a complete protocol
record or payload contract. A new catalog field does **not** enter either
payload root unless an explicit reviewed overlay change adds it. Refreshing the
catalog never edits the overlay. The overlay also constrains nested creator,
tag, link, and membership record shapes and their required-value rules.

The approved source DTO inventory is intentionally complete for these roots,
but bounded to the following data:

| Root | Approved values |
|---|---|
| Parent item | `key`, `itemType`; the catalog-backed bibliographic strings in the overlay; `version`, `dateAdded`, `dateModified`; curated `creators`, `tags`, `collections`, `relations`, and `links` |
| Attachment | `key`, `itemType`, `parentItem`, `linkMode`, `title`, `contentType`, `filename`, `charset`; `version`, `dateAdded`, `dateModified`; curated `tags`, `relations`, and `links` |

The exact catalog-backed parent strings and each field's source, Rust member,
and shape are recorded in `payload-overlay.json`, which is the authoritative
inventory. The current catalog-backed parent string set is `title`,
`abstractNote`, `shortTitle`, `publicationTitle`, `bookTitle`, `conferenceName`,
`proceedingsTitle`, `university`, `publisher`, `place`, `date`, `language`,
`volume`, `issue`, `pages`, `edition`, `series`, `seriesTitle`, `DOI`, `ISBN`,
`ISSN`, `url`, `rights`, `archive`, `archiveLocation`, `callNumber`,
`libraryCatalog`, and `extra`. It does not authorize arbitrary SDK extras or
operational file metadata. In particular, catalog presence alone does not add
fields such as `citationKey` or `accessDate`.

The generated contracts are concrete curated data, not generated SDK types.
The SDK remains inside the Zotero capability; it must not leak into MCP or
semantic payload contracts. The current Zotero source-read paths use the
generated SDK-to-domain projections to populate the complete approved parent
and attachment DTOs, including changed-item reads and resolved collection
memberships. Treat the overlay as the approved DTO and payload field inventory;
it does not permit arbitrary SDK extras or transport metadata. These source and
payload-building foundations do not mean semantic indexing or Qdrant
orchestration is available end-to-end at runtime.

## Refresh and review

Refresh only when intentionally reviewing an upstream catalog update:

```bash
just refresh-zotero-schema
```

The recipe invokes `uv run --script scripts/refresh_zotero_schema.py`. The helper
is a self-contained PEP 723 inline-script-metadata executable (shebang
`#!/usr/bin/env -S uv run --script`, `requires-python >=3.11`, empty dependency
list), so it needs `uv` but no separate Python install and no third-party
packages. It requires network access to the official endpoint and is a
developer maintenance tool, not a build prerequisite. The helper sends a
conditional request using the saved ETag. A `304 Not Modified` leaves the
checked-in files untouched. A new body and provenance are staged and validated
as a pair before publication. Each file replacement is atomic per file, but the
two-file publication is not one atomic operation; ordinary publication failures
attempt to restore the previous pair. The pair is digest-bound, so if an
interrupted publication leaves a mismatch, the next build or refresh rejects the
pair rather than consuming it.

After a refresh:

1. Review `api-schema.json` and `api-schema.provenance.json` together. Confirm
   the source URL, body version, ETag state, and digest correspond.
2. Run the refresh-helper tests (either form works; they need `uv`, not a
   separate Python install):

   ```bash
   ./scripts/tests/test_refresh_zotero_schema.py -q
   # or:
   uv run --script scripts/tests/test_refresh_zotero_schema.py -q
   ```

3. Run `just build` and the relevant Rust tests. Review any generated contract
   or source-projection changes along with the inputs.
4. Treat any desired payload field change as a separate allowlist review. Do
   not add every newly discovered catalog field, and do not widen the overlay
   merely to make a refresh pass.

The build consumes only the checked-in snapshot, provenance, overlay, and
OpenAPI input. It does not fetch the catalog. For module ownership and the
generated `OUT_DIR` artifacts, see [`../../ARCHITECTURE.md`](../../ARCHITECTURE.md).
