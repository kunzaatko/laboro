## MODIFIED Requirements

### Requirement: Enrichment SHALL fill empty fields only
Enrichment SHALL fill only fields that the item's type has and that are empty; a translated field the type lacks SHALL fill the item's field with the same Zotero base field, if any. It SHALL NOT change the item type, `extra`, `accessDate`, `libraryCatalog`, tags, notes, relations or collections, and SHALL fill creators only when the item has none. Non-empty values that differ from the translation (ignoring case, whitespace and ISBN formatting) SHALL be reported as conflicts and left unchanged.

#### Scenario: Missing abstract and pages
- **WHEN** a `journalArticle` with a DOI has no abstract and no pages and the translation has both
- **THEN** the plan fills `abstractNote` and `pages` and reports no conflict

#### Scenario: A different date
- **WHEN** the item's `date` is `2017` and the translation's is `2023-08-02`
- **THEN** `date` is reported as a conflict and keeps `2017`

#### Scenario: The translation has another item type
- **WHEN** the item is a `journalArticle` and its identifier translates to a `preprint`
- **THEN** the item stays a `journalArticle`, only fields valid for it are filled, and the type difference is a warning

#### Scenario: A field of another type with the same base field
- **WHEN** the item is a `journalArticle` without a `publicationTitle` and its DOI translates to a `conferencePaper` with a `proceedingsTitle`
- **THEN** the plan fills `publicationTitle` with the proceedings title
