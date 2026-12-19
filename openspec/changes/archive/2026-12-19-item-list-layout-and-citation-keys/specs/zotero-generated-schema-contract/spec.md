## ADDED Requirements

### Requirement: The read item schema SHALL name every Zotero field
The OpenAPI schema of item data returned by reads SHALL name every field in Zotero's item field list as an optional property, and SHALL keep accepting fields it does not name.

#### Scenario: Citation key
- **WHEN** Zotero returns an item whose `citationKey` is set
- **THEN** the generated read type exposes it as a typed field
