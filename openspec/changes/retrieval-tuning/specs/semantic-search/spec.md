## ADDED Requirements

### Requirement: A relevance threshold SHALL filter reranked hits
A reranked profile SHALL drop hits whose reranker score is below its threshold: the profile's `rerank.min_relevance`, else the reranker's `min_relevance`, else none. When no hit remains, the search SHALL succeed with no hits and a summary naming the threshold and the profile.

#### Scenario: Weak candidates
- **WHEN** a profile reranks with `min_relevance = 0.4` and the reranker scores the candidates 0.8, 0.5 and 0.2
- **THEN** the search returns the two hits scoring 0.8 and 0.5

#### Scenario: Nothing relevant
- **WHEN** every candidate scores below the threshold
- **THEN** the search returns no hits and says that no passage reached relevance 0.4 with that profile

#### Scenario: Profile override
- **WHEN** a reranker sets `min_relevance = 0.3` and a profile using it sets `min_relevance = 0.5`
- **THEN** that profile drops hits below 0.5 and other profiles using the reranker drop hits below 0.3

### Requirement: Reciprocal rank fusion SHALL accept weights
A profile with `fusion = "rrf"` and `rrf_weights` SHALL send Qdrant a weighted reciprocal rank fusion, one weight per prefetch in prefetch order; without `rrf_weights` the fusion SHALL be unweighted.

#### Scenario: Dense weighted over keywords
- **WHEN** a hybrid profile prefetches `body` and `keywords` with `rrf_weights = [3, 1]`
- **THEN** the Qdrant query fuses the two prefetches with weights 3 and 1
