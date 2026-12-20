## ADDED Requirements

### Requirement: Filter field paths SHALL be indexed
Every payload path of a filter field SHALL have a payload index of its field's type in the constant index list: besides the existing indexes, integer on `chunk.pages` and `element.page`, datetime on `zotero.parent_item.dateAdded`, and full-text on `zotero.parent_item.title`, `.publicationTitle`, `.proceedingsTitle`, `.bookTitle`, `chunk.heading_path` and `element.heading_path`. Missing indexes SHALL be created on existing collections without re-embedding.

#### Scenario: Existing collection
- **WHEN** `index sync` runs against a collection created before these indexes
- **THEN** the missing indexes are created and no attachment is re-embedded
