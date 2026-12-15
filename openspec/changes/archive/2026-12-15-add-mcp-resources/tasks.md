## 1. Documentation and instructions

- [x] 1.1 Add server instructions and enable the resources capability.
- [x] 1.2 Generate and snapshot `zotero://docs/semantic/point-schema` and `zotero://docs/semantic/filtering` from the code constants.
- [x] 1.3 Add the Zotero item-type resources over a lazily fetched, process-cached schema, tested against a fixture.

## 2. Document content

- [x] 2.1 Resolve attachment key to cache entry without extracting.
- [x] 2.2 Serve abstract, document, page and image resources with the specified mime types and errors.
- [x] 2.3 Add `resources` to semantic search hits and update the snapshot.

## 3. Verification

- [x] 3.1 Tests for listing, templates, every read path, unknown URI, traversal rejection and instructions.
- [x] 3.2 Pass fmt, clippy, nextest and `openspec validate add-mcp-resources --strict`.
