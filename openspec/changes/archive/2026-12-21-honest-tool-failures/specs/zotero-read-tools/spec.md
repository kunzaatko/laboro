## ADDED Requirements

### Requirement: Tool failures SHALL be error results
A failure of a known tool SHALL be a tool result with `isError` and a text saying what failed and, when only the user can fix it, that. A call to an unknown tool SHALL stay a protocol error. A semantic search that the provider rate-limited through all retries SHALL say so and that it would have run without the limit.

#### Scenario: Rate-limited search
- **WHEN** the reranker answers 429 to every attempt of a search
- **THEN** the result has `isError` and says the provider rate-limited the search and that it would have run otherwise

#### Scenario: Unknown tool
- **WHEN** a client calls a tool the server does not have
- **THEN** the answer is a JSON-RPC error
