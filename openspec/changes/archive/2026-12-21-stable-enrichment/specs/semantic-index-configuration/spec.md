## MODIFIED Requirements

### Requirement: Vectors SHALL support element levels and image vectors
`[vectors.NAME].level` SHALL also accept `equation`, `figure` and `table`, and `type` SHALL also accept `image`. Element text vectors SHALL compose from `parts` (`content`, `description`; both by default; in the configured order) and `context` (`title`, `abstract`, `headings`, `preceding`: at most 300 characters before the element in its block or the prose block before, from the last sentence boundary, whatever the chunk sizes); image vectors SHALL embed the element's image crop.

#### Scenario: Equation text vector
- **WHEN** an equation vector has `parts = ["description", "content"]` and `context = ["headings", "preceding"]`
- **THEN** each equation point stores the embedding of its headings, the sentence before it, its description and its LaTeX

#### Scenario: Bare LaTeX
- **WHEN** a dense equation vector has `parts = ["content"]`
- **THEN** loading fails, naming the vector and the missing `description`; a `bm25` vector with the same parts loads

#### Scenario: Figure image vector
- **WHEN** a vector has `type = "image"`, `level = "figure"` and an endpoint with image support
- **THEN** each figure point stores the embedding of its image crop

#### Scenario: Preceding text at any chunk size
- **WHEN** an equation starts a chunk at one chunk size and follows its introducing sentence in the chunk at another
- **THEN** its `preceding` is that sentence at both sizes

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
