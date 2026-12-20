## ADDED Requirements

### Requirement: Stage bars SHALL show their average rate
Each stage bar SHALL show, after its counts, the units its service completed by work divided by the time from the stage's first unit's start to its latest unit's end, per second, minute or hour, whichever reads at least one. Units answered from a cache SHALL not count, and idle time after the latest unit SHALL not lower the rate.

#### Scenario: Embedding with cache hits
- **WHEN** 10 chunks come from the cache and 20 are embedded by one request from 2 s to 6 s, and the run then waits
- **THEN** the embed bar shows `5/s`
