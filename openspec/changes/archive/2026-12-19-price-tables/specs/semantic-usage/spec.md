## MODIFIED Requirements

### Requirement: Costs SHALL be computed from configured prices at report time
A report SHALL price each recorded quantity with the endpoint's current `price` table when the endpoint still names the recorded model, use a provider-reported cost as is, and show the cost as unknown when a needed price is not configured. Costs SHALL be in US dollars, the unit every provider bills in.

#### Scenario: No price configured
- **WHEN** `[embeddings.qwen3]` has no `price`
- **THEN** reports show its tokens and an unknown cost
