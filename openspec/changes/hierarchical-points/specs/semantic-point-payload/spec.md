## ADDED Requirements

### Requirement: Element points SHALL describe one equation run, figure or table
An index with an element-level vector SHALL hold one point per display-equation run, figure or table of each attachment that has text, next to the `zotero.*`, `index` and `links` roots. A run is a sequence of display equations in one chunk with no other block between them. Elements in bibliography chunks SHALL get no point.

#### Scenario: Equation point
- **WHEN** chunk 4 holds display equations (3) and (4) on page 2 with nothing between them
- **THEN** the index holds one equation point with labels `3` and `4`, their LaTeX one per line, page 2 and the `index.chunk_id` of chunk 4

#### Scenario: Captionless image
- **WHEN** a page holds an image block with no caption that no captioned figure follows
- **THEN** the index holds no figure point for it

### Requirement: The element root SHALL locate and describe its element
`element` SHALL hold `kind`, `labels` (numbers without parentheses, empty when unnumbered), `content` (LaTeX, caption or table text), `image` (the result-ZIP entry of a figure or table, when any), `page`, `bbox`, `heading_path`, `ordinal` and `description` (when enriched).

#### Scenario: Figure with panels
- **WHEN** two captionless image panels precede the block captioned "Figure 5"
- **THEN** one figure point holds labels `5`, the caption, the captioned block's image and the union of the three boxes

#### Scenario: Split table
- **WHEN** a long table is split across chunks 6 and 7
- **THEN** one table point holds it, with the `index.chunk_id` of chunk 6

### Requirement: Attachment points SHALL carry their chunk's ID
`index.chunk_id` SHALL be a chunk point's own ID and, on an element point, the ID of the first chunk that holds the element; document points SHALL have none. It SHALL have a keyword payload index in the one declared list. A chunk whose elements are described SHALL hold their descriptions in `chunk.element_descriptions`.

#### Scenario: Grouping key
- **WHEN** an equation of chunk 4 is indexed
- **THEN** its `index.chunk_id` equals the point ID of chunk 4, computed without a lookup

## MODIFIED Requirements

### Requirement: Points SHALL record the usage that produced them
`index.usage` SHALL hold, per dense vector of the point, `{tokens?, image_tokens?, cost?}`, and for an enriched chunk `enrichment: {TARGET: {input_tokens, output_tokens, cached_input_tokens?, cache_write_tokens?, cost?}}`, per target that enriched the chunk or its elements. A request's tokens SHALL be split over its inputs by character length; `cost` SHALL appear only when reported. Cache hits SHALL record the cached usage. Unknown usage SHALL be absent, not zero.

#### Scenario: Batch attribution
- **WHEN** one embedding request for three texts of 100, 100 and 200 characters reports 40 tokens
- **THEN** the three points record 10, 10 and 20 tokens for that vector

#### Scenario: Cache hit
- **WHEN** a point's vector comes from the embedding cache
- **THEN** its `index.usage` records the tokens stored with the cache entry

#### Scenario: Element descriptions
- **WHEN** a chunk's context note and the description of its one figure were generated
- **THEN** its `index.usage.enrichment` holds a `context` and a `figures` entry
