## ADDED Requirements

### Requirement: The MCP namespace SHALL cap content responses
`[mcp].max_response_chars` (an integer of at least 1000, default 20000) SHALL be the most characters one document, fulltext, outline, section or page response of the MCP server returns. A smaller value SHALL fail loading with an error naming the key.

#### Scenario: Smaller responses
- **WHEN** `[mcp]` sets `max_response_chars = 8000`
- **THEN** a document read returns at most 8000 characters and a continuation

#### Scenario: Too small
- **WHEN** `[mcp]` sets `max_response_chars = 10`
- **THEN** loading fails with an error naming `mcp.max_response_chars`
