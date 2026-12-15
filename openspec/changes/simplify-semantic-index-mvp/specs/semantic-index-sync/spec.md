## ADDED Requirements

### Requirement: The index CLI SHALL expose extract, sync and rebuild
The `index` command SHALL provide three subcommands:
- `extract`: warm the MinerU cache only.
- `sync`: extract, chunk, embed, and write points.
- `rebuild`: recreate the collection, then run an unscoped sync.

`extract` and `sync` SHALL accept the existing selectors `--collection NAME_OR_KEY`, `--item TITLE_OR_KEY` (repeatable) and `--all`, and require at least one of them. `sync` SHALL accept `--dry-run` and `--force`. There SHALL be no `add` command and no `--into` option.

#### Scenario: No selector
- **WHEN** `index sync` runs without selectors
- **THEN** it fails with usage guidance naming `--all`, `--collection` and `--item`

### Requirement: Targets SHALL be the PDF attachments in scope
The source SHALL list attachments with content type `application/pdf` in the selected scope, using local-first Zotero reads with Web fallback. Each attachment SHALL be listed with its parent item's `data` JSON. Standalone PDF attachments without a parent SHALL use the attachment itself as the parent. Attachments whose file is unavailable SHALL be reported as skipped.

#### Scenario: Collection selector
- **WHEN** `--collection "Thesis"` is given
- **THEN** the targets are the PDF attachments of items in that collection and its subcollections

### Requirement: Each attachment SHALL have a content fingerprint
The fingerprint SHALL be SHA-256 over canonical JSON of:
- the attachment key;
- the Zotero `md5` and `mtime`;
- the MinerU `tier` and `ocr_mode`;
- the chunker version;
- the payload version;
- the embedding `base_url`, `model`, resolved `dimensions` and `document_prefix`.

Parent-item metadata SHALL NOT be part of the fingerprint.

#### Scenario: Embedding model changes
- **WHEN** `[embedding].model` changes
- **THEN** every attachment's fingerprint changes and the next sync re-embeds it, reusing cached MinerU results

### Requirement: Sync SHALL converge by idempotent writes
For each target, `sync` SHALL read the fingerprint and `index.parent_hash` already stored for that attachment in the collection. It SHALL then act as follows:
- **Fingerprint differs or no points exist:** obtain the cached or fresh MinerU result, chunk it, embed it, and upsert all points with `wait=true`. Then delete that attachment's points whose `index.fingerprint` differs from the new one.
- **Fingerprint equal, parent hash differs:** overwrite the `zotero.parent_item` payload key and `index.parent_hash` on the attachment's points by filter, without embedding.
- **Otherwise:** do nothing.

Failures SHALL be isolated per attachment, reported, and reflected in a non-zero exit status. They SHALL NOT stop other attachments. A rerun after interruption SHALL converge without recovery steps.

#### Scenario: Interrupted after upsert
- **WHEN** the process dies after upserting new points but before deleting old ones
- **THEN** the next sync sees the new fingerprint, finds nothing to re-embed, and deletes the remaining stale points

#### Scenario: Parent title edited
- **WHEN** only the parent item's title changes in Zotero
- **THEN** sync updates the parent payload on that attachment's points and makes no MinerU or embedding request

### Requirement: Only unscoped sync SHALL delete absent attachments
`sync --all` SHALL delete points of attachments that are indexed in the collection but absent from the complete listing. It SHALL delete nothing when the listing is empty. When the deletion set exceeds half of the indexed attachments and more than 10 attachments, it SHALL refuse to delete unless `--force` is given. Selector-scoped syncs SHALL NOT delete points of attachments outside the selected scope.

#### Scenario: Attachment trashed in Zotero
- **WHEN** an indexed PDF is deleted from Zotero and `sync --all` runs
- **THEN** its points are deleted

#### Scenario: Suspicious listing
- **WHEN** the local API returns only 3 of 200 indexed attachments
- **THEN** no points are deleted, the run reports the refused deletion count, and the exit status is non-zero

### Requirement: Collections SHALL be ensured idempotently
Before writing, the CLI SHALL perform the following on the collection:
- Create it if absent, with one named dense vector `dense` (cosine distance, size equal to the embedding dimension).
- Fail with guidance to run `index rebuild` if the existing `dense` size differs.
- Create every declared payload index; existing indexes are a success.

`index rebuild` SHALL delete and recreate the collection, then run `sync --all`.

#### Scenario: Dimension mismatch
- **WHEN** the configured model produces 1024-dimensional vectors and the collection has 768
- **THEN** sync fails before writing, suggesting `zotero-mcp index rebuild`

### Requirement: Dry run SHALL plan without side effects
`sync --dry-run` SHALL list each target with its action (`index`, `reindex`, `update-metadata`, `unchanged`, `skip`, `delete`) and print totals. To do so it reads only Zotero, the cache directory and the collection. It SHALL NOT contact MinerU or the embedding endpoint, write to Qdrant, or take the lock. If the collection is absent, every target is planned as `index`.

#### Scenario: Dry run with Qdrant down
- **WHEN** Qdrant is unreachable
- **THEN** the dry run fails with a connection error naming the configured URL

### Requirement: Writing commands SHALL hold one advisory lock
`extract`, non-dry-run `sync`, and `rebuild` SHALL hold a non-blocking exclusive OS file lock on `<cache_dir>/index.lock` for their duration. If the lock is already held, the command SHALL fail immediately with a message that another index command is running. The MCP server and dry runs SHALL NOT take the lock.

#### Scenario: Two syncs
- **WHEN** a second `index sync --all` starts while one is running
- **THEN** it exits non-zero without contacting any service

### Requirement: Progress SHALL be reported per attachment
Each processed attachment SHALL produce one line on stderr with its action, parent title, attachment key, chunk count or error, and elapsed time. A final summary line SHALL count actions and failures. Output SHALL NOT include secrets or absolute local file paths.

#### Scenario: Summary
- **WHEN** a sync finishes with 10 indexed, 2 unchanged and 1 failed
- **THEN** the summary shows those counts and the exit status is non-zero
