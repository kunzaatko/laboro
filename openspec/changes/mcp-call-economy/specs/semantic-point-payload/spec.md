## MODIFIED Requirements

### Requirement: Parent fields SHALL come from a constant allowlist
The parent projection SHALL copy native Zotero field names from item `data` JSON through a constant allowlist in code (`key`, `version`, `itemType`, `title`, `abstractNote`, `date`, `publicationTitle`, a preprint's `repository` and `archiveID`, `DOI`, `citationKey`, `url`, `extra` and the other curated bibliographic fields) and add the derived fields `year`, `creators`, `tags` and `collections`. Empty values SHALL be omitted. There SHALL be no catalog snapshot, overlay or generated projection code.

#### Scenario: Derived fields
- **WHEN** a parent item is projected
- **THEN** `year` is an integer parsed from `date` when present
- **AND** `creators` is an array of display strings `"Last, First"` or the single `name`
- **AND** `tags` is an array of tag strings and `collections` an array of collection keys

#### Scenario: Unknown field in Zotero response
- **WHEN** Zotero returns a field not in the allowlist
- **THEN** it is not copied into the payload

#### Scenario: Year derivation
- **WHEN** `date` is `"March 2019"`
- **THEN** `year` is `2019`

#### Scenario: Preprint venue
- **WHEN** a `preprint` item has `repository` `arXiv` and `archiveID` `arXiv:2212.07350`
- **THEN** both are in `zotero.parent_item`

#### Scenario: State tags
- **WHEN** an item carries `laboro-indexed:main` and `transformers`
- **THEN** its payload `tags` is `["transformers"]`
