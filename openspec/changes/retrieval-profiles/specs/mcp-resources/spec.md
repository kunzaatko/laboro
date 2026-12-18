## MODIFIED Requirements

### Requirement: Server SHALL send instructions and enable resources
The `initialize` result SHALL carry short `instructions` and advertise the `resources` capability. The instructions SHALL contrast native Zotero tools with `zotero_semantic_search`, list every retrieval profile as `name: description` with the default marked, say hits are cited with their `zotero://` links, item key and pages, and name the documentation resource URIs.

#### Scenario: Initialize
- **WHEN** a client initializes the server
- **THEN** the result has non-empty instructions mentioning `zotero_semantic_search`, each configured profile and `laboro://docs/semantic/retrieval-profiles`
- **AND** the capabilities include resources

## ADDED Requirements

### Requirement: Retrieval profiles SHALL be documented from the configuration
`laboro://docs/semantic/retrieval-profiles` SHALL be a `text/markdown` document generated from the loaded configuration: per profile its description, index, prefetch vectors with their composition (level, blocks, context or fields, model), fusion, rerank, grouping and documents stage, the hit fields it returns, and its cost (query embeddings, rerank and extra queries).

#### Scenario: Choosing a profile
- **WHEN** the resource is read with profiles `hybrid` and `papers`
- **THEN** it explains that `papers` returns one document hit per item without pages, and that `hybrid` returns passages
