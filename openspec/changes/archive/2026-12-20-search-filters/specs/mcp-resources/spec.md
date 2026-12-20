## MODIFIED Requirements

### Requirement: Semantic documentation SHALL derive from code constants
`laboro://docs/semantic/point-schema` and `laboro://docs/semantic/filtering` SHALL be `text/markdown` documents generated from the payload index list, parent field allowlist, attachment field mapping and filter field table used by the code.

#### Scenario: Point schema
- **WHEN** `laboro://docs/semantic/point-schema` is read
- **THEN** it describes the roots `zotero.parent_item`, `zotero.attachment`, `chunk` and `index`, every field with type and meaning, which fields are indexed, and an example

#### Scenario: Filtering
- **WHEN** `laboro://docs/semantic/filtering` is read
- **THEN** it describes the filter structure, the conditions each field type accepts, every field with its type, levels and where its values come from, examples, the bibliography exclusion and the caveats: subcollections are not included, filters see the last sync, passage fields match nothing on paper points, tags are case-sensitive

## ADDED Requirements

### Requirement: Facets SHALL list indexed values
`laboro://search/facets/{field}{?profile}` SHALL return, for a keyword or integer filter field of the profile's index (the default profile when omitted), at most 1,000 values with their counts, most frequent first, and whether more exist: over document points when the index holds them, otherwise over chunks, saying which. Other fields SHALL be rejected with the list of facetable fields.

#### Scenario: Tags in the index
- **WHEN** `laboro://search/facets/tags` is read and the index holds document points
- **THEN** each tag of an indexed item is listed with the number of indexed items carrying it
