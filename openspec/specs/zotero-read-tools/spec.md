# Zotero Read Tools Specification

## Purpose

Define the MCP read tools for Zotero-native retrieval and search that use the local Zotero API, and the integration-test infrastructure that validates end-to-end read behavior against a seeded Zotero read test collection.

This capability is distinct from semantic retrieval (Qdrant-backed search); the two search modes are not merged.
## Requirements
### Requirement: MCP SHALL expose Zotero-native read tools
The system SHALL expose exactly five core Zotero-native read tools for the active configured Zotero library: `zotero_search_items`, `zotero_get_items`, `zotero_list_collections`, `zotero_list_tags`, and `zotero_get_attachment_content`.

These tools SHALL use the active configured library context and MUST NOT require per-call `library_id`, `library_type`, user IDs, or group IDs in their input schemas.

#### Scenario: Caller performs a native search
- **WHEN** a caller invokes `zotero_search_items`
- **THEN** the MCP accepts a domain-shaped search request for the active configured library rather than requiring library identity parameters

#### Scenario: Caller fetches enriched item records
- **WHEN** a caller invokes `zotero_get_items`
- **THEN** the MCP accepts one or more Zotero item keys and returns normalized item records for the active configured library

#### Scenario: Caller needs attachment content
- **WHEN** a caller invokes `zotero_get_attachment_content`
- **THEN** the MCP resolves attachment-oriented content for the active configured library without exposing Zotero transport routing details in the request

### Requirement: Native search SHALL remain distinct from semantic search
The system SHALL treat Zotero-native metadata and full-text-oriented search as a capability distinct from semantic retrieval.

`zotero_search_items` SHALL execute only against Zotero-native retrieval behavior and MUST NOT delegate ranking or retrieval to the semantic-search capability.

#### Scenario: Caller invokes the native search tool
- **WHEN** a caller performs a metadata or Zotero-native full-text search through `zotero_search_items`
- **THEN** the MCP executes that request without consulting the semantic vector backend

#### Scenario: Caller needs semantic retrieval
- **WHEN** a caller requires embedding-based or semantic-search behavior
- **THEN** the MCP directs the caller to the separate semantic-search capability rather than merging the two search modes

### Requirement: Read responses SHALL preserve Zotero version context
Every read tool SHALL return structured output that preserves relevant Zotero version context and execution context needed by downstream write or synchronization flows.

At minimum, read-tool outputs SHALL include:

- a short text summary suitable for MCP `content`,
- structured result data suitable for MCP `structuredContent`,
- the active library identity,
- the backend source used for the read,
- the most relevant Zotero version context available for the response, and
- warnings or truncation metadata when the full requested result cannot be returned.

#### Scenario: Read response includes version information
- **WHEN** a read operation returns a Zotero object or collection result with version headers or version fields
- **THEN** the MCP includes that version context in the structured response context rather than discarding it

#### Scenario: Read result is paginated or truncated
- **WHEN** a search or list operation cannot return the entire logical result in one response
- **THEN** the MCP returns pagination or truncation metadata and does not silently omit the extra results

### Requirement: Read-tool inputs SHALL use explicit domain-shaped request objects
The system SHALL define read-tool input schemas as explicit domain-shaped objects rather than flat endpoint-mirroring parameter bags.

`zotero_search_items` SHALL organize its request into `query`, `filters`, `sort`, `page`, and `include` sections.

- `query.text` SHALL be required.
- `query.mode` SHALL be an explicit enum that distinguishes title/creator/year-oriented search from broader Zotero-native search that may include full-text-backed matching.
- `filters` SHALL be an object and SHALL NOT be replaced by top-level free-form filter keys.
- `sort.field` SHALL be an explicit enum.
- `sort.direction` SHALL be `asc` or `desc`.
- `page.limit` SHALL be explicit when pagination is requested.
- `page.cursor` SHALL be opaque.
- `include` SHALL be an object of explicit booleans or closed enums and SHALL NOT accept arbitrary field names.

`zotero_get_items` SHALL organize its request around `item_keys` and an `include` section that requests optional expansions such as notes, attachments, collections, tags, relations, and full-text views.

- `item_keys` SHALL be a required array of one or more Zotero item keys.
- `include.notes`, `include.attachments`, `include.collections`, `include.tags`, and `include.relations` SHALL be explicit booleans.
- `include.fulltext` SHALL be an explicit enum with `none`, `excerpt`, and `full` modes.

`zotero_list_collections` and `zotero_list_tags` SHALL organize their requests around explicit scope/filter sections plus pagination and include metadata.

`zotero_get_attachment_content` SHALL organize its request around an explicit `target` object, an explicit `content` selector, and an optional `page` object.

- `target.kind` SHALL be a discriminator.
- `content.kind` SHALL be a discriminator.
- `page` SHALL be valid only for page-scoped extraction modes.

#### Scenario: Caller requests filtered search results
- **WHEN** a caller needs to combine search text, tags, collection scope, and response expansions
- **THEN** the tool schema provides explicit query/filter/include sections instead of a flat unordered parameter bag

#### Scenario: Caller requests expanded item bundles
- **WHEN** a caller requests items together with notes, attachments, tags, or relations
- **THEN** the tool schema uses an explicit `include` section to request those expansions

### Requirement: Each read tool SHALL define concrete request fields
The system SHALL define the concrete request fields for each read tool as part of the stable MCP contract.

`zotero_search_items` SHALL accept only the following top-level request fields:

- `query`
- `filters`
- `sort`
- `page`
- `include`

Within those sections, the v1 request contract SHALL support at least:

- `query.text`
- `query.mode`
- `filters.collection_keys`
- `filters.tags_all`
- `filters.tags_any`
- `filters.item_types`
- `filters.has_attachments`
- `filters.include_trashed`
- `sort.field`
- `sort.direction`
- `page.limit`
- `page.cursor`
- `include.snippet`
- `include.child_counts`
- `include.collections`
- `include.tags`

`zotero_get_items` SHALL accept only:

- `item_keys`
- `include`

Within `include`, the v1 request contract SHALL support at least:

- `notes`
- `attachments`
- `collections`
- `tags`
- `relations`
- `fulltext`

`zotero_list_collections` SHALL accept only:

- `scope`
- `page`
- `include`

Within those sections, the v1 request contract SHALL support at least:

- `scope.root_collection_key`
- `scope.mode`
- `scope.include_trashed`
- `page.limit`
- `page.cursor`
- `include.path`
- `include.child_counts`
- `include.item_counts`

`zotero_list_tags` SHALL accept only:

- `filters`
- `page`
- `include`

Within those sections, the v1 request contract SHALL support at least:

- `filters.prefix`
- `filters.collection_key`
- `filters.item_type`
- `page.limit`
- `page.cursor`
- `include.counts`

`zotero_get_attachment_content` SHALL accept only:

- `target`
- `content`
- `page`

Within those sections, the v1 request contract SHALL support at least:

- `target.kind`
- `target.attachment_key` for direct attachment targeting
- `target.parent_item_key` and `target.selection_mode` for parent-item targeting
- `content.kind`
- `page.start`
- `page.end`

#### Scenario: Caller validates a search request
- **WHEN** a caller submits `zotero_search_items`
- **THEN** the MCP validates the request against those named sections and fields instead of accepting arbitrary top-level keys

#### Scenario: Caller validates an attachment-content request
- **WHEN** a caller submits `zotero_get_attachment_content`
- **THEN** the MCP validates the target and content discriminators before performing attachment resolution

### Requirement: Search and list read tools SHALL support cursor-based pagination metadata
The system SHALL expose cursor-oriented pagination for search and list tools that can return multi-page result sets.

At minimum, `zotero_search_items`, `zotero_list_collections`, and `zotero_list_tags` SHALL accept page-size controls and an opaque cursor when continuing a result set, and their outputs SHALL return the next cursor when more results remain.

#### Scenario: Caller continues a previous result set
- **WHEN** a caller provides a pagination cursor to a search or list tool
- **THEN** the MCP resumes that logical result set and returns the next cursor if further results remain

### Requirement: Attachment content retrieval SHALL be first-class
The system SHALL provide `zotero_get_attachment_content` as a first-class read tool for attachment-oriented workflows.

The attachment-content request SHALL use an explicit target object to distinguish attachment-key access from parent-item-based resolution, and it SHALL use an explicit content-mode selector to distinguish metadata, full-text, file-reference, and page-scoped extraction requests.

The `target.kind` discriminator SHALL support exactly these v1 modes:

- `attachment_key`
- `parent_item`

The `content.kind` discriminator SHALL support exactly these v1 modes:

- `metadata`
- `fulltext`
- `file_reference`
- `page_text`

When `target.kind` is `parent_item`, the request SHALL include `parent_item_key` and `selection_mode`. `selection_mode` SHALL be an explicit enum and SHALL support at least `first_attachment` and `first_pdf`.

When `content.kind` is `page_text`, the request SHALL include `page.start` and `page.end`, and the MCP SHALL reject the request if the page range is missing or invalid.

#### Scenario: Caller targets an attachment directly
- **WHEN** a caller provides an attachment-key target and requests full-text or file-oriented content
- **THEN** the MCP resolves that attachment and returns a normalized attachment-content result

#### Scenario: Caller targets a parent item for attachment access
- **WHEN** a caller provides a parent-item target and a selection mode for the attachment to inspect
- **THEN** the MCP resolves the attachment according to that explicit target mode rather than relying on ambiguous implicit selection

### Requirement: Read outputs SHALL use a common structured envelope
Every read tool SHALL return a structured result envelope with stable top-level fields.

The structured result for every read tool SHALL include at least:

- `summary`
- `context`
- `warnings`
- `partial_failures`

`context` SHALL include at least:

- `library.type`
- `library.id`
- `source`
- `library_version` when available

In addition, each read tool SHALL expose exactly one primary domain result field:

- `zotero_search_items` → `items` plus `page`
- `zotero_get_items` → `items`
- `zotero_list_collections` → `collections` plus `page`
- `zotero_list_tags` → `tags` plus `page`
- `zotero_get_attachment_content` → `attachment`

#### Scenario: Caller reads a paginated search result
- **WHEN** `zotero_search_items` returns one page of matches
- **THEN** the structured output includes `summary`, `context`, `items`, `page`, `warnings`, and `partial_failures`

#### Scenario: Caller reads an attachment result
- **WHEN** `zotero_get_attachment_content` returns attachment-oriented content
- **THEN** the structured output includes `summary`, `context`, `attachment`, `warnings`, and `partial_failures`

### Requirement: Read tools SHALL prefer local reads and fall back to authenticated remote reads
The system SHALL route Zotero-native read tools through a shared read-service selection policy that selects one backend per request: it prefers a validated enabled local Zotero API path, otherwise selects an authenticated enabled web API path, and fails explicitly when neither usable path exists. It SHALL NOT retry an operation through the alternative backend after the selected backend returns an operation-level error.

The structured `context.source` field in every read-tool result SHALL identify the actual backend used for the completed request.

#### Scenario: Local API is available for a read request
- **WHEN** a caller invokes any Zotero-native read tool and the enabled local Zotero API has passed its health check
- **THEN** the MCP performs the read through the local API path and returns `context.source` as `local-api`

#### Scenario: Local API is unavailable and authenticated remote access exists
- **WHEN** a caller invokes any Zotero-native read tool, no validated enabled local API path exists, and authenticated enabled remote access exists
- **THEN** the MCP performs the read through the remote API path and returns `context.source` as `web-api`

#### Scenario: No usable read backend exists
- **WHEN** a caller invokes any Zotero-native read tool and neither a validated enabled local API path nor an authenticated enabled remote API path is usable
- **THEN** the MCP returns an actionable internal error without a successful structured tool-result envelope instead of silently selecting an unauthenticated or unsupported path

#### Scenario: Selected local request fails
- **WHEN** a validated enabled local API path is selected for a read and the operation fails
- **THEN** the MCP surfaces the local operation error and SHALL NOT retry that operation through the web API

#### Scenario: Selected remote request fails
- **WHEN** an authenticated enabled remote API path is selected for a read and the operation fails
- **THEN** the MCP surfaces the remote operation error and SHALL NOT retry that operation through the local API

#### Scenario: Local transport is disabled
- **WHEN** local transport is disabled and an authenticated enabled remote API path exists
- **THEN** the MCP performs the read through the remote API path and returns `context.source` as `web-api`

#### Scenario: Remote transport is disabled
- **WHEN** remote transport is disabled and a validated enabled local API path exists
- **THEN** the MCP performs the read through the local API path and returns `context.source` as `local-api`

