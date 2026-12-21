# zotero-metadata-translation Specification

## Purpose

Define adding items by identifier and enriching existing items from the Zotero translation server: identifier recognition, previews by default, filling only empty fields, caching of translator answers, and attaching an open-access PDF.

## Requirements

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
`zotero_lookup_identifier` SHALL create items only with `add: true`, and `laboro item add` only with `--apply`. Before creating, the system SHALL search the library for an item with the same DOI, ISBN, arXiv ID or PMID (in its identifier fields, `extra` lines or URL); a match SHALL return the existing key with status `duplicate` and create nothing unless `allow_duplicate` is set. Items SHALL be created in batches of at most 50, optionally in given collections with given tags.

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

### Requirement: Enrichment SHALL preview by default and write safely
`zotero_enrich_items` SHALL write only with `apply: true`, and `laboro item enrich` only with `--apply`; otherwise they SHALL report the planned fills and conflicts. Writes SHALL patch only the filled fields with the item's version as `If-Unmodified-Since-Version`; a version conflict SHALL be reported per item and not retried with force.

#### Scenario: The item changed since it was read
- **WHEN** an applied enrichment's patch is answered with `412`
- **THEN** that item's result has status `conflict` and the other items are unaffected

### Requirement: The CLI SHALL offer the same operations
`laboro item add IDENTIFIER...` and `laboro item enrich` SHALL perform the lookups, additions and enrichment of the MCP tools. `item enrich` SHALL take identifiers or the selectors `--item`, `--collection` and `--all` (regular top-level items only). Both SHALL print one row per identifier or item with a change symbol, then for enrich one row per planned field and conflict, and a summary; accept `--json`, and exit non-zero if any lookup or write failed.

#### Scenario: Enrich a collection
- **WHEN** a user runs `laboro item enrich --collection Thesis`
- **THEN** every regular item in the collection and its subcollections is planned and nothing is written

#### Scenario: Planned fields
- **WHEN** a preview fills `abstractNote` and keeps a differing `date`
- **THEN** the item's rows include `+ abstractNote: …` and `~ date: keeps …`

### Requirement: Translator answers SHALL be cached
Every translation-server answer, a not-found answer included, and every open-access resolver answer SHALL be stored under `<cache_dir>/translator/`, keyed by the normalised identifier, and lookups SHALL use a cached answer instead of a request. The cache SHALL hold answers, not plans: duplicate checks and merges SHALL be recomputed on every run. Cache writes SHALL be atomic, an unreadable entry SHALL count as a miss, and `index status` SHALL report the cache.

#### Scenario: A preview followed by the write
- **WHEN** a caller previews an identifier and then adds it with `add: true`
- **THEN** the translation server is asked once

### Requirement: Cache entries SHALL last until a write uses them
An entry SHALL be removed after the write that used it succeeds and kept when the write fails, conflicts or does not happen. Entries SHALL expire 7 days after they were fetched, not-found answers one hour after. `refresh` (MCP) and `--refresh` (CLI) SHALL bypass and overwrite them.

#### Scenario: A successful add
- **WHEN** an item is created from a cached translation
- **THEN** its cache entry is gone

#### Scenario: A write that conflicts
- **WHEN** an applied enrichment is answered with `412`
- **THEN** the cache entry stays, so the retry does not ask the translation server again

#### Scenario: An old entry
- **WHEN** a cached answer is older than 7 days
- **THEN** the identifier is looked up again and the entry overwritten

### Requirement: Written items SHALL get an open-access PDF
When `item add` creates an item, and when `item enrich` writes for an item without a child PDF attachment, the system SHALL try to attach an open-access PDF. Candidates SHALL be the PDF URLs of Zotero's open-access resolver for the work's DOI and the arxiv.org PDF of its arXiv ID, tried published, accepted, then submitted version; the first download that starts with `%PDF-` (at most 200 MB) SHALL become an `imported_url` child attachment titled by its version.

#### Scenario: A publisher answers with a bot challenge
- **WHEN** the first candidate URL returns an HTML page and the second a PDF
- **THEN** the second is attached and the result names its version

#### Scenario: The item already has a PDF
- **WHEN** an enriched item has a child attachment with content type `application/pdf`
- **THEN** its result reports `pdf.status: present` and no PDF is looked up

### Requirement: PDF results SHALL be reported without affecting the item
Previews SHALL resolve PDF candidates without downloading. Each result SHALL report `pdf.status` as `present`, `would_attach`, `attached`, `none_found` or `failed`, and a PDF that cannot be attached SHALL NOT fail or undo the item's own write.

#### Scenario: Preview of an open-access paper
- **WHEN** a caller previews a DOI for which the resolver knows a published PDF
- **THEN** the result's `pdf` has status `would_attach` with the version and URL, and nothing is downloaded

#### Scenario: Every candidate fails
- **WHEN** no candidate URL serves a PDF while adding an item
- **THEN** the item is `added` and its `pdf.status` is `none_found`

### Requirement: Translation writes SHALL go to the local API first
The writes of the translation operations SHALL go through Zotero's local API when it is enabled, answers and supports writes, otherwise through the web API. The backend SHALL be chosen once per operation before its first write and SHALL NOT change afterwards. A denied or failed authorisation SHALL be an error of the operation, with nothing written. Item versions SHALL be read from the backend that is written.

#### Scenario: Zotero 10 is running
- **WHEN** an identifier is added while Zotero 10 runs with its local API and the user allows Laboro
- **THEN** the item is created through the local API and the result's `context.source` is `local-api`

#### Scenario: The user denies access
- **WHEN** the user answers Zotero's dialog with Deny
- **THEN** the operation fails with an error naming the denial and nothing is written through either API

#### Scenario: An older Zotero
- **WHEN** the local API runs without write support
- **THEN** the items are written through the web API and the result carries a warning saying why

### Requirement: Local API keys SHALL be requested on need and kept private
A local API key SHALL be requested through Zotero's authorisation dialog only when a write needs one. Persistent keys SHALL be stored per Zotero server ID in a private file (mode 0600) under the cache directory and never logged or printed; single-use keys SHALL NOT be stored. A 401 SHALL drop the stored key and ask once more.

#### Scenario: Always Allow
- **WHEN** the user answers the dialog with "Always Allow"
- **THEN** the key is stored for that server ID and the next operation writes without asking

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
