## ADDED Requirements

### Requirement: Profiles SHALL rescore with multivectors
A profile MAY declare `rescore = { vector, candidates }` naming a multivector of its index; the prefetched candidates SHALL then be ordered by MaxSim against the query's multivector in the same query.

#### Scenario: ColBERT rescoring
- **WHEN** a hybrid profile rescores 100 candidates with a ColBERT vector
- **THEN** the hits are the top candidates by MaxSim, and multivectors are never searched without candidates

### Requirement: Element hits SHALL carry their element
Equation, figure and table hits SHALL include `element` (kind, label, content, description, page) and, for figures and tables with an image, the image resource URI and the page link.

#### Scenario: Figure hit
- **WHEN** a figure profile returns figure 5 of attachment `ATT12345`
- **THEN** the hit has its caption, `laboro://attachments/ATT12345/images/…` and `zotero://open-pdf/…?page=N`
