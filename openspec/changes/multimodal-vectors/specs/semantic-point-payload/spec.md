## ADDED Requirements

### Requirement: Element points SHALL describe one equation, figure or table
An index with an element-level vector SHALL hold one point per display equation, figure or table of each attachment, with `element` holding `kind`, `label`, `content` (LaTeX, caption or table text), `image` (the result-ZIP entry, when any), `page`, `bbox`, `chunk_ordinal` and `description` (when enriched), next to the `zotero.*`, `index` and `links` roots.

#### Scenario: Equation point
- **WHEN** chunk 4 holds display equation (3) on page 2
- **THEN** the index holds an equation point with label `(3)`, its LaTeX, page 2 and `chunk_ordinal = 4`

### Requirement: Page points SHALL describe one PDF page
An index with a page-level vector SHALL hold one point per PDF page with `page` holding `number` and `markdown` (the page as Markdown, as served by the page resource).

#### Scenario: Page text point
- **WHEN** an attachment has 12 pages and an index has a page-level text vector
- **THEN** the index holds 12 page points
