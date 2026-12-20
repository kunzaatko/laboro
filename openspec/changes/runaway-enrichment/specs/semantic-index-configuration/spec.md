## ADDED Requirements

### Requirement: Enrichment answers SHALL be bounded
`[models.NAME]` SHALL accept a positive `max_output_tokens` (default 4096), sent as `max_tokens`. An answer that stops at it, or whose reported output tokens reach it, SHALL be dropped: its chunk gets no context note, or its element no description, and the run SHALL note it. The answer SHALL stay cached, so it is not requested again. The limit SHALL not be a cache key or fingerprint input.

#### Scenario: Model repeats itself
- **WHEN** a figure's answer stops with `finish_reason = "length"`
- **THEN** the figure gets no description, the run notes it, the attachment is indexed, and the next sync sends no request for it

#### Scenario: Cached runaway answer
- **WHEN** a cached answer reports more output tokens than `max_output_tokens`
- **THEN** it is dropped without a request

### Requirement: Chunk texts SHALL fit an endpoint's input limit
`[embeddings.NAME]` SHALL accept an optional positive `max_input_tokens`. A chunk vector's text estimated over it, at 2 characters per token, SHALL leave out element description lines from the last, then the context note, until it fits, and the run SHALL note how many. The chunk's own text SHALL stay. The limit SHALL not be a fingerprint input.

#### Scenario: Chunk with many descriptions
- **WHEN** a chunk's text with its element descriptions is estimated over `max_input_tokens`
- **THEN** its last descriptions are left out until it fits, and the attachment is indexed
