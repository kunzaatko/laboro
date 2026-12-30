## MODIFIED Requirements

### Requirement: Hits SHALL be self-describing
A search response SHALL list its hits in score order and, once per response, the metadata of their items in `items`, keyed by item key: `title`, `creators`, `year`, `item_type`, `DOI` and `citation_key`, each when present. Each hit SHALL contain `score` (from the profile's last stage, comparable only within one response), `level` and `item_key`. Chunk hits SHALL add `attachment_key`, `heading_path`, `pages`, `text`, `references` (omitted when empty, and over MCP unless `detail = "full"`) and, over MCP, `section`; document hits SHALL add `abstract` and, over MCP, `attachments`. The values come from the point payload without Zotero requests.

#### Scenario: Citing a hit
- **WHEN** a hit is returned
- **THEN** its `item_key` names an entry of `items` with the item's title, creators, year, DOI and citation key, and its `pages` identify where the passage is

#### Scenario: Several hits of one item
- **WHEN** three hits come from one item
- **THEN** the item's metadata appears once, in `items`

#### Scenario: Hit that cites an equation
- **WHEN** a hit's chunk refers to "Eq. (3)" defined on another page and the search asks for `detail = "full"`
- **THEN** the hit's `references` contains that equation's label, page and LaTeX

#### Scenario: Document hit
- **WHEN** a profile retrieves document points
- **THEN** each hit has `level = "document"` and the abstract, and no pages or text
- **AND** over MCP it lists the item's PDF attachments with their outline URIs

## ADDED Requirements

### Requirement: An unreachable Qdrant SHALL be reported as such
When Qdrant cannot be reached (a refused connection or gRPC `Unavailable`), `zotero_semantic_search` SHALL fail with an error that names Qdrant's URL, says the user has to start it and that the search can be retried then.

#### Scenario: Qdrant is down
- **WHEN** a search runs while nothing listens at Qdrant's URL
- **THEN** the tool error names that URL and says Qdrant is not reachable
