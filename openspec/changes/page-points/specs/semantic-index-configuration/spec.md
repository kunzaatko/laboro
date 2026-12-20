## ADDED Requirements

### Requirement: Vectors SHALL support the page level
`[vectors.NAME].level` SHALL also accept `page`. A page vector SHALL compose from the page Markdown after its `context` lines (`title`, `abstract`), or from the rendered page once rendering exists; `parts` SHALL be rejected on the page level.

#### Scenario: Page text vector
- **WHEN** a vector has `level = "page"` and `context = ["title"]`
- **THEN** each page point stores the embedding of the item title, a blank line and the page Markdown
