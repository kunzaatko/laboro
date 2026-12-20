## MODIFIED Requirements

### Requirement: The index CLI SHALL expose extract, sync and rebuild
The `index` command SHALL provide `extract`, `sync`, `rebuild`, `eval` and `status`. `sync`, `rebuild` and `status` SHALL accept repeatable `--index NAME` to restrict them to configured indexes, all indexes by default. `rebuild` SHALL accept the selectors of `sync` and require at least one. There SHALL be no `add` command and no `--into` option.

#### Scenario: Options
- **WHEN** `extract`, `sync` or `rebuild` is invoked
- **THEN** it accepts `--collection NAME_OR_KEY`, `--item TITLE_OR_KEY`, `--all` and `--dry-run`, and requires at least one selector
- **AND** `sync` and `rebuild` also accept `--force` and `--index`

#### Scenario: No selector
- **WHEN** `index sync` or `index rebuild` runs without selectors
- **THEN** it fails with usage guidance naming `--all`, `--collection` and `--item`

#### Scenario: One index
- **WHEN** `index sync --all --index small` runs
- **THEN** only the `small` index is written

### Requirement: Collections SHALL be ensured idempotently
Before writing, sync SHALL ensure each index's collection: create it if absent with the index's named vectors (cosine dense vectors of their endpoint's dimension, sparse BM25 vectors with the IDF modifier) and the declared payload indexes; and fail with guidance to run `index rebuild --all --index NAME` if its vectors differ from the configuration.

#### Scenario: Vector added to an index
- **WHEN** a vector is added to `[indexes.main].vectors` after its collection exists
- **THEN** sync fails before writing, naming the vector and suggesting `laboro index rebuild --all --index main`

#### Scenario: Dimension mismatch
- **WHEN** an endpoint now produces 1024-dimensional vectors and the collection has 768
- **THEN** sync fails before writing, suggesting a rebuild of that index

#### Scenario: Keyword index added to an existing collection
- **WHEN** a `bm25` vector is added to an index whose collection exists
- **THEN** sync fails before writing and suggests rebuilding that index, because Qdrant cannot add a vector to a collection

#### Scenario: Keyword settings changed
- **WHEN** a `bm25` vector's `stopwords` change
- **THEN** that index's fingerprints change and the next sync rewrites its points, reusing cached dense vectors

### Requirement: Writing commands SHALL hold one advisory lock
Non-dry-run `extract`, `sync` and `rebuild` SHALL hold a non-blocking exclusive OS file lock on `<cache_dir>/index.lock` for their duration. If the lock is already held, the command SHALL fail immediately with a message that another index command is running. The MCP server and dry runs SHALL NOT take the lock.

#### Scenario: Two syncs
- **WHEN** a second `index sync --all` starts while one is running
- **THEN** it exits non-zero without contacting any service

### Requirement: Embeddings SHALL be cached by vector and content
Dense vectors SHALL be cached under `<cache_dir>/embeddings`, keyed by their endpoint's identity (`api`, `base_url`, `model`, `dimensions`) and by the composed texts they were computed from. Sync SHALL read the cache before calling an endpoint and write it after. Deleting the cache SHALL change only the cost of the next sync.

#### Scenario: Rebuild
- **WHEN** `index rebuild --all --index main` runs after a full sync, with no configuration change
- **THEN** no embedding request is sent

#### Scenario: New index reuses a vector
- **WHEN** a new index lists an existing vector `body` and a new BM25 vector
- **THEN** its first sync sends no embedding request for `body`

## ADDED Requirements

### Requirement: Rebuild SHALL replace only the selection when the layout allows
Before writing, `rebuild` SHALL read each selected index's collection. A missing collection SHALL be created and the selection indexed. In a collection whose layout matches the configuration, it SHALL delete and re-index the points of the selected attachments, rewrite the document points of the selected items, and leave other points untouched; with `--all` it SHALL delete absent attachments and items like `sync --all`, with the same guard.

#### Scenario: One item of a matching collection
- **WHEN** `index rebuild --item ABCD1234` runs on a collection with a matching layout
- **THEN** that item's attachments are re-indexed and the points of every other attachment are unchanged

#### Scenario: Missing collection
- **WHEN** `index rebuild --collection Thesis` runs and the index's collection does not exist
- **THEN** it creates the collection and indexes the collection's attachments only

#### Scenario: Re-index fails
- **WHEN** an attachment of an in-place rebuild fails to embed
- **THEN** its previous points remain and the exit status is non-zero

### Requirement: Rebuild SHALL guard the recreation of a collection
When a collection's layout differs from the configuration, `rebuild` SHALL recreate it and SHALL first report the attachments and items indexed in it but outside the selection: their counts and up to five titles. Without `--force` it SHALL refuse any removal, before writing, with a hint to add `--force` or widen the selection, and exit non-zero. With `--all`, it SHALL refuse only what `sync --all` refuses: an incomplete listing or a large share.

#### Scenario: Layout changed, one item selected
- **WHEN** a vector was added to `main` and `index rebuild --item ABCD1234` runs while 40 other attachments are indexed
- **THEN** it warns that 40 attachments would be removed, naming the first titles, writes nothing and exits non-zero

#### Scenario: Forced
- **WHEN** the same rebuild runs with `--force`
- **THEN** it warns, recreates the collection and indexes the selected item only

#### Scenario: Whole library
- **WHEN** a vector was added to `main` and `index rebuild --all` runs while 2 indexed attachments are no longer in the library
- **THEN** it warns about those 2, recreates the collection and indexes the library without `--force`

### Requirement: Rebuild dry run SHALL show the plan
`rebuild --dry-run` SHALL print, per index, whether the collection is created, rebuilt in place or recreated with the layout differences, the warning of what a recreation removes and whether it would be refused, then the target rows and totals of `sync --dry-run`. It SHALL read only Zotero, the cache directory and the collections, take no lock and contact neither MinerU nor an embedding endpoint.

#### Scenario: Dry run of a refused recreation
- **WHEN** `index rebuild --item ABCD1234 --dry-run` runs on a collection whose layout differs
- **THEN** it prints the recreate row, the removal warning and that it would be refused without `--force`, writes nothing and exits non-zero

### Requirement: Rebuild SHALL check MinerU before removing points
When a selected attachment has no cached extraction, `rebuild` SHALL check that the MinerU server is reachable before it deletes points or recreates a collection.

#### Scenario: MinerU down
- **WHEN** MinerU is unreachable and a selected attachment is not in the extraction cache
- **THEN** rebuild fails before changing any collection
