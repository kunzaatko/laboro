## ADDED Requirements

### Requirement: Element hits SHALL carry their element
Equation, figure and table hits SHALL include `element` (kind, label, content, description, page, chunk ordinal), their attachment, heading path and page link, and, for figures and tables with an image, the image resource URI.

#### Scenario: Figure hit
- **WHEN** a figure profile returns figure 5 of attachment `ATT12345`
- **THEN** the hit has its caption, `laboro://attachments/ATT12345/images/…` and `zotero://open-pdf/…?page=N`
