## Why

The project-authored Zotero Web API input repeats semantically identical inline
parameter schemas across operations. Progenitor therefore emits distinct
operation-specific Rust types, requiring adapters to parse and pass otherwise
identical values such as the library type.

## What Changes

- Define canonical OpenAPI schemas for the approved shared Zotero parameter
  concepts: library type, output format, sort field, sort direction, item
  search mode, include-trashed flag, and link-wrap flag.
- Make reusable parameter components reference the canonical schemas and make
  applicable operations reference the reusable parameter components.
- Verify that regeneration produces one shared Rust type per approved concept
  and adapt the handwritten Zotero service boundary to consume those types.
- Preserve distinct schemas where wire-shape similarity does not establish the
  same semantic identity, including item, collection, and saved-search keys.

## Capabilities

### New Capabilities
- `zotero-generated-schema-contract`: Canonical semantic schema reuse in the
  Zotero OpenAPI input and the generated Rust client.

### Modified Capabilities
- `zotero-module-boundary`: The internal Zotero boundary consumes canonical
  generated schema types without leaking generated types to its consumers.

## Impact

- Affected input: `openapi/zotero-web-api.json` and its Progenitor generation
  path in `build.rs`.
- Affected implementation: generated-client call sites and parsing in the
  internal `zotero` module.
- No external MCP tool request/response contract or new dependency is planned.
