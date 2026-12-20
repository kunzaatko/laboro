## ADDED Requirements

### Requirement: Profiles SHALL rescore with multivectors
A profile MAY declare `rescore = { vector, candidates }` naming a multivector of its index; the prefetched candidates SHALL then be ordered by MaxSim against the query's multivector in the same query.

#### Scenario: ColBERT rescoring
- **WHEN** a hybrid profile rescores 100 candidates with a ColBERT vector
- **THEN** the hits are the top candidates by MaxSim, and multivectors are never searched without candidates
