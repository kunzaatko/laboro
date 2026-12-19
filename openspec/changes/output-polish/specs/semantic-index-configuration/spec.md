## MODIFIED Requirements

### Requirement: The Qdrant namespace SHALL describe the server
`[qdrant]` SHALL accept `url` (gRPC URL, default `http://localhost:6334`), `rest_url` (REST URL for telemetry, default `url` on port 6333) and `api_key_env` (optional, used for both). Collections SHALL be named by `[indexes.NAME].collection`.

#### Scenario: Collection key
- **WHEN** `[qdrant]` contains `collection`
- **THEN** loading fails, naming the key

#### Scenario: Two experiments
- **WHEN** a user wants to compare two embedding models
- **THEN** they declare two indexes in one configuration file, each with its own collection and vectors

#### Scenario: REST address by default
- **WHEN** `[qdrant]` sets `url = "https://q.example:6334"` and no `rest_url`
- **THEN** the REST URL is `https://q.example:6333`
