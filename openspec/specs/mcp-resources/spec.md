# mcp-resources Specification

## Purpose

Expose read-only MCP resources that let a model learn how to use Laboro and read what it retrieved: server instructions, documentation generated from code constants, the Zotero schema and the configured retrieval profiles, and cached MinerU pages and images linked from search hits.

## Requirements

### Requirement: Server SHALL send instructions and enable resources
The `initialize` result SHALL carry short `instructions` and advertise the `resources` capability. The instructions SHALL contrast native Zotero tools with `zotero_semantic_search`, list every retrieval profile as `name: description` with the default marked, say hits are cited with their `zotero://` links, item key and pages, and name the documentation resource URIs.

#### Scenario: Initialize
- **WHEN** a client initializes the server
- **THEN** the result has non-empty instructions mentioning `zotero_semantic_search`, each configured profile and `laboro://docs/semantic/retrieval-profiles`
- **AND** the capabilities include resources

### Requirement: Semantic documentation SHALL derive from code constants
`laboro://docs/semantic/point-schema` and `laboro://docs/semantic/filtering` SHALL be `text/markdown` documents generated from the payload index list, parent field allowlist, attachment field mapping and filter paths used by the code.

#### Scenario: Point schema
- **WHEN** `laboro://docs/semantic/point-schema` is read
- **THEN** it describes the roots `zotero.parent_item`, `zotero.attachment`, `chunk` and `index`, every field with type and meaning, which fields are indexed, and an example

#### Scenario: Filtering
- **WHEN** `laboro://docs/semantic/filtering` is read
- **THEN** each search input is listed with its payload field and Qdrant condition, with AND semantics, the bibliography exclusion and the year, creator, tag and collection pitfalls

### Requirement: Item-type documentation SHALL come from the Zotero schema
`laboro://docs/zotero/item-types` SHALL list item types with labels. `laboro://docs/zotero/item-types/{item_type}/fields` SHALL list that type's fields in order with base-field mapping and its creator types. The schema SHALL be fetched from the local API, then the web API, once per process.

#### Scenario: Known item type
- **WHEN** the fields resource of `journalArticle` is read
- **THEN** it returns Markdown with its fields in schema order and its creator types

#### Scenario: Unknown item type
- **WHEN** the fields resource of an unknown type is read
- **THEN** the server returns a resource-not-found error that points at `laboro://docs/zotero/item-types`

### Requirement: Content resources SHALL be served from the cache only
`laboro://items/{item_key}/abstract`, `laboro://attachments/{attachment_key}/document`, `.../pages/{page}` and `.../images/{image_name}` SHALL never trigger extraction. The attachment resolves through its Zotero `md5` and the configured MinerU options to the cached result ZIP.

#### Scenario: Cache miss
- **WHEN** the attachment has no valid cache entry
- **THEN** the read fails with a resource-not-found error suggesting `laboro index sync --item <key>`

#### Scenario: Document and abstract
- **WHEN** `document` is read for a cached attachment
- **THEN** the cached `markdown.md` is returned as `text/markdown`
- **AND** `abstract` returns `abstractNote` as `text/plain`, or not found when it is empty

### Requirement: Page resources SHALL render one page as Markdown
`pages/{page}` SHALL use a 1-based page number and return that page's blocks in reading order as `text/markdown`, omitting header, footer and page-number blocks and rendering headings by level. A page outside the document SHALL be not found.

#### Scenario: Page text
- **WHEN** page 1 of a cached attachment is read
- **THEN** the result contains its headings as `#`-prefixed lines and its text blocks, and no furniture

#### Scenario: Out of range
- **WHEN** page 0 or a page past the last page is read
- **THEN** the read fails with a resource-not-found error

### Requirement: Image resources SHALL validate names
`images/{image_name}` SHALL return the ZIP entry `images/{image_name}` as a blob whose mime type follows the extension (png, jpg, jpeg, gif, webp). Names containing `/`, `\` or `..`, or with another extension, SHALL be rejected.

#### Scenario: Image blob
- **WHEN** an existing PNG image name is read
- **THEN** the result is a base64 blob with mime type `image/png`

#### Scenario: Traversal
- **WHEN** the image name contains `..`, `/` or `\`
- **THEN** the read fails with an invalid-params error and no ZIP entry is opened

### Requirement: Search hits SHALL link their resources
Each `zotero_semantic_search` hit with an attachment key SHALL include `resources`: the page URIs of its pages and the image URIs of its chunk images. Content and documentation resources SHALL use the `laboro://` scheme.

#### Scenario: Hit links
- **WHEN** a hit has attachment `ATT1`, pages 3 and 4 and image `images/a.png`
- **THEN** `resources` lists `laboro://attachments/ATT1/pages/3`, `.../pages/4` and `laboro://attachments/ATT1/images/a.png`

#### Scenario: Old scheme
- **WHEN** a client reads `zotero://attachments/ATT1/pages/3`
- **THEN** the server answers that the resource does not exist

### Requirement: Retrieval profiles SHALL be documented from the configuration
`laboro://docs/semantic/retrieval-profiles` SHALL be a `text/markdown` document generated from the loaded configuration: per profile its description, index, prefetch vectors with their composition (level, blocks, context or fields, model), fusion, rerank, grouping and documents stage, the hit fields it returns, and its cost (query embeddings, rerank and extra queries).

#### Scenario: Choosing a profile
- **WHEN** the resource is read with profiles `hybrid` and `papers`
- **THEN** it explains that `papers` returns one document hit per item without pages, and that `hybrid` returns passages
