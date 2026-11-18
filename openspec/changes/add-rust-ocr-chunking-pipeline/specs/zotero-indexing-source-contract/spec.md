## ADDED Requirements

### Requirement: The curated Zotero capability SHALL expose concrete indexing-source records
The Zotero bounded capability SHALL expose concrete `ResolvedParentItem`, `ResolvedAttachmentTarget`, `AttachmentSource`, and `AttachmentFreshnessIdentity` records to semantic orchestration. These records SHALL contain curated domain values and SHALL NOT expose generated SDK response types, raw HTTP clients, MCP request/response models, or local/remote routing internals.

#### Scenario: Semantic orchestration resolves a target
- **WHEN** an item selector resolves one parent and its compatible PDF attachment
- **THEN** orchestration receives stable library/parent/attachment identities, curated parent/attachment payload values, freshness metadata, and an attachment source without importing Zotero SDK types

### Requirement: Item selectors SHALL resolve canonical keys or exact normalized titles
An `--item` selector SHALL first perform direct lookup when its value is a valid Zotero item-key candidate. Otherwise the resolver SHALL use Zotero item search with `qmode=titleCreatorYear`, retrieve every result page, and locally compare each returned `data.title`. Comparison normalization SHALL apply Unicode NFC, trim leading/trailing Unicode `White_Space`, collapse each interior Unicode `White_Space` run to one ASCII space, and apply Unicode default case folding. It SHALL NOT strip punctuation or accents. Invalid Unicode SHALL fail input validation. Item keys SHALL be the canonical persisted identity; local numeric database IDs SHALL NOT cross the Zotero capability boundary.

#### Scenario: One normalized title matches
- **WHEN** candidate search returns exactly one parent item whose normalized title equals the selector
- **THEN** the resolver returns that item's stable key

#### Scenario: Several items have the same normalized title
- **WHEN** more than one parent item exactly matches the normalized selector title
- **THEN** resolution fails as ambiguous and reports brief disambiguators including item key, title, item type, creators, and date/year without selecting the first API result

#### Scenario: Candidate search has no exact title match
- **WHEN** quick search returns candidates but no `data.title` exactly matches after normalization
- **THEN** resolution fails without silently selecting an approximate candidate

### Requirement: Zotero collection selectors SHALL recurse through direct child collections
For every selected Zotero collection, the resolver SHALL retrieve its directly associated top-level items and its direct child collections, traverse children recursively with a visited collection-key set, union all reached parent items, and deduplicate by configured library plus stable item key. A parent item belonging to several reached collections SHALL remain one parent target.

#### Scenario: Item belongs only to a descendant collection
- **WHEN** a selected parent collection has a descendant containing an item not directly assigned to the parent
- **THEN** recursive traversal reaches and resolves that item exactly once

#### Scenario: Collection graph repeats a collection or item
- **WHEN** overlapping roots, repeated membership, or malformed cycles expose a key repeatedly
- **THEN** visited/deduplication sets prevent repeated traversal and duplicate targets

### Requirement: Parent and attachment relationships SHALL use Zotero item contracts
For a selected parent key, the Zotero capability SHALL retrieve child items and select children whose `itemType` is `attachment`, whose `parentItem` equals the selected parent key, and whose typed `contentType` is `application/pdf`. For an attachment-first observation, a present `parentItem` SHALL identify the parent to retrieve. A child count or navigation link SHALL NOT substitute for the `parentItem` relationship.

#### Scenario: Attachment metadata identifies its parent
- **WHEN** an attachment item contains `parentItem = ABCD1234`
- **THEN** the resolver retrieves parent `ABCD1234` and verifies that relationship before constructing the target

### Requirement: Attachment bytes SHALL be obtained through the generated SDK and local filesystem adapter
The Zotero capability SHALL expose attachment bytes through the generated SDK's item-file operation. All Zotero reads SHALL attempt the local read client first and MAY use the authenticated Web API only after the corresponding local read fails. When the local API returns a `file://` redirect, the Zotero adapter SHALL validate and read that local path outside the async runtime's worker thread. Web/API binary responses remain SDK-owned. The semantic capability SHALL consume an `AttachmentSource` and SHALL NOT issue Zotero HTTP calls directly.

Imported files MAY resolve to Zotero-managed local storage. A `linked_file` resolves to the user's existing linked filesystem file and SHALL NOT be described as downloaded or persisted by Zotero storage. URL-only attachments SHALL NOT trigger arbitrary URL download in V1.

#### Scenario: Local stored attachment is available
- **WHEN** the local SDK file operation resolves a valid local file path
- **THEN** the adapter reads that file and returns its bytes to extraction without routing through the Web API

#### Scenario: Local bytes are unavailable but Web storage is usable
- **WHEN** local resolution is unavailable and the configured read policy permits the Web API for a Zotero-stored file
- **THEN** the SDK retrieves the binary file response through the Web endpoint

### Requirement: AttachmentSource SHALL materialize one execution-scoped local path for MinerU
`AttachmentSource` SHALL distinguish an already resolved local path from an SDK binary source. Execution SHALL copy an already validated local file into the current extraction workspace and pass the staged copy's path to MinerU, so the child reads an execution-scoped snapshot rather than a shared mutable path. For an SDK binary source, execution SHALL stream bytes into a private temporary file owned by the current extraction workspace, finish/close that file, and pass its path to MinerU. Workspace ownership SHALL clean the staged source only after the child process is terminated and reaped. Blocking local file creation/read/write SHALL use the repository's blocking-I/O boundary rather than a Tokio worker.

Planning and `--dry-run` SHALL NOT download or materialize a Web binary source. Their plan record SHALL report source kind, known filename/content type, known byte length when metadata exposes it, and that the execution path is deferred. Temporary materialization paths SHALL NOT enter freshness, cache, provenance, or point identities.

#### Scenario: Local file source executes
- **WHEN** extraction execution receives a local stored attachment source
- **THEN** it stages a private copy of that file in the execution workspace, invokes MinerU with the staged copy's path, and removes the workspace only after child reaping

#### Scenario: Web binary source executes
- **WHEN** extraction execution receives an SDK binary attachment source
- **THEN** it streams that source into the private workspace, invokes MinerU with the resulting local path, and removes the workspace only after child reaping

#### Scenario: Web binary source is dry-run
- **WHEN** dry-run plans a target whose local read failed and Web binary fallback is available
- **THEN** it reports deferred Web materialization without downloading bytes or inventing a local path

### Requirement: Attachment freshness SHALL derive from transport-independent Zotero file metadata rather than a local content hash
`AttachmentFreshnessIdentity` SHALL use configured library identity, attachment key, filename, optional Zotero `md5`, optional `mtime`, and byte length when metadata exposes it. It SHALL encode absence explicitly and deterministically. Any change to a present component SHALL invalidate extraction reuse. V1 SHALL NOT hash complete PDF bytes solely to detect staleness.

Local/Web source kind, `Zotero-Server-ID`, and source-specific object version SHALL be retained as `ZoteroObservationIdentity` for cursors and metadata refresh decisions but SHALL NOT enter extraction cache identity or Qdrant point UUIDs. A local-to-Web fallback therefore preserves point/cache identity when the transport-independent file freshness fields are equivalent. The contract accepts the operational trade-off that unchanged Zotero freshness metadata is treated as unchanged attachment content.

Canonical freshness bytes SHALL use this fixed representation:

| Field | Validation and bytes |
|---|---|
| library type | canonical ASCII `users` or `groups`, prefixed by unsigned 32-bit big-endian byte length |
| library ID | parsed non-negative decimal library ID encoded as unsigned 64-bit big-endian |
| attachment key | exactly eight canonical uppercase ASCII alphanumeric characters, prefixed by unsigned 32-bit big-endian byte length |
| filename | non-empty Unicode NFC UTF-8, prefixed by unsigned 32-bit big-endian byte length |
| `md5` | null/empty becomes absent; present value must be exactly 32 ASCII hexadecimal digits, canonicalized lowercase and decoded to 16 bytes; encoded as presence byte then bytes |
| `mtime` | parse Zotero decimal milliseconds to unsigned 64-bit; encoded as presence byte then big-endian value |
| byte length | unsigned 64-bit; encoded as presence byte then big-endian value |

When `AttachmentFreshnessIdentity` enters `PointIdentityInputs`, its complete canonical byte sequence SHALL itself be prefixed by an unsigned 32-bit big-endian byte length. The cache and point-identity paths SHALL use exactly this encoding. Invalid present values SHALL fail source validation rather than being omitted.

#### Scenario: Zotero file freshness changes
- **WHEN** attachment `md5`, `mtime`, filename, or known byte length changes
- **THEN** the freshness identity changes and extraction/cache reuse is invalidated

#### Scenario: Read transport falls back from local to Web
- **WHEN** local reading fails and Web metadata reports equivalent library/attachment/file freshness values
- **THEN** observation/cursor identity changes but extraction-cache and Qdrant point identities remain stable

#### Scenario: Optional freshness value is absent versus present-empty
- **WHEN** Zotero supplies null or empty `md5`
- **THEN** both normalize to absent while a valid 32-digit digest is encoded as present

#### Scenario: Freshness and point UUID fixtures are generated
- **WHEN** checked-in fixtures cover optional-value combinations and canonical fields
- **THEN** tests assert exact freshness bytes, extraction cache key, complete point-identity preimage, and expected UUIDv5

#### Scenario: Resolved bytes have unchanged metadata freshness
- **WHEN** the selected freshness components are unchanged
- **THEN** the planner may reuse extraction artifacts without hashing the full PDF

### Requirement: Source outcomes SHALL distinguish retryable unavailability from confirmed removal
The Zotero capability SHALL classify source resolution as available, retryably unavailable, unauthorized/not configured, missing bytes, confirmed trashed, confirmed deleted, confirmed detached, or incompatible attachment. Timeouts, connection failure, rate limits, server errors, authorization failure, missing local files, and an isolated file/item `404` SHALL NOT by themselves confirm deletion. Confirmed deletion requires authoritative Zotero deletion synchronization or equivalent fresh evidence; confirmed detachment requires fresh valid attachment metadata naming a known canonical `parentItem` different from the indexed parent, not an omitted relationship.

#### Scenario: Local file path is temporarily absent
- **WHEN** attachment metadata still exists but its local file cannot currently be read
- **THEN** the previous successful generation is preserved and retryable/missing-byte state is reported

#### Scenario: Deleted endpoint confirms the key
- **WHEN** Zotero deletion synchronization authoritatively reports the attachment key
- **THEN** orchestration may create the collection-scoped deletion job

### Requirement: Removal evidence SHALL be positive and authoritative
Missing parentItem or absent/unrecognized MIME SHALL NOT prove removal. ConfirmedDetached SHALL require fresh metadata naming a known canonical parent different from the indexed parent. ConfirmedIncompatible SHALL require valid explicit evidence of known non-PDF MIME or an incompatible item-type change, distinct from an unknown-eligibility warning. Relationship, trash and MIME/type proof SHALL remain source-domain evidence, not inferred from curated payload omissions.

#### Scenario: Parent or MIME metadata is incomplete
- **WHEN** an indexed target observation omits parentItem or has missing/unrecognized MIME without other positive removal evidence
- **THEN** source resolution reports unknown eligibility/unavailability as appropriate and preserves prior successful memberships rather than creating a removal job

#### Scenario: A different parent is positively known
- **WHEN** fresh valid attachment metadata names a known canonical parent different from the indexed parent
- **THEN** source resolution may classify ConfirmedDetached for the old target relationship

#### Scenario: Incompatibility is positively known
- **WHEN** fresh valid source metadata explicitly establishes known non-PDF MIME or an incompatible item-type change
- **THEN** source resolution may classify ConfirmedIncompatible rather than treating a generic unknown-eligibility warning as removal proof

### Requirement: Unscoped sync SHALL reconcile authoritative Zotero deletions from a source-partitioned cursor
An unscoped `index sync` SHALL reconcile changed/trash state and call the generated SDK operation corresponding to `GET /deleted?since=<cursor>` for the selected Zotero read source. V1 SHALL treat the documented deleted response as one non-paginated object and SHALL NOT invent or follow page traversal for that endpoint. Its item keys are authoritative permanent-deletion evidence. The candidate next cursor SHALL come from `Last-Modified-Version` and SHALL be committed only after changed objects, trash state, deleted keys, and dependent semantic plans have been reconciled successfully against one stable library version.

Local and Web versions SHALL occupy separate cursor partitions and SHALL NOT be compared. A local cursor SHALL include `Zotero-Server-ID`; changing that ID starts a new local partition. Reads remain local-first: when local reconciliation succeeds its cursor is used; Web fallback uses its independent Web cursor. A scoped sync SHALL perform fresh lookups for selected targets but SHALL NOT advance the library-wide deletion cursor, so excluded deletion events cannot be lost.

For unscoped sync, the selected source SHALL execute this algorithm from committed cursor `V`:

1. Enumerate changed item versions with `/items?since=V&format=versions&includeTrashed=1`, following ordinary item pagination.
2. Enumerate changed collection versions with `/collections?since=V&format=versions`, following ordinary collection pagination so readable names/paths can be rebuilt.
3. Fetch changed item/collection objects through generated SDK key batching within Zotero's documented limits.
4. Fetch one non-paginated `/deleted?since=V` object.
5. Require response `Last-Modified-Version` observations to describe one stable candidate library version; otherwise discard the draft and retry from `V` with bounded backoff.
6. Resolve affected targets and construct every required immutable upsert/deletion job draft without side effects.
7. In one SQLx transaction, insert or idempotently reuse all required target/jobs, apply confirmed trash/deletion/detachment intent, update curated collection-path payload digests, and advance the source-partitioned cursor to the candidate version.
8. Dispatch persisted jobs only after that transaction commits.

If an affected collection target has an incompatible active job and all required successor drafts cannot be persisted, the transaction SHALL abort and leave cursor `V` unchanged. Re-reading the same changed/deleted objects is therefore safe. Cursor advancement SHALL not wait for Qdrant execution because the immutable jobs are already durable and replayable.

#### Scenario: Library changes during deletion reconciliation
- **WHEN** response versions show that the selected source changed while an unscoped reconciliation was in progress
- **THEN** the cursor is not advanced and the run restarts from its previously committed value with bounded backoff

#### Scenario: Scoped sync encounters an isolated 404
- **WHEN** a target-scoped sync cannot retrieve one selected item and has no authoritative deletion evidence
- **THEN** it classifies the target as unavailable and does not advance a deletion cursor or delete points

#### Scenario: Parent item is permanently deleted
- **WHEN** `/deleted?since=` contains the parent key but does not contain an attachment key
- **THEN** orchestration removes semantic targets whose required parent no longer exists without asserting that Zotero permanently deleted each child attachment object

#### Scenario: Process exits after cursor transaction
- **WHEN** the cursor and all corresponding immutable jobs commit but the process exits before dispatch
- **THEN** restart discovers and dispatches those jobs without rereading the already committed source interval

#### Scenario: Active job prevents complete change capture
- **WHEN** the cursor transaction cannot persist every successor required for the stable source interval
- **THEN** it rolls back all drafts and cursor advancement so the same interval is retried later

### Requirement: Zotero payload parts SHALL be curated for agent-readable retrieval
The V1 Zotero payload provider SHALL declare payload version `1`, preserve the listed Zotero field casing, and omit absent/null values, empty strings, empty arrays, and empty objects while preserving explicit `false` and numeric zero.

`zotero.parent_item` SHALL permit exactly these non-empty fields when supplied by the curated Zotero contract:

| Field | JSON type |
|---|---|
| `key`, `itemType`, `title`, `abstractNote`, `shortTitle` | string |
| `publicationTitle`, `bookTitle`, `conferenceName`, `proceedingsTitle`, `university` | string |
| `publisher`, `place`, `date`, `language`, `volume`, `issue`, `pages`, `edition` | string |
| `series`, `seriesTitle`, `DOI`, `ISBN`, `ISSN`, `url`, `rights` | string |
| `archive`, `archiveLocation`, `callNumber`, `libraryCatalog`, `extra` | string |
| `version` | non-negative integer |
| `dateAdded`, `dateModified` | Zotero date-time string |
| `creators` | array of `{ creatorType: string, firstName?: string, lastName?: string, name?: string }` |
| `tags` | array of `{ tag: string, type?: integer }` |
| `collections` | array of `{ name: string, path: string }` |
| `relations` | object whose values are sorted arrays of strings |
| `links` | object with optional `self` and `alternate`, each `{ href: string, type?: string }` |

`zotero.attachment` SHALL permit exactly:

| Field | JSON type |
|---|---|
| `key`, `itemType`, `parentItem`, `linkMode`, `title`, `contentType`, `filename`, `charset` | string |
| `version` | non-negative integer |
| `dateAdded`, `dateModified` | Zotero date-time string |
| `tags` | array of `{ tag: string, type?: integer }` |
| `relations` | object whose values are sorted arrays of strings |
| `links` | object with optional `self` and `alternate`, each `{ href: string, type?: string }` |

Operational freshness values such as `md5`, `mtime`, byte length, source kind, source object version, and `Zotero-Server-ID` SHALL remain ledger/source values and SHALL NOT appear in the model-facing payload. Adding, removing, renaming, or changing the semantics/type/cardinality of a listed payload field SHALL require a Zotero payload-version bump.

Collections in the Qdrant payload SHALL be objects containing human-readable `name` and full hierarchical `path`; internal collection keys remain resolver/ledger values and SHALL NOT be required in the model-facing payload. The full current Zotero membership SHALL be emitted regardless of which selector caused indexing.

#### Scenario: One collection name is reused under different parents
- **WHEN** an item belongs to two collections with the same leaf name
- **THEN** their different full readable paths disambiguate them in the payload

### Requirement: Steady-state ledger rows SHALL retain Zotero version and payload digest rather than duplicate collection membership
The orchestrator SHALL compute a deterministic digest of canonical UTF-8 JSON for the curated Zotero payload. Object keys SHALL be lexicographically ordered, absent and empty values SHALL follow the provider's fixed omission policy, integers/booleans SHALL retain one JSON representation, and non-finite numbers SHALL be rejected. Every list-valued metadata field SHALL have a documented stable order before hashing: creators by preserved source ordinal, tags by `(tag, type)`, collections by `(path, name)`, relations by `(predicate, value)`, and other unordered metadata lists lexicographically by their canonical value. Title normalization used for selector comparison SHALL NOT rewrite the stored payload value.

Steady-state target rows SHALL retain the Zotero object version and 32-byte payload digest, not a duplicate complete membership list. Pending/retryable immutable jobs retain the complete desired payload snapshot required for exact replay.

#### Scenario: Collection membership changes
- **WHEN** the complete current collection-name/path set changes
- **THEN** the payload digest changes, complete payload replacement is planned, target/point identity remains stable, and only vectors selecting changed strings are re-embedded
