## MODIFIED Requirements

### Requirement: Hits SHALL be self-describing
Each hit SHALL contain `score` (from the profile's last stage, comparable only within one response), `level`, `item_key`, `title`, `creators`, `year` and `item_type`. Chunk hits SHALL add `attachment_key`, `heading_path`, `pages`, `text`, `references` (omitted when empty, and over MCP unless `detail = "full"`) and, over MCP, `section`; document hits SHALL add `abstract` and, over MCP, `attachments`. The other values come from the point payload without Zotero requests.

#### Scenario: Citing a hit
- **WHEN** a hit is returned
- **THEN** its `item_key` can be passed to `zotero_get_items` and its `pages` identify where the passage is

#### Scenario: Hit that cites an equation
- **WHEN** a hit's chunk refers to "Eq. (3)" defined on another page and the search asks for `detail = "full"`
- **THEN** the hit's `references` contains that equation's label, page and LaTeX

#### Scenario: Document hit
- **WHEN** a profile retrieves document points
- **THEN** each hit has `level = "document"`, the item fields and the abstract, and no pages or text
- **AND** over MCP it lists the item's PDF attachments with their outline URIs

## ADDED Requirements

### Requirement: Hit detail SHALL be selectable
`zotero_semantic_search` SHALL accept `detail`: `concise` (default) leaves out each hit's `references` and the page URIs of its `resources`; `full` returns them. `index search` SHALL be unaffected.

#### Scenario: Default detail
- **WHEN** a search runs without `detail`
- **THEN** no hit carries `references` or page URIs
