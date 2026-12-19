## ADDED Requirements

### Requirement: Element points SHALL describe one equation, figure or table
An index with an element-level vector SHALL hold one point per display equation, figure or table of each attachment that has text, next to the `zotero.*`, `index` and `links` roots.

#### Scenario: Equation point
- **WHEN** chunk 4 holds display equation (3) on page 2
- **THEN** the index holds an equation point with label `3`, its LaTeX, page 2 and `chunk_ordinal = 4`

#### Scenario: Captionless image
- **WHEN** a page holds an image block with no caption that no captioned figure follows
- **THEN** the index holds no figure point for it

### Requirement: The element root SHALL locate and describe its element
`element` SHALL hold `kind`, `label` (the number without parentheses), `content` (LaTeX, caption or table text), `image` (the result-ZIP entry of a figure or table, when any), `page`, `bbox`, `heading_path`, `ordinal`, `chunk_ordinal` (the first chunk that holds it) and `description` (when enriched).

#### Scenario: Figure with panels
- **WHEN** two captionless image panels precede the block captioned "Figure 5"
- **THEN** one figure point holds label `5`, the caption, the captioned block's image and the union of the three boxes

#### Scenario: Split table
- **WHEN** a long table is split across chunks 6 and 7
- **THEN** one table point holds it with `chunk_ordinal = 6`

### Requirement: Page points SHALL describe one PDF page
An index with a page-level vector SHALL hold one point per PDF page with text, with `page` holding `number` and `markdown` (the page as Markdown, exactly as served by the page resource).

#### Scenario: Page text point
- **WHEN** an attachment has 12 pages with text and an index has a page-level text vector
- **THEN** the index holds 12 page points
