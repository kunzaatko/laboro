## ADDED Requirements

### Requirement: Eval SHALL measure abstention
An eval query MAY set `answer = false` to say the library holds no answer. Per profile, `index eval` SHALL report how many answerable queries returned no hits and how many unanswerable queries returned no hits, and SHALL compute recall, MRR and nDCG over answerable queries only.

#### Scenario: A threshold that abstains
- **WHEN** a thresholded profile returns nothing for two of three unanswerable queries and for one of 40 answerable ones
- **THEN** eval reports 2 of 3 abstentions and 1 of 40 empty answerable queries, and the empty answerable query counts as a miss in recall
