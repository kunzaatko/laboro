## ADDED Requirements

### Requirement: Vectors SHALL support element, page and multimodal types
`[vectors.NAME].level` SHALL also accept `equation`, `figure`, `table` and `page`, and `type` SHALL also accept `image`, `multivector` and `sparse`. Element vectors SHALL compose from `parts` (`content` and `description`, both by default) and `context` (`title`, `headings`); page vectors from the page Markdown with `context` (`title`, `abstract`), or the rendered page.

#### Scenario: Equation text vector
- **WHEN** a vector has `level = "equation"` and `parts = ["content"]`
- **THEN** each equation point stores the embedding of its LaTeX under the title and headings

#### Scenario: Figure image vector
- **WHEN** a vector has `type = "image"`, `level = "figure"` and an endpoint with image support
- **THEN** each figure point stores the embedding of its image crop

### Requirement: Chunk vectors MAY fold in element descriptions
A chunk-level vector MAY add `element_descriptions` to `context`, adding the descriptions of the chunk's elements to its context lines. `parts` SHALL be rejected on chunk, page and document levels.

#### Scenario: Folded descriptions
- **WHEN** a chunk vector has `context = ["title", "headings", "element_descriptions"]` and the chunk holds an enriched equation
- **THEN** its text includes the equation's description

### Requirement: Adapters SHALL declare their capabilities
Each embedding and reranker `api` SHALL declare the vector types and inputs it supports (`openai`, `vllm`, `jina`, `voyage`, `cohere`, `tei`). A vector or reranker that needs an unsupported capability SHALL fail at load, naming the vector and the adapter.

#### Scenario: Unsupported image input
- **WHEN** an `image` vector names an endpoint with `api = "tei"`
- **THEN** loading fails, naming the vector and the adapter
