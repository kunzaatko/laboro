## ADDED Requirements

### Requirement: Hits SHALL carry Zotero desktop links
Each hit SHALL include `links` from the point payload: `item`, `pdf` and `pages`. The server instructions SHALL tell the model that these links open in Zotero desktop and are the way to cite a passage to the user, and that `laboro://` resources are read through MCP.

#### Scenario: Citing a passage
- **WHEN** a hit comes from page 4 of attachment `ATT12345`
- **THEN** its `links.pages` contains `zotero://open-pdf/library/items/ATT12345?page=4`
