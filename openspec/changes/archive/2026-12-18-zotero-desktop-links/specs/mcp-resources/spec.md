## MODIFIED Requirements

### Requirement: Server SHALL send instructions and enable resources
The `initialize` result SHALL carry short `instructions` and advertise the `resources` capability. The instructions SHALL contrast native Zotero tools with `zotero_semantic_search`, say hits are cited by `item_key` and pages, name the documentation resource URIs, and say that `zotero://` links in hits open in Zotero desktop while `laboro://` resources are read through MCP.

#### Scenario: Initialize
- **WHEN** a client initializes the server
- **THEN** the result has non-empty instructions mentioning `zotero_semantic_search` and `laboro://docs/semantic/point-schema`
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

### Requirement: Search hits SHALL link their resources
Each `zotero_semantic_search` hit with an attachment key SHALL include `resources`: the page URIs of its pages and the image URIs of its chunk images. Content and documentation resources SHALL use the `laboro://` scheme.

#### Scenario: Hit links
- **WHEN** a hit has attachment `ATT1`, pages 3 and 4 and image `images/a.png`
- **THEN** `resources` lists `laboro://attachments/ATT1/pages/3`, `.../pages/4` and `laboro://attachments/ATT1/images/a.png`

#### Scenario: Old scheme
- **WHEN** a client reads `zotero://attachments/ATT1/pages/3`
- **THEN** the server answers that the resource does not exist
