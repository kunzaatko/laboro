## MODIFIED Requirements

### Requirement: Enrichment SHALL fill empty fields only
Enrichment SHALL fill only fields that the item's type has and that are empty; a translated field the type lacks SHALL fill the item's field with the same Zotero base field, if any. It SHALL NOT change the item type, `extra`, `accessDate`, `libraryCatalog`, tags, notes, relations or collections, and SHALL fill creators only when the item has none. Differing non-empty values (ignoring case, whitespace, ISBN format) SHALL be reported as conflicts and kept unless overwritten in a review.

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

## ADDED Requirements

### Requirement: Enrichment SHALL offer an interactive review
`laboro item enrich --apply --interactive` SHALL show each planned item with its fills, conflicts and PDF and ask before writing it: apply, skip, choose fields, apply all remaining, or stop. Each accepted item SHALL be written before the next is shown; skipped and remaining items after a stop SHALL be `declined`. `--interactive` SHALL require `--apply` and a terminal and SHALL be refused with `--json`.

#### Scenario: Skipping one item
- **WHEN** a review applies the first item and skips the second
- **THEN** the first is `filled`, the second `declined` and unchanged in Zotero

#### Scenario: Stopping
- **WHEN** a review applies one of five items and then stops
- **THEN** that item is written and the other four are `declined`

### Requirement: The review SHALL count its progress
Above each item, the review SHALL count the items applied, partly applied (some planned changes left out), declined and left, the shown one included.

#### Scenario: Counting the review
- **WHEN** of twelve items two were applied, one with its PDF unchecked, and one skipped
- **THEN** the fifth item shows `+2 applied  ~1 partial  -1 declined  8 left`

### Requirement: The review SHALL let fields be chosen
Choosing fields SHALL open a checkbox list of the item's fills (checked), conflicts with both values (unchecked) and PDF (checked). `j`/`k` or the arrows SHALL move, `g`/`G` go to the first or last line, space toggle, `a` toggle all, Enter confirm and Esc or `q` return. Only the checked lines SHALL be written; a checked conflict SHALL overwrite the item's value, which nothing else does.

#### Scenario: Overwriting a date
- **WHEN** a reviewer unchecks `abstractNote` and checks the `date` conflict
- **THEN** the patch writes `date` with the translated value and not `abstractNote`
