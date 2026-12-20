## Context

Decided with the user on 2026-12-20: short field names, `filter` replaces the fixed inputs and `include_bibliography` stays, all five new fields, a facets template, and a precise recursive input schema.

## Decisions

### D1. Qdrant's structure, Laboro's field names

The `filter` object has Qdrant's shape so that a model can write it from what it knows of Qdrant: `must`, `should`, `must_not` (arrays of conditions) and `min_should` (`{conditions, min_count}`). A condition is a field condition `{key, match | range | is_empty}` or a nested filter.
- `match`: `{value}` (string, integer or boolean), `{any: [..]}`, `{except: [..]}`, `{text}` (full-text fields only).
- `range`: `gt`, `gte`, `lt`, `lte`: numbers for integer fields, RFC 3339 date-times or bare `YYYY-MM-DD` dates (midnight UTC, as Qdrant accepts) for datetime fields. Facets return at most 1,000 values and a `truncated` flag.
- `is_empty`: `{key}`.
- Not offered: geo, `has_id`, `values_count`, nested-array (`nested`) conditions and payload paths. Keys are the short names of D2; a payload path is an unknown field.

Limits: nesting depth 3 and 32 conditions in all. They keep a malformed or adversarial filter from becoming an expensive query.

### D2. One field table

A constant table lists each filter field with its type, its payload paths and the point levels that carry it:

| Field | Type | Payload paths | Levels |
|---|---|---|---|
| `item_key` | keyword | `zotero.parent_item.key` | all |
| `attachment_key` | keyword | `zotero.attachment.key` | chunk, element |
| `item_type` | keyword | `zotero.parent_item.itemType` | all |
| `tags` | keyword list | `zotero.parent_item.tags` | all |
| `collections` | keyword list | `zotero.parent_item.collections` | all |
| `creators` | full text | `zotero.parent_item.creators` | all |
| `year` | integer | `zotero.parent_item.year` | all |
| `date_added` | datetime | `zotero.parent_item.dateAdded` | all |
| `title` | full text | `zotero.parent_item.title` | all |
| `publication` | full text | `zotero.parent_item.publicationTitle`, `.proceedingsTitle`, `.bookTitle` | all |
| `section` | full text | `chunk.heading_path`, `element.heading_path` | chunk, element |
| `page` | integer | `chunk.pages`, `element.page` | chunk, element |

- **Several paths** expand to a nested `should` over the paths: the condition holds when any path matches. Under `must_not` this means no path matches, which is the intended reading. `is_empty` is the exception: a field is empty when it is empty on every path, so it expands to a nested `must` (decided while implementing: with `should`, `is_empty` on `page` or `section` would hold on every point, since a chunk never has `element.page` and an element never has `chunk.pages`). `match.except` keeps `should`: Qdrant's `except` does not match a point without the field (checked on Qdrant 1.20.3), so the absent path adds nothing.
- **Indexes:** every path in the table has a payload index of the field's type, declared in `PAYLOAD_INDEXES`; a test checks that each table path is indexed with the matching kind. `ensure_collection` creates missing indexes, so existing collections gain them at the next sync without re-embedding.
- **No new payload fields:** `dateAdded`, `title`, the publication fields, `heading_path` and pages are already in the payload. `PAYLOAD_VERSION` does not change.
- `level` and the `index.*` fields are not filterable: the profile chooses levels.

### D3. Validation and errors

The filter is walked as JSON, checked against the table and converted into `qdrant_client` conditions in one pass (`semantic::filter::check`), so structural mistakes (an unknown member, a misspelt `match` operator) get a position too; the `*Schema` types only describe the grammar to clients, and a test keeps their members equal to the walker's. Keyword values are sent as explicit keyword matches (`qdrant_client` turns a string with a space into a text match). Errors are tool errors with a path into the filter, e.g. `filter.must[1]: "year" is an integer field; use range or match.value`, `filter.should[0].key: unknown field "journal"; fields: …`. Qdrant never receives an unchecked filter. The bibliography exclusion is added as a separate `must_not` and is not part of the model's filter.

### D4. Input schema

The tool's input schema describes `filter` precisely, with recursive `$defs` for nested filters, so a model writes valid JSON. The snapshot of the tool surface pins it.

### D5. Documentation and facets

`laboro://docs/semantic/filtering` is generated from the table: the structure, the operators per field type, each field with its type, levels and where values come from (`zotero_list_tags`, `zotero_list_collections`, the item-types resource), six examples (a collection, after a year, a tag and not a tag, a creator, papers added since a date, Results sections), and the caveats:
- a collection does not include its subcollections; list the child keys with `match.any`;
- filters see the library as of the last `index sync`;
- `section` and `page` exist only on passages, so on a profile of paper points they match nothing;
- tags are case-sensitive.

`laboro://search/facets/{field}{?profile}` answers with Qdrant's facet API for keyword and integer fields of the profile's index (default profile when omitted): each value with its count. When the index holds document points, counts are taken over them and are paper counts; otherwise over chunks, and the response says so. Text and datetime fields are rejected with the list of facetable fields.

### D6. CLI

`laboro index search QUERY --filter JSON` accepts the same object, for testing filters and for evaluation runs.

## Risks

- **Breaking the MCP input:** clients that pass the old fixed inputs get an unknown-parameter error. The only client is the user's.
- **Recursive schemas:** some older MCP clients mishandle `$defs`; the user's clients handle them. A flat fallback is not built.

## Live check (2026-12-20)

`index sync` against `eval_hier` created the eleven new payload indexes and wrote nothing (`unchanged=8`, no model requests). The payload shapes are as the table assumes: `chunk.pages` an integer array, `element.page` an integer, `heading_path` a string array on chunks and elements, `dateAdded` an RFC 3339 string on every point. No eval collection carries tags, so the checks ran on `laboro_test_filters`, a copy of `eval_hier` synced from the caches (no requests) with tags set on five items in Qdrant: a collection key returned its items and another none; `year` 2020–2022 only 2020 and 2022 items; `must_not` tag `survey` dropped both items tagged `survey` and kept the one tagged `Survey`; `date_added >= 2025-10-20T14:28:18Z` only the three items added in that second; `section` text `results` only passages (and matched elements) under Results headings. Facets over `tags`, `year` and `item_type` counted chunks there, and papers on `eval_ladder`, which has document points.
