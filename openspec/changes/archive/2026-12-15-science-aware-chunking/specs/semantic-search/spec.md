## MODIFIED Requirements

### Requirement: Hits SHALL be self-describing
Each hit SHALL contain:
- `score`;
- `item_key`, `title`, `creators`, `year` and `item_type`;
- `attachment_key`;
- `heading_path`;
- `pages`;
- `text`;
- `references`, the resolved cross-references of the chunk as `{kind, label, page, text}`, omitted when empty.

The values come from the point payload without further Zotero requests, so that callers can cite and then fetch full items with `zotero_get_items`.

#### Scenario: Citing a hit
- **WHEN** a hit is returned
- **THEN** its `item_key` can be passed to `zotero_get_items` and its `pages` identify where the passage is

#### Scenario: Hit that cites an equation
- **WHEN** a hit's chunk refers to "Eq. (3)" defined on another page
- **THEN** the hit's `references` contains that equation's label, page and LaTeX
