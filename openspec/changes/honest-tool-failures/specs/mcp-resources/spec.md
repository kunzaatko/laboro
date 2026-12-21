## MODIFIED Requirements

### Requirement: Server SHALL send instructions and enable resources
The `initialize` result SHALL carry short `instructions` and advertise the `resources` capability. The instructions SHALL contrast native Zotero tools with `zotero_semantic_search`, list every retrieval profile as `name: description` with the default marked and, for a profile that cannot run, why; without semantic search, why it cannot run, describe the reading flow (hit, section, outline, document) with the size disclosure and response limit, and name the documentation resource URIs.

#### Scenario: Initialize
- **WHEN** a client initializes the server
- **THEN** the result has non-empty instructions mentioning `zotero_semantic_search`, `zotero_read_document`, each configured profile and `laboro://docs/semantic/retrieval-profiles`
- **AND** the capabilities include resources

#### Scenario: A profile's key is missing
- **WHEN** the server starts without the API key variable of a profile's reranker
- **THEN** that profile's line in the instructions names the variable
