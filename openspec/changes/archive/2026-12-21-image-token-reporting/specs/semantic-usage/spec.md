## ADDED Requirements

### Requirement: Status SHALL report the tokens a vector's provider reported
`index status` SHALL count an image vector's image tokens as its tokens and label them as image tokens. A vector whose points record a cost but no tokens SHALL show that tokens were not reported, and its estimate SHALL scale the recorded cost without a token figure. An embedding response reporting 0 tokens SHALL count as reporting none.

#### Scenario: Image vector
- **WHEN** an image vector's points record 7,000 image tokens over 100 pages
- **THEN** status reports 7,000 image tokens and 70 image tokens per page, not 0 tokens

#### Scenario: Cost only
- **WHEN** a provider reports `usage.cost` but no tokens for a vector
- **THEN** status shows its cost with "tokens not reported" and estimates the rest by cost
