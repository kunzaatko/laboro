## 1. Validate the generation approach

- [x] 1.1 Map the current inline occurrences and existing parameter components
  for all seven approved concepts; confirm parameter name, location,
  requiredness, defaults, and wire values agree before replacement.
- [x] 1.2 Convert `LibraryType` into the schema → reusable parameter → operation
  reference chain, regenerate the client, and prove representative generated
  builders use one canonical type. Stop and revise the design if this fails.

  **Naming decision (resolves the design gate):** a canonical schema named
  `LibraryType` collides with the existing generated `LibraryType { User, Group }`
  enum produced from `Library.properties.type`. These are genuinely distinct wire
  values (`user`/`group` vs `users`/`groups`) so both must coexist. Per user
  decision (2026-08-18), the `users`/`groups` path-param value is canonical for
  the shared library-type concept, so the canonical schema keeps the name
  `LibraryType`. The `Library.type` discriminator enum is extracted into a new
  named schema `LibraryObjectType` (enum `user`/`group`) so its generated type no
  longer collides. Verified: regenerated client now emits exactly one
  `enum LibraryType { Users, Groups }` reused across operations; the ~40
  operation-specific `*LibraryType` enums are gone.

## 2. Canonicalize the approved parameter schemas

- [x] 2.1 Add canonical schemas and schema references for `OutputFormat`,
  `SortField`, `SortDirection`, and `ItemSearchMode`; replace matching inline
  operation parameters with component references.
- [x] 2.2 Add canonical schemas and schema references for `IncludeTrashed` and
  `Linkwrap`; replace matching inline operation parameters with component
  references.
- [x] 2.3 Verify the schema preserves all endpoint-specific parameters that do
  not meet the semantic-equivalence criteria.

## 3. Adapt the internal generated-client boundary

- [x] 3.1 Update internal `zotero` service and helper code to use canonical
  generated types and remove conversions that only existed for duplicated types.
- [x] 3.2 Update generated httpmock helpers and focused unit tests affected by
  regenerated type names and builder signatures.

## 4. Verify

- [x] 4.1 Add focused regression tests covering shared `LibraryType` parsing and
  representative cross-operation builder compatibility.

  Renamed the per-operation `parse_library_type_patch_valid/invalid` to
  `parse_library_type_canonical_valid/invalid` in both `integrations.rs` and
  `service.rs` and annotated them with the canonical `types::LibraryType`. Added
  `httpmock_client_tests::canonical_types_reuse_across_operation_builders`
  proving one canonical `library_type` value drives the `list_top_items`,
  `get_item`, and `list_items` builders, and one canonical `OutputFormat` value
  is passed to the `list_top_items` builder.
- [x] 4.2 Run `just format`, `cargo clippy --locked --all-features --all-targets -- -D warnings --no-deps`, and `cargo nextest run --workspace --locked --all-features`.

  `cargo fmt -- --check` and `cargo clippy ... -D warnings` pass clean. `cargo
  nextest run --package zotero-mcp --locked --all-features`: 276 tests pass (incl.
  the new regression test). Integration tests in `zotero-mcp-tests` require a
  live Zotero local API / web API (read needs `localhost:23119`, write hit the
  real web API which returned 429 rate-limit) and fail only for those
  environmental reasons — unrelated to this change.
