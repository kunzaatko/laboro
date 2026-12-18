## ADDED Requirements

### Requirement: Whole-library selection SHALL use one listing walk
Target selection with `--all` (`index extract|sync|rebuild|status`, `item list`) SHALL take every parent and its child attachments from one walk of the library's item listing, without per-parent children listings.

#### Scenario: Whole library from the local API
- **WHEN** `index status --all` runs against the local API
- **THEN** Zotero receives one item-listing request for the library and no per-item item or children requests

### Requirement: Collection selection SHALL use collection listings
Target selection with `--collection` SHALL derive the subcollection tree from one collection listing and SHALL take members and their child attachments from each reached collection's item listing, without per-member reads.

#### Scenario: Collection with subcollections
- **WHEN** `--collection` selects a collection with two subcollections
- **THEN** Zotero receives one collection listing and one item listing per reached collection, and no per-item reads

### Requirement: Item keys SHALL be read in batches
Item keys, and the parents of attachment keys, SHALL be read with `itemKey` in batches of at most 50. Keys missing locally SHALL be read from the web API when it is configured. Per-parent children listings SHALL be used only for parents whose attachments no listing returned.

#### Scenario: Many item keys on the web API
- **WHEN** `item list --item` names 120 item keys and the web API serves the reads
- **THEN** the items are read in three `itemKey` requests

#### Scenario: A key missing locally
- **WHEN** one of several item keys is absent from the local library and the web API is configured
- **THEN** only that key is read from the web API, and a key absent from both is reported as not found

### Requirement: Batching SHALL NOT change selection
Batched reads SHALL select the same targets, apply the same validation (server identity, envelope, parent and pinned-attachment checks) and classify errors the same way as per-item reads.

#### Scenario: Same plan
- **WHEN** `index sync --all --dry-run` runs before and after batching on an unchanged library
- **THEN** both plans list the same attachments with the same statuses

### Requirement: Local listings SHALL be unpaged
Listings from the local API SHALL be requested without a page limit and SHALL continue from the returned count while `Total-Results` reports more objects. Listings from the web API SHALL use pages of 100.

#### Scenario: Large local library
- **WHEN** the local library holds 5,000 items and `index status --all` runs
- **THEN** the library is listed in one request
