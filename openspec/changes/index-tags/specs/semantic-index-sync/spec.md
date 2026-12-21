## ADDED Requirements

### Requirement: Excluded items and attachments SHALL stay out of the index
An item or attachment carrying the exclusion tag SHALL not be indexed: an excluded item has no chunk or document points, an excluded attachment no chunk points. Every sync SHALL remove the points of excluded items and attachments in its listing, planned as `delete … excluded`, without the absence guard, and `index status` SHALL count them.

#### Scenario: Excluding an indexed paper
- **WHEN** an indexed item is given the `laboro-exclude` tag and `index sync --collection C` runs over its collection
- **THEN** its chunk and document points are removed and the output lists them as excluded

#### Scenario: Excluding one attachment
- **WHEN** one of an item's two PDFs carries the tag
- **THEN** only the other PDF is indexed

### Requirement: Items SHALL be tagged with their state per index
With `[tags].states = true`, `index sync` (not as a dry run) SHALL tag each item of its listing with `<state>:<index>` per index it covers: the least finished state of the item's targets there (failed, not indexed, reindex, stale metadata, indexed). `index status --tag` SHALL write the states it plans. Excluded items SHALL lose their state tags.

#### Scenario: After a sync
- **WHEN** a sync indexes an item's PDF in `main` and fails in `hier`
- **THEN** the item carries `laboro-indexed:main` and `laboro-failed:hier`, and its other tags are unchanged

#### Scenario: Status after a configuration change
- **WHEN** a vector of `main` changed and `index status --tag` runs
- **THEN** the indexed items carry `laboro-reindex:main` instead of `laboro-indexed:main`

### Requirement: State tags SHALL be written only when they change
An item SHALL be written only when its set of laboro state tags changes, keeping its other tags and their types. A failed write SHALL be a warning.

#### Scenario: Conflict
- **WHEN** an item was edited in Zotero after the listing read it
- **THEN** its tag write is skipped with a warning and the run continues

#### Scenario: Nothing changed
- **WHEN** a second sync finds every item in the state its tags name
- **THEN** no item is written
