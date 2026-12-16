## ADDED Requirements

### Requirement: Chunk text SHALL have a BM25 full-text index
In addition to the declared payload indexes, `chunk.text` SHALL have a full-text index with BM25 scoring, word tokenizer, lowercasing, and the stemmer and stopwords from `[search]`. It SHALL be declared in the same constant list as the other payload indexes.

#### Scenario: Keyword query
- **WHEN** a keyword or hybrid search runs
- **THEN** Qdrant ranks chunks by BM25 through the text index on `chunk.text`

#### Scenario: Default stopwords
- **WHEN** `[search]` is absent
- **THEN** the index uses English stemming and stopwords, plus the LaTeX markup commands as extra stopwords
