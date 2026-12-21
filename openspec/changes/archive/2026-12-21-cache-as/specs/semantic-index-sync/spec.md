## MODIFIED Requirements

### Requirement: Each attachment SHALL have a content fingerprint
Each index SHALL compute a fingerprint per attachment as SHA-256 over canonical JSON of the attachment key, Zotero `md5`, MinerU `tier` and `ocr_mode`, the chunker version and the index's effective chunking, the payload version, the enrichment settings (or null), and the definitions of the index's chunk-level vectors with their endpoints' model (its `cache_as` name, else its ID), configured `dimensions` and `document_prefix`. Parent-item metadata SHALL NOT be part of it.

#### Scenario: Embedding model changes
- **WHEN** the model of an endpoint used by index `main` changes
- **THEN** `main`'s fingerprints change and the next sync re-embeds it, while other indexes stay unchanged

#### Scenario: Chunking option changes
- **WHEN** `[chunking].target_chars` changes
- **THEN** every index without its own `target_chars` is re-chunked, reusing cached MinerU results

#### Scenario: Model moves to another host
- **WHEN** an endpoint's `base_url` changes and its model does not
- **THEN** no fingerprint changes

### Requirement: Embeddings SHALL be cached by vector and content
Dense vectors SHALL be cached under `<cache_dir>/embeddings`, keyed by their endpoint's identity (the model's `cache_as` name, else its ID, and `dimensions`) and by the composed texts they were computed from. Sync SHALL read the cache before calling an endpoint and write it after. Deleting the cache SHALL change only the cost of the next sync.

#### Scenario: Rebuild
- **WHEN** `index rebuild --all --index main` runs after a full sync, with no configuration change
- **THEN** no embedding request is sent

#### Scenario: New index reuses a vector
- **WHEN** a new index lists an existing vector `body` and a new BM25 vector
- **THEN** its first sync sends no embedding request for `body`

#### Scenario: Entry under the old key
- **WHEN** an entry exists only under the key that included `api` and `base_url`
- **THEN** sync uses it, moves it to the new key and sends no embedding request
