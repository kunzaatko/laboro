## ADDED Requirements

### Requirement: Page points SHALL describe one PDF page
An index with a page-level vector SHALL hold one point per PDF page with text, with `page` holding `number` and `markdown` (the page as Markdown, exactly as served by the page resource).

#### Scenario: Page text point
- **WHEN** an attachment has 12 pages with text and an index has a page-level text vector
- **THEN** the index holds 12 page points
