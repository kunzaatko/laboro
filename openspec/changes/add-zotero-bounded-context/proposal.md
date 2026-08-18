## Why

The completed `refactor-zotero-library-tools-driver` change centralizes Zotero
configuration, typed local/remote client selection, and request policy behind
`ZoteroDriver`. A stable module boundary is still needed before indexing begins:
shared Zotero code must not depend on MCP models, and consumers must not see
generated SDK types or client plumbing.

## What Changes

- Establish a bounded internal `zotero` module with a curated `pub(crate)`
  capability surface.
- Keep generated SDK types, HTTP/request policy, typed local/remote clients,
  verification, routing, and construction private to that module.
- Define concrete Zotero domain contracts for read options/results, attachment
  content, metadata, versions, write outcomes, and errors.
- Preserve concrete typed client composition and the selected-read-service enum;
  do not replace them with a general read-service trait or trait object.
- Make MCP library tools map MCP schemas to/from Zotero contracts.
- Make future ingestion use Zotero capabilities only, never MCP models, raw
  clients, or generated SDK types.
- Amend all planned pipeline changes to apply against this boundary.

## Capabilities

### New Capabilities
- `zotero-module-boundary`: Internal Zotero ownership, curated capability
  surface, contract rules, and consumer dependency restrictions.

### Modified Capabilities
- `document-indexing-pipeline`: Ingestion uses bounded Zotero read contracts.
- `document-source-priority`: Zotero fallback tiers use the bounded read surface.
- `qdrant-collection-contract`: Payloads use canonical domain contracts.
- `semantic-search`: Retrieval consumes stored payload contracts only.
- `local-compose-stack`: Compose configures, but never recreates, Zotero routing.

## Impact

- Affected code: completed driver/service/client/router code moves under
  `src/zotero/`; `library_tools` becomes a pure MCP adapter; future indexing
  consumes only the curated read surface.
- Dependencies: follows `refactor-zotero-library-tools-driver` and precedes
  `add-rust-ocr-chunking-pipeline`, `add-qdrant-semantic-retrieval`, and
  `add-compose-service-topology`.
