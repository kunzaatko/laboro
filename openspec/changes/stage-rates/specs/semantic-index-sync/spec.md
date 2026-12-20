## ADDED Requirements

### Requirement: Stage bars SHALL show their average rate
Each stage bar SHALL show, after its counts, the units its service completed by work divided by the time from the stage's first unit's start to its latest unit's end, per second, minute or hour, whichever reads at least one. Units answered from a cache SHALL not count, and idle time after the latest unit SHALL not lower the rate.

#### Scenario: Embedding with cache hits
- **WHEN** 10 chunks come from the cache and 20 are embedded by one request from 2 s to 6 s, and the run then waits
- **THEN** the embed bar shows `5/s`

### Requirement: Stage bars SHALL show their cost so far
A stage bar whose stage sends model requests SHALL show, after its rate, what its requests cost so far at the configured prices. Enrichment and embedding SHALL count on their own bars; a run without stages SHALL count every request on its one bar. A sum with unpriced requests SHALL be marked `≥`; a stage with no priced request SHALL show `unpriced`.

#### Scenario: One request without a price
- **WHEN** enrichment requests cost $0.0125 at the configured prices and one more request's model has no price
- **THEN** the enrich bar shows `≥ $0.013`
