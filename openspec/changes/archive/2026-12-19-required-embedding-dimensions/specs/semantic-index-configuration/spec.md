## MODIFIED Requirements

### Requirement: Embedding endpoints SHALL be named
`[embeddings.NAME]` SHALL describe one endpoint and model: `api` (adapter, `openai` in this change), `base_url`, `model` (required), `api_key_env`, `dimensions` (required, a positive integer: the vector size, sent with every request; a response of another size fails the request), `batch_size` (1–2048, default 32), `concurrency`, `query_prefix` and `document_prefix`. Names SHALL be lowercase letters, digits, `-` and `_`.

#### Scenario: Two models
- **WHEN** `[embeddings.qwen3]` and `[embeddings.nomic]` are configured
- **THEN** vectors can reference either by name

#### Scenario: Unknown adapter
- **WHEN** `api = "grpc"`
- **THEN** loading fails, listing the accepted adapters

#### Scenario: Dimensions missing
- **WHEN** `[embeddings.qwen3]` has no `dimensions`
- **THEN** loading fails, naming `dimensions`
