## MODIFIED Requirements

### Requirement: Enrichment SHALL be configured per target
`[enrichment.TARGET]`, `TARGET` from `context`, `equations`, `figures` and `tables`, SHALL enable that target with `model` (required, a `[models.NAME]`) and `window_chars` (the text given to the model; default 6,000 for `context`, 1,500 for the element targets) and, for `context` only, `region_chars` (default 3,200). Without any target table, enrichment SHALL be disabled. Keys directly under `[enrichment]` SHALL fail loading.

#### Scenario: Undefined model
- **WHEN** `[enrichment.equations]` names `model = "missing"`
- **THEN** loading fails, naming `enrichment.equations.model` and the model

#### Scenario: Former flat keys
- **WHEN** `[enrichment]` sets `model = "gemma4:e2b"`
- **THEN** loading fails, naming the unknown key

#### Scenario: Region size on an element target
- **WHEN** `[enrichment.figures]` sets `region_chars = 2000`
- **THEN** loading fails, naming the unknown key
