## MODIFIED Requirements

### Requirement: Documents SHALL be parsed from structured_content.json
The provider SHALL deserialize `structured_content.json` using hand-written serde types with unknown fields ignored. `metadata.producer.name` SHALL equal `mineru`. Every block type SHALL be kept, so that the chunking policy decides what to drop. Unknown types SHALL be passed through for the chunker to treat as text. There SHALL be no example-derived schema generation for MinerU output.

#### Scenario: Accepted shape
- **WHEN** a document is parsed
- **THEN** the top level has `pages[]`, each with a 0-based `page_idx` and `blocks[]`
- **AND** each block has `type` and string `content`, and optionally `level`, a four-number `bbox` in [0,1], `image_source`, `continues_prev` (default false), and `captions[]` and `footnotes[]` of `{content, bbox?}`
- **AND** `metadata.producer.{name,version}` is read

#### Scenario: A block lacks bbox
- **WHEN** a block has no `bbox`
- **THEN** its location is unavailable and parsing succeeds

#### Scenario: A malformed bbox
- **WHEN** a `bbox` has other than four numbers
- **THEN** parsing fails for that document with an error naming the page index

#### Scenario: New block type appears
- **WHEN** a block has a type the provider does not know, such as `formula_group`
- **THEN** it is kept with its type and content
