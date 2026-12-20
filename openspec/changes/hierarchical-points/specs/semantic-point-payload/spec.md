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
