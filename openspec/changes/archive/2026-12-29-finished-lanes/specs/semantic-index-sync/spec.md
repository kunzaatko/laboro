## MODIFIED Requirements

### Requirement: Stage bars SHALL show whether their stage has work in hand
Each stage bar SHALL start with a mark: a spinner while the stage has units queued or in flight (for extraction: a started attachment not yet extracted), `·` while it has none but attachments still to reach it, and `✓` once no attachment has work left for it. A finished stage bar SHALL end with `took` and the span from its first unit's start to its last unit's end, and keep its average rate.

#### Scenario: Embedding waits for enrichment
- **WHEN** every chunked attachment is embedded and the next is still being enriched
- **THEN** the embed bar shows `·` and the enrich bar a spinner

#### Scenario: Stage finished
- **WHEN** no unfinished attachment has extraction left
- **THEN** the extract bar shows `✓`

#### Scenario: Finished stage beside a running one
- **WHEN** enrichment has answered every request in 2 s and embedding still runs
- **THEN** the enrich bar shows `✓`, its average rate and `took 2.0s`, and the embed bar its time left
