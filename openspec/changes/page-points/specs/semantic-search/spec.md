## ADDED Requirements

### Requirement: Page hits SHALL carry their page
Page hits SHALL include their attachment, page number, page link, page resource URI and the page Markdown as their text.

#### Scenario: Page hit
- **WHEN** a page profile returns page 7 of attachment `ATT12345`
- **THEN** the hit has `pages = [7]`, the page's Markdown, `laboro://attachments/ATT12345/pages/7` and `zotero://open-pdf/…?page=7`
