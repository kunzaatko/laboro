## ADDED Requirements

### Requirement: Vectors SHALL support element levels and image vectors
`[vectors.NAME].level` SHALL also accept `equation`, `figure` and `table`, and `type` SHALL also accept `image`. Element text vectors SHALL compose from `parts` (`content`, `description`; both by default; in the configured order) and `context` (`title`, `abstract`, `headings`, `preceding`: at most 300 characters before the element in its chunk, from the last sentence boundary); image vectors SHALL embed the element's image crop.

#### Scenario: Equation text vector
- **WHEN** an equation vector has `parts = ["description", "content"]` and `context = ["headings", "preceding"]`
- **THEN** each equation point stores the embedding of its headings, the sentence before it, its description and its LaTeX

#### Scenario: Bare LaTeX
- **WHEN** a dense equation vector has `parts = ["content"]`
- **THEN** loading fails, naming the vector and the missing `description`; a `bm25` vector with the same parts loads

#### Scenario: Figure image vector
- **WHEN** a vector has `type = "image"`, `level = "figure"` and an endpoint with image support
- **THEN** each figure point stores the embedding of its image crop

### Requirement: Chunk vectors MAY fold in element descriptions
A chunk-level vector MAY add `element_descriptions` to `context`, adding the descriptions of the chunk's elements to its context lines. `parts` SHALL be rejected on chunk and document levels, and `preceding` on every level but the element levels.

#### Scenario: Folded descriptions
- **WHEN** a chunk vector has `context = ["title", "headings", "element_descriptions"]` and the chunk holds an enriched equation
- **THEN** its text includes the equation's description

### Requirement: Adapters SHALL declare their capabilities
Each embedding and reranker `api` SHALL declare the vector types and inputs it supports (`openai`, `vllm`, `jina`, `voyage`, `cohere`, `tei`). A vector or reranker that needs an unsupported capability SHALL fail at load, naming the vector and the adapter.

#### Scenario: Unsupported image input
- **WHEN** an `image` vector names an endpoint with `api = "tei"`
- **THEN** loading fails, naming the vector and the adapter

## MODIFIED Requirements

### Requirement: Rerankers SHALL be named endpoints
`[rerankers.NAME]` SHALL declare `api` (`cohere`: `POST {base_url}/rerank` with `model`, `query`, `documents`, `top_n`), `base_url`, `model`, optional `api_key_env` and `concurrency` (1–64, default 4). A profile's `rerank` SHALL name a reranker and MAY set `candidates` (1–1,000, default 50) and `text` (from `title`, `headings`, `element_descriptions`, `text`, `abstract`).

#### Scenario: Undefined reranker
- **WHEN** a profile's rerank names `reranker = "missing"`
- **THEN** loading fails, naming the profile and the reranker
