## ADDED Requirements

### Requirement: Identifiers SHALL be recognised before any lookup
The system SHALL accept DOIs (bare, `doi:`-prefixed, or as doi.org URLs), ISBN-10 and ISBN-13 with a valid checksum, PMIDs (`PMID:`-prefixed or 1–8 bare digits) and arXiv IDs (new and old styles, `arXiv:`-prefixed, or arxiv.org URLs), normalise them, and send each to the translation server in its own request. Unrecognised input SHALL be reported as invalid without a request.

#### Scenario: A DOI URL
- **WHEN** a caller looks up `https://doi.org/10.2307/4486062`
- **THEN** the server is asked for the DOI `10.2307/4486062` and the result names that DOI

#### Scenario: Unrecognised text
- **WHEN** a caller looks up `nonsense-identifier`
- **THEN** its result has status `invalid` and no request is sent

### Requirement: Lookups SHALL return library-ready item data
A lookup SHALL return the translated items with the server's `key` and `version` removed and only the fields that the Zotero schema lists for each item type; dropped fields SHALL be reported as warnings. Child notes SHALL be returned but not created. An identifier the server cannot translate SHALL have status `not_found`.

#### Scenario: An arXiv ID
- **WHEN** a caller looks up `arXiv:1706.03762`
- **THEN** the result holds a `preprint` item and its comment note, and nothing is written

### Requirement: Adding by identifier SHALL be explicit and avoid duplicates
`zotero_lookup_identifier` SHALL create items only with `add: true`, and `laboro item add` only with `--apply`. Before creating, the system SHALL search the library for an item with the same DOI, ISBN, arXiv ID or PMID (in its identifier fields, `extra` lines or URL); a match SHALL return the existing key with status `duplicate` and create nothing unless `allow_duplicate` is set. Created items SHALL go through the web API and MAY be placed in given collections with given tags.

#### Scenario: The paper is already in the library
- **WHEN** a caller adds a DOI that an existing item carries in its `DOI` field
- **THEN** the result has status `duplicate` with that item's key, and no item is created

#### Scenario: A new paper into a collection
- **WHEN** a caller adds an unknown DOI with `add: true` and `collections: ["ABCD1234"]`
- **THEN** one item is created in that collection and its key is returned with status `added`

### Requirement: Enrichment SHALL derive an identifier for each item
For each selected library item, the system SHALL use the identifier the caller gives or else the first of: `DOI`, an `extra` `DOI:` line, `ISBN`, the arXiv ID (`archiveID`, `extra`, arxiv.org URL), an `extra` `PMID:` line, a doi.org URL. Items without one SHALL be skipped with a reason.

#### Scenario: An item without identifiers
- **WHEN** a selected item has no DOI, ISBN, arXiv ID, PMID or doi.org URL
- **THEN** its result has status `skipped` with the reason `no identifier`

### Requirement: Enrichment SHALL fill empty fields only
Enrichment SHALL fill only fields that the item's type has and that are empty. It SHALL NOT change the item type, `extra`, `accessDate`, `libraryCatalog`, tags, notes, relations or collections, and SHALL fill creators only when the item has none. Non-empty values that differ from the translation (ignoring case, whitespace and ISBN formatting) SHALL be reported as conflicts and left unchanged.

#### Scenario: Missing abstract and pages
- **WHEN** a `journalArticle` with a DOI has no abstract and no pages and the translation has both
- **THEN** the plan fills `abstractNote` and `pages` and reports no conflict

#### Scenario: A different date
- **WHEN** the item's `date` is `2017` and the translation's is `2023-08-02`
- **THEN** `date` is reported as a conflict and keeps `2017`

#### Scenario: The translation has another item type
- **WHEN** the item is a `journalArticle` and its identifier translates to a `preprint`
- **THEN** the item stays a `journalArticle`, only fields valid for it are filled, and the type difference is a warning

### Requirement: Enrichment SHALL preview by default and write safely
`zotero_enrich_items` SHALL write only with `apply: true`, and `laboro item enrich` only with `--apply`; otherwise they SHALL report the planned fills and conflicts. Writes SHALL patch only the filled fields with the item's version as `If-Unmodified-Since-Version`; a version conflict SHALL be reported per item and not retried with force.

#### Scenario: The item changed since it was read
- **WHEN** an applied enrichment's patch is answered with `412`
- **THEN** that item's result has status `conflict` and the other items are unaffected

### Requirement: The CLI SHALL offer the same operations
`laboro item add IDENTIFIER...` and `laboro item enrich` SHALL perform the lookups, additions and enrichment of the MCP tools. `item enrich` SHALL take identifiers or the selectors `--item`, `--collection` and `--all` (regular top-level items only). Both SHALL print one line per identifier or item and a summary, accept `--json`, and exit non-zero if any lookup or write failed.

#### Scenario: Enrich a collection
- **WHEN** a user runs `laboro item enrich --collection Thesis`
- **THEN** every regular item in the collection and its subcollections is planned and nothing is written
