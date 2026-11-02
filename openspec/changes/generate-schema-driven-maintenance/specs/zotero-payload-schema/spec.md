# Spec Delta

## Purpose

Keep curated Zotero payloads complete and maintainable using a reviewed offline API catalog and an explicit application-owned field contract, without widening the model-facing payload.

## ADDED Requirements

### Requirement: The project SHALL retain an official API catalog snapshot
The repository SHALL contain the JSON catalog served by `https://api.zotero.org/schema` and provenance identifying its exact source URL, body schema version, and response ETag or explicit unavailable-ETag state. Normal builds SHALL consume only checked-in inputs and SHALL NOT refresh or download the catalog.

#### Scenario: An offline build generates Zotero projections
- **WHEN** dependencies are already available and network access is disabled
- **THEN** generation succeeds from the committed snapshot, overlay, and OpenAPI input without contacting Zotero or GitHub

### Requirement: Catalog refresh SHALL be explicit and reviewable
A developer recipe SHALL fetch the API-served catalog, validate its native structure and provenance, and publish the snapshot/provenance pair only after both are valid. A conditional 304 SHALL preserve existing files. HTTP errors, malformed responses, incompatible structures, or interrupted publication SHALL fail without leaving a silently usable mismatched pair. Refresh SHALL NOT modify the payload allowlist.

#### Scenario: Catalog content changes
- **WHEN** an explicit refresh receives a valid changed catalog and ETag
- **THEN** the checked-in candidate records the matching body version and ETag and remains available for human diff review before commit

#### Scenario: Refresh fails or has no changes
- **WHEN** the server returns an error, invalid JSON, or 304
- **THEN** errors preserve the last valid pair, and 304 causes no content churn

### Requirement: Developer scripts SHALL be native executable uv entry points
The refresh and its test script SHALL be executable with shebang `#!/usr/bin/env -S uv run --script` and PEP 723 metadata specifying `requires-python = ">=3.11"` and `dependencies = []`. The just recipe, documentation and canonical test invocation SHALL use these entry points without a manually selected Python interpreter. No HTTP client dependency SHALL be added for this standard-library workflow.

#### Scenario: Developer script entry points are invoked
- **WHEN** a developer runs `./scripts/refresh_zotero_schema.py` or `./scripts/tests/test_refresh_zotero_schema.py`
- **THEN** uv uses the embedded script metadata; refresh preserves its existing options and test execution uses only local mocked transport

### Requirement: Developer script tooling SHALL NOT enter Rust builds
Python and uv SHALL remain developer-script prerequisites only. Rust builds SHALL continue consuming committed schema/provenance inputs offline without invoking or requiring either tool. Script-entry-point changes SHALL NOT weaken catalog validation, publication behavior or the curated field boundary.

#### Scenario: Rust generation runs without script tooling
- **WHEN** Rust builds consume committed inputs in an environment without Python or uv
- **THEN** schema generation remains independent of the developer scripts and performs no script invocation or schema fetch

### Requirement: Catalog and provenance versions SHALL be positive u64 integers
The native catalog `version` and provenance `schema_version` SHALL be equal JSON integers in the inclusive range 1 through 18446744073709551615. Refresh SHALL reject invalid or out-of-range versions before publication, consistent with Rust `as_u64` validation of committed inputs. Booleans, strings, fractional or floating-point representations, zero and negative values SHALL NOT satisfy this contract.

#### Scenario: Version bounds are validated before publication
- **WHEN** either version is zero, negative, a boolean/string/floating-point value, or greater than u64::MAX, or the two valid integers differ
- **THEN** validation fails without publishing the candidate pair; equal versions at 1 and u64::MAX are accepted

### Requirement: Provenance ETags SHALL be valid entity-tags or unavailable
The provenance ETag SHALL be a valid strong quoted HTTP entity-tag, a valid weak entity-tag prefixed exactly `W/`, or JSON null for unavailable. Refresh and offline validation SHALL reject malformed, unquoted or control-character-containing tokens rather than persist or reuse them as conditional request values.

#### Scenario: ETag syntax is checked
- **WHEN** candidates contain `"\"tag\""`, `"W/\"tag\""`, null, an unquoted token, malformed quotation, or a token containing a control character
- **THEN** only the valid strong/weak quoted tags and null are accepted; invalid candidates fail before publication

### Requirement: Successful refresh SHALL compare exact body bytes and provenance
For HTTP 200, no-churn SHALL require both byte-identical body content and unchanged complete validated provenance. Identical body bytes with a changed valid ETag SHALL preserve the body file and update provenance. Changed body bytes SHALL be published exactly as fetched with matching digest/provenance, even when parsed JSON is semantically equal. Semantic JSON equality alone SHALL NOT suppress publication.

#### Scenario: The complete pair is unchanged
- **WHEN** HTTP 200 supplies the existing exact body bytes and all candidate provenance values match the stored validated provenance
- **THEN** neither file is rewritten

#### Scenario: Identical body has a new ETag
- **WHEN** HTTP 200 supplies byte-identical body content with a different valid ETag
- **THEN** the body file is not rewritten and provenance records the new ETag with the matching unchanged body digest

#### Scenario: Formatting changes without a semantic catalog change
- **WHEN** HTTP 200 supplies different body bytes that parse to the same catalog JSON
- **THEN** those fetched bytes replace the snapshot and provenance records their exact digest and matching response metadata

### Requirement: Native catalog normalization SHALL preserve source names
The catalog SHALL be treated as Zotero's native item-type/field catalog, not as JSON Schema. Normalization SHALL retain actual item-type field names and base-field relationships. It SHALL NOT rename source fields to base-field aliases, infer payload authorization from catalog membership, or use GitHub master as an implicit replacement source.

#### Scenario: A field has a base-field alias
- **WHEN** the catalog associates one actual field with a differently named base field
- **THEN** normalization retains that relationship for validation but emits neither a renamed nor an extra payload field solely because of the alias

### Requirement: A curated overlay SHALL bound generated payload fields
An explicit overlay SHALL select exactly the approved parent/attachment payload field tables from `zotero-indexing-source-contract` and supply JSON shapes, envelope sources, attachment-only fields, and omission rules missing from the catalog. Unknown catalog fields SHALL remain excluded. Missing approved catalog fields or incompatible overlay/source definitions SHALL fail generation contextually rather than silently disappear.

#### Scenario: A refreshed catalog adds citationKey
- **WHEN** the catalog contains a new or previously unselected field
- **THEN** that field does not appear in either curated payload root without a separately approved contract change

#### Scenario: An overlay references a removed bibliographic field
- **WHEN** a selected catalog-backed field is absent from the pinned catalog
- **THEN** generation fails naming the field unless the reviewed overlay explicitly establishes it as an independently sourced protocol field

### Requirement: Generated projections SHALL remove repeated field mapping
The approved registry SHALL generate concrete curated field records, typed source projections, and per-root serialization metadata or code. The semantic payload provider SHALL consume only curated domain records and retain ownership of payload parts and index declarations. SDK types SHALL remain inside Zotero; a global full-payload type and runtime schema interpreter SHALL NOT be introduced.

#### Scenario: A parent bibliographic field is projected
- **WHEN** an approved field is represented in the registry
- **THEN** its DTO member, source-to-domain mapping, source spelling, and payload serialization derive from that entry rather than separate handwritten field lists

### Requirement: Approved parent fields SHALL survive source decoding
Local and authenticated Web item reads SHALL preserve every approved supplied parent field through typed decoding, source curation, and payload serialization. Direct resolution, search candidates, and batched changed-item reads SHALL use the same field projection. Missing optional source values SHALL remain absent; code-generation completeness SHALL NOT be satisfied by DTO defaults alone.

#### Scenario: A bibliographic read includes previously dropped fields
- **WHEN** a source item supplies `abstractNote`, `publicationTitle`, `date`, `DOI`, `ISBN`, and `extra`
- **THEN** those values reach the curated parent payload unchanged in source spelling and JSON type

#### Scenario: A date is available during title disambiguation
- **WHEN** two matching candidates include an approved source `date`
- **THEN** the existing date/year disambiguator uses that source value rather than a permanently empty placeholder

#### Scenario: A changed parent is fetched in a batch
- **WHEN** a batched changed-item response supplies approved bibliographic fields
- **THEN** its curated metadata retains them just as direct resolution does, and all current memberships are resolved to names/full paths before the changed-parent payload is returned

### Requirement: Batched changed-parent payloads SHALL enrich complete memberships
Batched changed-parent reads SHALL resolve every current membership and its full ancestor chain to readable names and root-to-leaf paths, including memberships outside the selector subtree, just as direct resolution does. A batch SHALL NOT return default-empty membership when source keys are present merely because enrichment was skipped, or substitute raw keys or partial paths.

#### Scenario: A batched parent belongs to an unrelated subtree
- **WHEN** direct and batched reads fetch a parent whose memberships include a multi-level collection outside the selecting subtree
- **THEN** both payloads include the same complete readable membership set, including that collection's name and full ancestor path, in the specified stable order

### Requirement: Approved attachment fields SHALL reach the resolved target
Resolved attachment targets SHALL carry curated values for the complete approved attachment payload table, including title, charset, dates, tags, relations, and self/alternate links when supplied. Existing parent verification, media selection, file freshness, byte-source, and observation contracts SHALL remain intact. Missing fields SHALL NOT be invented from filenames, paths, or routing metadata.

#### Scenario: An attachment includes rich metadata
- **WHEN** a compatible attachment response supplies title, charset, dates, tags, relations, and supported links
- **THEN** direct and changed-item projections preserve them and attachment payload serialization emits them under their approved source names

#### Scenario: An attachment lacks optional metadata
- **WHEN** an attachment has no charset or title
- **THEN** those keys are omitted rather than inferred from its MIME type or filename

### Requirement: Envelope and aggregate fields SHALL retain existing semantics
Envelope identity/version and self/alternate links SHALL use their designated protocol sources. Creators SHALL preserve source ordinal; tags SHALL order by `(tag,type)`; collection membership SHALL order by `(path,name)` and remain complete; relations SHALL use sorted distinct string arrays by predicate/value. Transport, freshness, and internal collection keys SHALL NOT leak into payloads.

#### Scenario: Envelope and item data both contain identity values
- **WHEN** a source item has envelope identity/version and optional duplicate data fields
- **THEN** the resolved identity and payload use the validated envelope values consistently, rejecting contradictions rather than emitting conflicting keys or fabricating zero versions

#### Scenario: Relations have one or several targets
- **WHEN** supported source relations contain a string or an array of strings for a predicate
- **THEN** the curated payload contains the sorted distinct non-empty target array without dropping extra targets or changing the approved JSON shape

#### Scenario: Only the selector's collection is traversed initially
- **WHEN** a parent also belongs to collections outside the selecting subtree
- **THEN** payload construction still resolves and includes the complete current readable membership

### Requirement: Generated serialization SHALL preserve omission and version contracts
Serialization SHALL omit absent/null values, empty strings, empty arrays, and empty objects. It SHALL preserve required nested-record shapes by omitting invalid optional records rather than failing the item or retaining optional members alone. Allowed false/zero values SHALL survive only in valid records. Source strings SHALL not be normalized for selector comparison. Filling approved fields SHALL preserve Zotero payload version 1 and existing index declarations.

#### Scenario: Optional metadata has empty values
- **WHEN** approved values are null, empty strings, empty arrays, or objects emptied by omission
- **THEN** those keys are absent, while tag `type: 0` and source object `version: 0` remain numeric zero; the payload-part schema version remains positive

#### Scenario: A source includes operational and unapproved fields
- **WHEN** the source includes `md5`, `mtime`, byte length, unknown data fields, or navigation links other than self/alternate
- **THEN** those fields remain outside the curated payload even though the SDK may preserve them internally

### Requirement: Tag omission SHALL retain the required tag string
A serialized tag record SHALL contain nonempty `tag`; integer `type` SHALL remain optional. An empty or missing required tag SHALL omit the entire optional record, even when type is zero. Valid sibling records SHALL remain, and an all-invalid tag list SHALL be omitted without failing the item.

#### Scenario: Empty tag text accompanies a zero type
- **WHEN** tags are `[{"tag":"","type":0},{"tag":"kept","type":0}]`
- **THEN** serialized tags are exactly `[{"tag":"kept","type":0}]`, never `[{"type":0},{"tag":"kept","type":0}]`, and the item remains usable

### Requirement: Creator omission SHALL retain a valid name form
A serialized creator SHALL have nonempty `creatorType` and either nonempty `name` or at least one nonempty `firstName`/`lastName`. Optional name parts SHALL NOT be made universally required or fabricated. Invalid optional creator records SHALL be omitted without failing the item. Valid creators SHALL retain source order and supplied nonempty members without additional name-form exclusivity rules.

#### Scenario: Creator type or all name members are empty
- **WHEN** creators include `{"creatorType":"","name":"Organization"}` and `{"creatorType":"author","name":"","firstName":"","lastName":""}`
- **THEN** both records are omitted rather than leaving a name without creatorType or creatorType without a name

#### Scenario: An approved optional name form is present
- **WHEN** creators with `creatorType:"author"` supply respectively `name:"Organization"`, `firstName:"Ada"` or `lastName:"Lovelace"`, with their other name members empty or absent
- **THEN** all three records remain valid in source order without synthesized missing name parts

### Requirement: Link omission SHALL retain the required href
Each self/alternate link SHALL contain nonempty `href`; nonempty `type` SHALL remain optional. Missing or empty href SHALL omit that whole optional link even when type is nonempty. Valid sibling links SHALL remain; if neither link survives, the links object SHALL be omitted without failing the item.

#### Scenario: A link has a media type but no href
- **WHEN** links are `{"self":{"href":"","type":"text/html"},"alternate":{"href":"https://example.org/item","type":"text/html"}}`
- **THEN** only the unchanged alternate link remains; no self link containing only type is emitted

### Requirement: Membership omission SHALL preserve complete readable records
Each serialized membership SHALL have nonempty name and full root-to-leaf path from completed ancestor resolution. Missing/empty members or incomplete ancestor paths SHALL omit that optional record, not produce partial metadata or fail an otherwise valid item. Valid siblings SHALL remain. Actual source/transport failures SHALL retain existing error/retry classification rather than masquerade as successful empty membership.

#### Scenario: One membership member is empty
- **WHEN** memberships are `[{"name":"","path":"Root / Leaf"},{"name":"Leaf","path":""},{"name":"Leaf","path":"Root / Leaf"}]` and the final record has complete ancestor resolution
- **THEN** only `[{"name":"Leaf","path":"Root / Leaf"}]` is serialized, without inventing missing members or failing the item

#### Scenario: An ancestor chain is incomplete
- **WHEN** an optional membership record contains a nonempty leaf name but only a partial ancestor path
- **THEN** that record is omitted while valid complete memberships remain, and the partial path is not represented as full membership
