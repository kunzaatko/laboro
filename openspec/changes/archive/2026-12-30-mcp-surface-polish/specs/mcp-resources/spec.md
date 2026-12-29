## MODIFIED Requirements

### Requirement: Server SHALL send instructions and enable resources
The `initialize` result SHALL carry short `instructions` and advertise the `resources` capability. The instructions SHALL describe how the tools relate, not repeat their descriptions: the reading flow (search, get items, outline, section, cite with the page link), that filters take collection keys, that writes happen only when asked, every retrieval profile as `name: description` with the default marked and, for a profile that cannot run, why; without semantic search, why it cannot run.

#### Scenario: Initialize
- **WHEN** a client initializes the server
- **THEN** the result has non-empty instructions mentioning `zotero_semantic_search`, `zotero_read_document` and each configured profile
- **AND** the capabilities include resources

#### Scenario: A profile's key is missing
- **WHEN** the server starts without the API key variable of a profile's reranker
- **THEN** that profile's line in the instructions names the variable

### Requirement: Content resources SHALL be served from the cache only
`laboro://items/{item_key}/abstract` and the attachment resources `document`, `sections`, `sections/{section}`, `pages/{page}` and `images/{image_name}` SHALL never trigger extraction; the attachment resolves through its Zotero `md5` and the configured MinerU options to the cached result ZIP. `fulltext` SHALL return Zotero's full text. A resource that does not exist SHALL be an invalid-params error (-32602).

#### Scenario: Cache miss
- **WHEN** the attachment has no valid cache entry
- **THEN** the read fails with an invalid-params error suggesting `laboro index sync --item <key>`

#### Scenario: Document and abstract
- **WHEN** `document` is read for a cached attachment
- **THEN** the cached `markdown.md` is returned as `text/markdown` with its image links rewritten to resource URIs
- **AND** `abstract` returns `abstractNote` as `text/plain`, or not found when it is empty

### Requirement: Search hits SHALL link their resources
Each chunk hit with an attachment key SHALL include `resources` (its image URIs, and with `detail = "full"` its page URIs) and `section`, the URI of the section that holds the chunk when the extraction is cached. Each document hit SHALL include `attachments`: its PDF attachments with key and outline URI. Content and documentation resources SHALL use the `laboro://` scheme.

#### Scenario: Hit links
- **WHEN** a full-detail hit has attachment `ATT1`, pages 3 and 4, image `images/a.png` and heading path `["2 Methods", "2.1 Data"]`
- **THEN** `resources` lists `laboro://attachments/ATT1/pages/3`, `.../pages/4` and `laboro://attachments/ATT1/images/a.png`
- **AND** `section` is `laboro://attachments/ATT1/sections/2.1` when those headings are the first section and its first subsection

#### Scenario: Concise hit links
- **WHEN** the same hit is returned with the default detail
- **THEN** `resources` lists only `laboro://attachments/ATT1/images/a.png`

#### Scenario: Old scheme
- **WHEN** a client reads `zotero://attachments/ATT1/pages/3`
- **THEN** the server answers that the resource does not exist
