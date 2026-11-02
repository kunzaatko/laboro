# Spec Delta

## Purpose

Preserve typed MinerU source structure while deriving container access and source-native nested discriminator facts from the reviewed parsing schema.

## ADDED Requirements

### Requirement: MinerU projection SHALL share the parsing schema
MinerU container dispatch, bbox access, and nested discriminator access SHALL be generated from the same composed schema used for typed parsing. Supported variants SHALL NOT require a second handwritten exhaustive dispatch list. Unsupported schema-to-type correspondences SHALL fail generation with the relevant schema path rather than silently omit source facts.

#### Scenario: An existing variant gains a supported nested run field
- **WHEN** a reviewed schema adds a typed nested run field to an existing supported element
- **THEN** regenerated access visits that field without adding a handwritten traversal branch

#### Scenario: The composed schema contains an unsupported access shape
- **WHEN** generation cannot resolve a reference or map a schema member to its generated Rust representation
- **THEN** the build fails contextually instead of producing an incomplete accessor

### Requirement: Missing bbox SHALL remain unavailable location
The composed MinerU contract SHALL permit an omitted or null bbox while preserving the typed element/content union. A present non-null bbox SHALL remain an integer array. Missing location SHALL NOT become fabricated coordinates. Extracted-document page order and other available source facts SHALL survive missing bbox values.

#### Scenario: A renderer omits bbox
- **WHEN** an otherwise supported element has no bbox or has a null bbox
- **THEN** typed parsing succeeds, its chunk retains its page, node type, and text, and it contributes no bounding-box entry

#### Scenario: A real zero bbox is supplied
- **WHEN** the source explicitly supplies `[0,0,0,0]`
- **THEN** it remains a present bbox and is distinguishable from unavailable location

### Requirement: Optional bbox SHALL use the supported draft-06 schema shape
Each composed variant's bbox property SHALL be `{"type":["array","null"],"items":{"type":"integer"}}`, with bbox absent from its required list. The composition SHALL NOT use OpenAPI's nullable flag or add array-length constraints. The actual generated parsing types SHALL accept omitted, null and integer-array bbox values; schema inspection alone SHALL NOT establish compatibility.

#### Scenario: The composed schema and generated parser are verified together
- **WHEN** the actual pinned generator processes the composed draft-06 schema
- **THEN** tests assert the exact bbox schema and required-list change for every variant, compile the generated result and deserialize otherwise identical missing-bbox, null-bbox and integer-array elements through those generated types

### Requirement: Malformed present bbox SHALL fail document validation
Every supported document-construction, bundle-validation, and cache-rehydration path SHALL reject a present bbox with length other than four. Wrong coordinate types SHALL fail typed decoding. Existing four-coordinate conversion semantics SHALL remain unchanged. No malformed box SHALL trigger a panic or a fabricated zero box.

#### Scenario: A present bbox has the wrong length
- **WHEN** a bbox has zero, three, or five integer coordinates
- **THEN** document validation reports a structured bbox error, and cache validation does not accept that bundle as reusable

#### Scenario: A bbox has a non-integer coordinate
- **WHEN** a bbox contains a string or fractional coordinate
- **THEN** typed decoding fails without accepting it as missing location

#### Scenario: A valid-width bbox exceeds the existing coordinate range
- **WHEN** four integer coordinates require the existing BBox conversion behavior
- **THEN** conversion matches the pre-change BBox contract without introducing a separate conversion policy

### Requirement: Content types SHALL describe actual nested discriminators
Each node SHALL retain its outer `type` separately from all actual string-valued `type` discriminators in descendants of its content. Only values present in that node SHALL contribute. Source spelling SHALL remain unchanged. No rendering category, outer type, schema enum alternative, `sub_type`, or `table_type` SHALL be substituted for an actual nested `type` value.

#### Scenario: A paragraph mixes text and inline equations
- **WHEN** its runs contain `text`, `equation_inline`, and another `text`
- **THEN** its node type is `paragraph` and its distinct nested content types are `text` then `equation_inline`

#### Scenario: A table contains a caption and an HTML scalar
- **WHEN** its caption contains a `text` run and its `table_type` is `simple_table`
- **THEN** the nested type contribution is `text`, not `html`, `table`, or `simple_table`

#### Scenario: A node has no nested runs
- **WHEN** an equation node has only its scalar math content or all nested run arrays are empty
- **THEN** it contributes an empty content-type list, not a guessed `math`, `image`, `html`, or `text` label

### Requirement: Nested traversal SHALL be deterministic and complete
Traversal SHALL be depth-first pre-order within each node's content, visiting object properties in ascending UTF-8 name order and array entries in source order. Exact string values SHALL deduplicate in first-encounter order. Schema-unconstrained leaves SHALL be inspected only within those existing leaves for actual nested string `type` members; this SHALL NOT replace typed document parsing.

#### Scenario: Captions and footnotes contain different run types
- **WHEN** an image has `image_caption` text and `image_footnote` inline equation runs
- **THEN** both values are retained in the defined property/array traversal order

#### Scenario: An inferred leaf has no item schema
- **WHEN** an already-unconstrained table-footnote array contains objects with string-valued `type` members
- **THEN** those actual values are collected recursively without coercing non-string values or converting the complete typed element to raw JSON

### Requirement: Optional array access SHALL respect evidenced empty defaults
Typed visitors SHALL recognize pinned-generator optional non-nullable arrays represented as either Option or a Vec with evidenced field-level serde empty default. A defaulted Vec SHALL be accepted only when the actual generated field's serde-default evidence proves an empty representation. Nonempty defaults SHALL NOT be accepted as source facts. Nullable bbox SHALL retain its separate Option representation.

#### Scenario: An optional run array uses an empty defaulted Vec
- **WHEN** an optional non-nullable run array is emitted as a Vec and its actual generated field has serde-default evidence proving an empty default
- **THEN** typed access accepts that representation, an omitted array contributes no types, and supplied runs are visited normally without requiring an Option wrapper

#### Scenario: A representation lacks safe empty-default evidence
- **WHEN** a schema-optional array maps to a bare Vec without actual field serde-default evidence or with a nonempty default
- **THEN** generation fails contextually rather than treating missing input as invented runs or discriminator facts

### Requirement: Chunk content-type aggregation SHALL preserve its flat cardinality
`chunk.content_types` SHALL remain one flat array of source strings, aggregating node lists in contributing-node order with first-encounter exact deduplication across the chunk. It SHALL be omitted when empty. It SHALL NOT become an array of per-node arrays or require alignment with `node_types`. MinerU's changed content-type semantics SHALL use payload version 2.

#### Scenario: A chunk aggregates several nodes
- **WHEN** two nodes contribute `[text,equation_inline]` and `[text]`
- **THEN** `content_types` is `["text","equation_inline"]`, while existing per-node node-type and semantic-path behavior remains unchanged

#### Scenario: No node contributes a nested type
- **WHEN** every node's nested type list is empty
- **THEN** the chunk omits `content_types` rather than emitting null, an empty array, or a guessed category

### Requirement: Optional bbox aggregation SHALL preserve remaining source facts
Bounding-box entries SHALL be emitted only for nodes with valid present boxes, each paired with its own page. Pages SHALL retain distinct first-seen contributing-node order even for nodes without boxes. An empty bounding-box list SHALL be omitted. Location and nested-type projection changes SHALL NOT change text, ordinals, chunk boundaries, or point-identity inputs solely to encode these payload facts.

#### Scenario: Only one of two nodes has a bbox
- **WHEN** nodes on pages zero and one contribute to one chunk and only the second has a bbox
- **THEN** pages are `[0,1]`, the sole bounding-box entry names page one, and neither a placeholder bbox nor a positional association is invented
