## MODIFIED Requirements

### Requirement: Each attachment SHALL have a content fingerprint
Each index SHALL compute a fingerprint per attachment as SHA-256 over canonical JSON of the attachment key, Zotero `md5` and `mtime`, MinerU `tier` and `ocr_mode`, the chunker version and the index's effective chunking, the payload version, the enrichment settings (or null), and the definitions of the index's chunk-level vectors with their endpoints' `api`, `base_url`, `model`, configured `dimensions` and `document_prefix`. Parent-item metadata SHALL NOT be part of it.

#### Scenario: Embedding model changes
- **WHEN** the model of an endpoint used by index `main` changes
- **THEN** `main`'s fingerprints change and the next sync re-embeds it, while other indexes stay unchanged

#### Scenario: Chunking option changes
- **WHEN** `[chunking].target_chars` changes
- **THEN** every index without its own `target_chars` is re-chunked, reusing cached MinerU results

### Requirement: Collections SHALL be ensured idempotently
Before writing, sync SHALL ensure each index's collection: create it if absent with the index's named vectors (cosine dense vectors of their endpoint's dimension, sparse BM25 vectors with the IDF modifier) and the declared payload indexes; and fail with guidance to run `index rebuild --index NAME` if its vectors differ from the configuration. `index rebuild` SHALL recreate the selected collections and run an unscoped sync for them.

#### Scenario: Vector added to an index
- **WHEN** a vector is added to `[indexes.main].vectors` after its collection exists
- **THEN** sync fails before writing, naming the vector and suggesting `laboro index rebuild --index main`

#### Scenario: Dimension mismatch
- **WHEN** an endpoint now produces 1024-dimensional vectors and the collection has 768
- **THEN** sync fails before writing, suggesting a rebuild of that index

#### Scenario: Keyword index added to an existing collection
- **WHEN** a `bm25` vector is added to an index whose collection exists
- **THEN** sync fails before writing and suggests rebuilding that index, because Qdrant cannot add a vector to a collection

#### Scenario: Keyword settings changed
- **WHEN** a `bm25` vector's `stopwords` change
- **THEN** that index's fingerprints change and the next sync rewrites its points, reusing cached dense vectors

### Requirement: The index CLI SHALL expose extract, sync and rebuild
The `index` command SHALL provide `extract`, `sync`, `rebuild`, `eval` and `status`. `sync`, `rebuild` and `status` SHALL accept repeatable `--index NAME` to restrict them to configured indexes, all indexes by default. There SHALL be no `add` command and no `--into` option.

#### Scenario: Options
- **WHEN** `extract` or `sync` is invoked
- **THEN** it accepts `--collection NAME_OR_KEY`, `--item TITLE_OR_KEY`, `--all` and `--dry-run`, and requires at least one selector
- **AND** `sync` also accepts `--force` and `--index`

#### Scenario: No selector
- **WHEN** `index sync` runs without selectors
- **THEN** it fails with usage guidance naming `--all`, `--collection` and `--item`

#### Scenario: One index
- **WHEN** `index sync --all --index small` runs
- **THEN** only the `small` index is written

## ADDED Requirements

### Requirement: Document points SHALL have their own fingerprint
A document point's fingerprint SHALL be SHA-256 over the item key, the item's parent hash, the payload version and the definitions of the index's document-level vectors.

#### Scenario: Fields change
- **WHEN** a document vector's `fields` change
- **THEN** the next sync rewrites the document points and leaves every attachment unchanged

#### Scenario: Title edited
- **WHEN** an item's title changes in Zotero
- **THEN** its document point is rewritten and its chunk points get a metadata update without re-embedding

### Requirement: Sync SHALL feed every index from one extraction
Per attachment, sync SHALL extract once, chunk and enrich once per distinct effective chunking, and write each selected index from those chunks. A failure writing one index SHALL NOT prevent writing the others, and each index keeps the all-or-nothing guarantee per attachment.

#### Scenario: Two indexes, same chunking
- **WHEN** indexes `a` and `b` share chunking and enrichment is configured
- **THEN** each chunk is enriched once and both indexes receive it

### Requirement: Embeddings SHALL be cached by vector and content
Dense vectors SHALL be cached under `<cache_dir>/embeddings`, keyed by their endpoint's identity (`api`, `base_url`, `model`, `dimensions`) and by the composed texts they were computed from. Sync SHALL read the cache before calling an endpoint and write it after. Deleting the cache SHALL change only the cost of the next sync.

#### Scenario: Rebuild
- **WHEN** `index rebuild --index main` runs after a full sync, with no configuration change
- **THEN** no embedding request is sent

#### Scenario: New index reuses a vector
- **WHEN** a new index lists an existing vector `body` and a new BM25 vector
- **THEN** its first sync sends no embedding request for `body`
