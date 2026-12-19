## ADDED Requirements

### Requirement: Vectors SHALL support element, page and multimodal types
`[vectors.NAME].level` SHALL also accept `equation`, `figure`, `table` and `page`, and `type` SHALL also accept `image`, `multivector` and `sparse`. Element vectors SHALL compose from `content`, `description` and `context`; page vectors from the page Markdown or the rendered page.

#### Scenario: Figure image vector
- **WHEN** a vector has `type = "image"`, `level = "figure"` and an endpoint with image support
- **THEN** each figure point stores the embedding of its image crop

### Requirement: Adapters SHALL declare their capabilities
Each embedding and reranker `api` SHALL declare the vector types and inputs it supports (`openai`, `vllm`, `jina`, `voyage`, `cohere`, `tei`). A vector or reranker that needs an unsupported capability SHALL fail at load, naming the vector and the adapter.

#### Scenario: Unsupported image input
- **WHEN** an `image` vector names an endpoint with `api = "tei"`
- **THEN** loading fails, naming the vector and the adapter
