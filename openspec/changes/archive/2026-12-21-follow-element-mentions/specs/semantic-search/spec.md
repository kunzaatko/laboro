## MODIFIED Requirements

### Requirement: Filter fields SHALL come from one table
Keys SHALL be the field names of one table in code, each with a type (keyword, keyword list, integer, datetime, full text), payload paths and point levels: `item_key`, `attachment_key`, `item_type`, `tags`, `collections`, `creators`, `year`, `date_added`, `title`, `publication`, `section`, `page`. A field with several paths SHALL match when any path matches.

#### Scenario: Publication
- **WHEN** a filter matches `publication` with text `vision`
- **THEN** items whose `publicationTitle`, `proceedingsTitle`, `bookTitle` or `repository` contains the word match

#### Scenario: Payload path as key
- **WHEN** a filter uses the key `zotero.parent_item.year`
- **THEN** the tool returns an error listing the field names
