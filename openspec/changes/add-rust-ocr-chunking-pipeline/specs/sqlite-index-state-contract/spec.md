## ADDED Requirements

### Requirement: The indexing pipeline SHALL maintain a durable local SQLite indexing-state ledger
The Rust indexing pipeline SHALL maintain a local SQLite database that preserves indexing state across application restarts without relying on Qdrant as the source of truth for current indexing state.

#### Scenario: Application restarts after prior indexing work
- **WHEN** the application starts after one or more prior indexing runs
- **THEN** it can determine local indexing state from the SQLite ledger without querying Qdrant for authoritative current-state reconstruction

### Requirement: The SQLite ledger SHALL record stable library-scoped Zotero parent and attachment target identities
Each durable indexing target SHALL be identified by configured Zotero library identity, parent item key, and attachment key. Metadata changes SHALL NOT change target identity. Selecting a Zotero parent item SHALL resolve all compatible attachment targets in V1; more granular attachment selection is outside this change.

V1 compatible attachment targets SHALL be only attachments whose curated MIME value is represented by a typed `mime::Mime` domain field and equals `mime::APPLICATION_PDF`. Attachments with absent, non-PDF, or unrecognized MIME values SHALL be skipped with a structured planning warning; filename heuristics and extractor/mime-type compatibility matrices are outside this change.

#### Scenario: A selected parent has multiple compatible attachments
- **WHEN** an indexing selector resolves a Zotero parent item with multiple compatible attachments
- **THEN** the planner creates one attachment target for each compatible attachment using the configured library identity, stable parent item key, and stable attachment key

#### Scenario: A selected parent has a non-PDF attachment
- **WHEN** a selected parent item has an attachment whose curated MIME value is not `mime::APPLICATION_PDF`
- **THEN** the planner does not create an indexing target for that attachment and records a structured skipped-target warning

### Requirement: The SQLite ledger SHALL record indexed Zotero version and indexing timestamp
The SQLite ledger SHALL record, at minimum, the Zotero version that was indexed and the timestamp of the indexing operation for each indexed attachment target.

#### Scenario: Attachment target is indexed
- **WHEN** an attachment target completes an indexing stage
- **THEN** the ledger records the resolved Zotero version and indexing timestamp for that target

### Requirement: The SQLite ledger SHALL distinguish orchestrator-owned materialization stages
The SQLite ledger SHALL track transport-independent `AttachmentFreshnessIdentity`, separate source-specific `ZoteroObservationIdentity` (source kind, server identity, object version), extraction-processing identity, reusable artifact-bundle identity, provider-document parser identity, chunk materialization identity, deterministic chunk/point manifest identity, rendering materialization identity when cached, and vector-sync completion separately so changes can be handled independently. Extraction-stage completion SHALL be distinct from chunk and vector-sync completion.

#### Scenario: Attachment freshness changes
- **WHEN** the Zotero attachment-freshness identity changes for an indexed target
- **THEN** the ledger identifies that prior OCR and chunking results are no longer valid for reuse

#### Scenario: Chunker changes but extraction does not
- **WHEN** attachment-freshness, extraction-processing, and provider-document identities remain unchanged but the chunker identity changes
- **THEN** the ledger identifies that the existing provider document may be reused while chunks and vector payloads must be rematerialized

### Requirement: The V1 ledger SHALL use four responsibility-separated table groups
The initial SQLx schema SHALL use four primary table groups. `targets` SHALL own library/parent/attachment identity, Zotero server/object version, curated Zotero payload digest, attachment-freshness fields, provider/extraction/cache/document identities, and extraction status. `collection_targets` SHALL own one logical-Qdrant-collection synchronization scope per target, desired/applied generations, active job, provider payload version, and status. `point_memberships` SHALL own applied point/vector/profile/path/input-digest memberships by collection target and generation. `sync_jobs` SHALL own immutable upsert/deletion plans, state, complete temporary snapshot, attempts, structured error, and timestamps.

The unique keys SHALL prevent duplicate `(library, parent, attachment)` targets, duplicate `(target, logical collection)` scopes, duplicate `(collection target, point, vector)` memberships, and duplicate job IDs. Collection memberships from Zotero SHALL not require a fifth steady-state table; their current readable values live in the desired payload snapshot and their deterministic payload digest lives on `targets`.

A small ancillary `zotero_sync_cursors` table SHALL store library-wide deletion/change cursors by `(source kind, server identity, library type, library ID)`. It is source synchronization metadata rather than a fifth semantic target/job responsibility group. It SHALL contain the committed opaque object version and last-success timestamp. Local rows require `Zotero-Server-ID`; Web rows use an explicit independent Web partition.

Cursor advancement and insertion/idempotent reuse of every immutable job derived from one stable Zotero source interval SHALL occur in one SQLx transaction. If any required job cannot be recorded, the cursor SHALL remain unchanged. External Zotero reads and Qdrant dispatch SHALL occur outside that transaction.

A small ancillary `collection_schema_state` table SHALL make Qdrant schema reconciliation crash-safe per logical collection. It SHALL retain desired and applied schema generations, 32-byte digests, canonical snapshots of named dense/sparse vector schemas and provider-declared payload indexes, active reconciliation generation, and state (`pending`, `reconciling`, `retryable`, `applied`, or `failed`). This is collection-control metadata rather than target payload state.

#### Scenario: One attachment is indexed into two Qdrant collections
- **WHEN** one target is added to two logical collections
- **THEN** one `targets` record owns extraction state while two `collection_targets` records own independent generations, jobs, and point memberships

#### Scenario: Local API becomes unavailable after prior local sync
- **WHEN** an unscoped sync falls back to Web reads
- **THEN** it reads and advances only the Web cursor partition and does not compare or overwrite the local cursor version

### Requirement: Queryable identities and memberships SHALL use canonical relational representations
UUID point IDs SHALL use 16-byte BLOB values and SHA-256 digests SHALL use 32-byte BLOB values. Zotero keys, logical/physical collection names, provider/vector/profile identifiers, and states SHALL use validated canonical TEXT. Generations SHALL use non-negative INTEGER values and timestamps SHALL use UTC epoch milliseconds. Values used by uniqueness, joins, compare-and-set, or pruning SHALL NOT exist only inside snapshot JSON.

`point_memberships` SHALL normalize one row per `(collection target, point ID, vector name)` with embedding profile, selected payload path, input digest, applied generation, and lifecycle `active` or `retired`. Required primary/unique and foreign-key constraints SHALL prevent duplicate scopes and orphaned memberships. Retired memberships SHALL remain sufficient to prevent ordinary whole-point deletion but SHALL be excluded from active desired-vector comparison and retrieval.

#### Scenario: Membership snapshot contains the same point/vector twice
- **WHEN** an applied desired result would insert a duplicate `(collection target, point ID, vector name)`
- **THEN** validation or the unique constraint rejects it rather than producing ambiguous membership state

### Requirement: Immutable job snapshots SHALL use canonical JSON plus a fixed digest
`sync_jobs` SHALL store pending/retryable desired work as UTF-8 JSON TEXT, a 32-byte SHA-256 digest BLOB, and `snapshot_schema_version = 1`. Canonicalization SHALL use lexicographically ordered object keys, the already defined stable ordering for every list, one integer/boolean/null representation, and rejection of non-finite values. The digest SHALL be SHA-256 of the ASCII domain prefix `zotero-mcp.sync-plan.v1\0` followed by the canonical JSON bytes. Rust map iteration order and SQL row order SHALL NOT affect the snapshot or digest.

Pending, dispatching, and retryable jobs SHALL retain the complete snapshot. After the transaction commits an `applied` or terminal `failed` state, the large snapshot SHALL be pruned while job ID, plan digest, final state, timestamps, attempt count, and bounded error category/message remain. Snapshot pruning SHALL never occur while replay is possible.

Before canonical serialization, every plan collection SHALL reject duplicate identities and use these sort keys: desired points by point UUID bytes; vectors within one point by canonical vector name; prior memberships by `(point UUID bytes, vector name)`; point/vector deletion operations by `(point UUID bytes, optional vector name)`; payload-index declarations by `(absolute path, canonical qdrant-client schema encoding)`; and target-operation records by `(library identity, parent key, attachment key, logical collection key, operation kind)`. Nested payload JSON SHALL use the provider canonicalization rules. Human-readable warnings and rendering-only plan annotations SHALL be excluded from the plan digest.

#### Scenario: Terminal job fails
- **WHEN** a non-retryable job failure is committed
- **THEN** its active slot is released and complete snapshot is pruned only in or after that terminal transaction while its digest and bounded diagnostics remain

#### Scenario: Equivalent plans are built from different map or SQL row order
- **WHEN** two processes construct the same desired points, vectors, memberships, deletions, indexes, and payloads in different iteration order
- **THEN** duplicate validation and canonical sorting produce byte-identical snapshot JSON and plan digests

### Requirement: Collection-schema reconciliation SHALL use durable desired-versus-applied generations
Before Qdrant schema mutation, orchestration SHALL canonicalize the desired collection vector/index schema and use a short `BEGIN IMMEDIATE` transaction to allocate/persist a desired schema generation/digest/snapshot. One caller SHALL compare-and-set that generation from `pending` or `retryable` to `reconciling`; concurrent callers for the same desired digest SHALL reuse or wait for that generation rather than create independent reconciliation. A different desired digest SHALL allocate a newer generation only after the active generation reaches a terminal state.

`CollectionReconcilePlan` SHALL carry the claimed desired generation/digest. An interrupted `reconciling` state SHALL become `retryable` at restart. Transient reconciliation failure SHALL retain the generation as `retryable`; terminal incompatibility SHALL mark it `failed` without changing applied state. A confirmation SHALL match logical collection, active generation, and desired digest or be rejected as stale.

After Qdrant confirms compatibility, orchestration SHALL derive added vectors and changed indexes by comparing the persisted desired snapshot to the persisted applied snapshot—not merely from mutations performed during the current attempt.

In one SQLx compare-and-set transaction, orchestration SHALL mark affected collection targets stale, merge vector/index staleness without discarding marks from another completed generation, advance the applied schema snapshot/generation/digest, clear the active generation, and mark reconciliation `applied`. An older confirmation SHALL not move applied state backward. If the process exits after Qdrant mutation but before this transaction, replay sees the older applied ledger generation, recomputes the same staleness delta even when Qdrant already reports compatible state, and then advances it safely.

The collection claim operation SHALL return one closed result: `Claimed { generation, digest }`, `AlreadyApplied { generation, digest }`, `BusyRetryable { generation, digest }`, or `TerminalFailed { generation, digest, reason }`. Orchestration SHALL group one invocation's target work by logical collection and reconcile once before dispatching that collection's target jobs. `AlreadyApplied` proceeds immediately. `BusyRetryable` dispatches no target jobs and produces a retryable collection-scoped outcome rather than polling or creating another generation. A changed desired digest cannot supersede an active reconciliation until it is applied, recovered/retried, or terminally failed.

Every `VectorSyncPlan` SHALL carry the applied collection-schema generation and digest. Point dispatch SHALL fail before embedding or Qdrant mutation when that generation/digest no longer matches current applied collection state.

#### Scenario: Process exits after Qdrant adds a vector
- **WHEN** the vector exists in Qdrant but the desired schema generation is not applied in SQLite
- **THEN** replay derives the missing-vector backfill from desired-versus-applied ledger snapshots and marks prior targets stale before advancing schema state

#### Scenario: Two target jobs request the same collection schema
- **WHEN** concurrent target jobs observe the same desired collection-schema digest
- **THEN** only one reconciliation generation is claimed and both rely on its applied result before point synchronization

#### Scenario: Another process is reconciling the collection
- **WHEN** a caller receives `BusyRetryable` for the required collection generation
- **THEN** it dispatches no point jobs for that collection and reports a retryable collection-scoped outcome

#### Scenario: Older collection confirmation arrives late
- **WHEN** confirmation generation/digest does not match the active desired reconciliation
- **THEN** orchestration rejects it without changing applied schema or target staleness

### Requirement: Sync-job transitions SHALL be explicit and transactional
Planning SHALL use a short `BEGIN IMMEDIATE` transaction to allocate the next desired generation, insert an immutable `pending` job, and set the collection target's active job. Dispatch SHALL compare-and-update `pending` or `retryable` to `dispatching` before external work so concurrent replayers cannot claim one job twice. A transient failure SHALL change the job to `retryable` while keeping it active. A terminal failure SHALL change it to `failed` and clear the active slot without advancing the applied generation. Restart recovery SHALL change interrupted `dispatching` work to `retryable` before any successor generation is allocated.

After validated `ConfirmedVectorSync`, one transaction SHALL compare collection target, active job, generation, and plan digest; replace applied memberships; advance applied generation; mark the job `applied`; clear the active slot; and prune the temporary snapshot only after replay is no longer needed. A zero-row compare-and-set SHALL mean stale confirmation. Deletion jobs SHALL use the same table and transitions with empty desired memberships.

#### Scenario: Process restarts during dispatch
- **WHEN** startup finds a `dispatching` job whose process no longer owns execution
- **THEN** it changes that same immutable job to `retryable` and does not allocate a successor generation first

### Requirement: The ledger SHALL retain the prior deterministic point and embedding-profile membership for a vector-synchronized target
For every library/target/Qdrant-collection synchronization scope whose vector synchronization has completed, the ledger SHALL retain or be able to enumerate its prior deterministic point IDs and associated named vectors as well as a manifest identity for the complete set. A manifest identity alone SHALL NOT be the sole retained representation of point membership. Memberships, generations, jobs, and confirmations for one Qdrant collection SHALL NOT overwrite those for another collection.

#### Scenario: Rechunking produces fewer points
- **WHEN** a target's prior synchronized point set contains points that are absent from its newly materialized deterministic point set
- **THEN** the later Qdrant ingestion capability can enumerate those prior point/profile memberships for profile-specific vector removal or safe whole-point deletion without deleting vectors belonging to another profile or target

#### Scenario: The point set is unchanged
- **WHEN** the newly materialized deterministic point membership equals the retained prior membership
- **THEN** the manifest identity permits the pipeline to recognize that no stale-point removal is required

### Requirement: The SQLite ledger SHALL store the canonical invalidation provenance model
The SQLite ledger SHALL store the canonical provenance model used for invalidation and synchronization decisions.

#### Scenario: Sync logic evaluates whether an indexed target is stale
- **WHEN** the application compares current source and OCR state to previously indexed state
- **THEN** it can evaluate staleness from the stored content provenance and extraction provenance without requiring chunk-location or cache-path fields to be embedded in the provenance model itself

### Requirement: The SQLite ledger SHALL live in a target-appropriate durable local directory
The system SHALL store the SQLite ledger in the OS state directory when available for the target platform and SHALL fall back to a local data directory on targets where `state_dir` is unavailable.

#### Scenario: Target platform exposes a state directory
- **WHEN** the target platform provides a state directory through the selected directories abstraction
- **THEN** the SQLite ledger is placed in that state directory

#### Scenario: Target platform does not expose a state directory
- **WHEN** the target platform does not provide a usable state directory
- **THEN** the SQLite ledger is placed in the configured local data directory instead

### Requirement: The SQLite ledger SHALL be schema-versioned
The SQLite ledger SHALL use embedded SQLx migrations from `./migrations`, checked-in `.sqlx` offline query metadata, and build rerun tracking for migration changes. It SHALL open bundled SQLite with WAL journal mode, a five-second busy timeout, foreign keys enabled, `FULL` synchronous mode, and an initial maximum pool size of one. Migrations SHALL complete before stateful indexing work begins.

#### Scenario: Application opens an older local ledger
- **WHEN** the application detects that the local SQLite schema version is older than the current expected schema version
- **THEN** it can perform or require a controlled migration before proceeding with stateful indexing work

#### Scenario: Normal build has no live ledger database
- **WHEN** CI compiles checked SQLx queries without a running database
- **THEN** committed `.sqlx` offline metadata validates those queries and stale metadata fails the verification gate

### Requirement: The orchestrator SHALL exclusively operate the ledger
The semantic indexing orchestrator SHALL be the only capability that reads or writes ledger state and decides stage transitions. It SHALL persist the desired vector-sync job, dispatch its concrete `VectorSyncPlan` to Qdrant ingestion, receive a `ConfirmedVectorSync`, and commit the corresponding ledger transition only after validating matching job identity, target, generation, plan digest, and confirmed resulting memberships. The Qdrant capability SHALL NOT persist synchronization jobs or read/write the ledger directly.

#### Scenario: Qdrant synchronization completes
- **WHEN** Qdrant ingestion returns confirmed operations for an orchestrator-owned vector synchronization plan
- **THEN** the orchestrator commits the corresponding ledger transition, while Qdrant ingestion has neither read nor written ledger state

### Requirement: The orchestrator SHALL persist vector synchronization jobs before dispatch
The orchestrator SHALL atomically persist desired library/attachment/collection state and an immutable vector synchronization job in one SQLx SQLite transaction before dispatching Qdrant work. Each job SHALL include a unique identifier, configured library identity, attachment target, Qdrant collection, monotonic desired generation, plan digest, desired point IDs and complete payload snapshots, each desired vector's configured name/profile/path/input string/digest, prior point/vector memberships for that collection, state (`pending`, `dispatching`, `retryable`, `applied`, or `failed`), attempt metadata, and structured last-error context. The dispatched `VectorSyncPlan` SHALL be the concrete representation of this persisted job. Complete payload/input snapshots SHALL be retained only while needed for pending/retryable replay and MAY be pruned after terminal application; steady-state target and membership rows SHALL NOT retain duplicate payloads. The orchestrator SHALL not hold a SQLite transaction across embedding or Qdrant awaits.

#### Scenario: Application exits after job persistence but before Qdrant dispatch
- **WHEN** a pending vector synchronization job was committed but Qdrant work was not dispatched
- **THEN** a later orchestrator run discovers and retries the same immutable job

#### Scenario: Qdrant outcome is unknown
- **WHEN** a job dispatch times out or otherwise has an unconfirmed Qdrant outcome
- **THEN** the orchestrator marks the job retryable without advancing target vector-sync completion, and a later retry reuses its deterministic point identities

### Requirement: V1 dispatch SHALL serialize per library/target/collection scope and guard completion by generation
Each configured-library/attachment/Qdrant-collection scope SHALL have one monotonic desired generation and at most one active vector-sync or deletion dispatch. A newer desired state SHALL not be dispatched while an older immutable job remains active. A restart SHALL make an interrupted `dispatching` job replayable. Completion SHALL atomically compare library identity, attachment target, collection, active job ID, generation, and plan digest before advancing state. Distributed workers and dispatch leases are outside V1.

#### Scenario: Stale confirmation arrives
- **WHEN** a confirmation does not match the synchronization scope's library, target, collection, active job, desired generation, or plan digest
- **THEN** the orchestrator rejects it without advancing or overwriting that or another collection's current desired state

#### Scenario: Application restarts during dispatch
- **WHEN** the process exits while a target job is `dispatching`
- **THEN** the next orchestrator run marks the same immutable job retryable and replays it before dispatching newer work for that target

### Requirement: The ledger SHALL support deterministic plan classifications and atomic stage completion
The ledger SHALL support classifying a resolved attachment target as unchanged, extraction required, reusable extraction requiring deterministic payload/chunk rematerialization, Zotero payload changed with reusable extraction, provider payload-version changed, configured named vector missing/stale, temporarily unavailable, confirmed removed, or unavailable for the configured provider. It SHALL record a stage as complete only after that stage's durable side effect succeeds. Vector-sync completion SHALL be recorded only after its idempotent desired job succeeds; an uncertain or failed write SHALL remain retryable through deterministic point identities rather than treating Qdrant as state authority.

#### Scenario: Zotero metadata changes while attachment and provider identities remain stable
- **WHEN** parent-item or attachment payload metadata changes without changing attachment freshness, extraction processing, provider-document identity, or chunker configuration
- **THEN** the orchestrator reuses the extraction bundle, deterministically rebuilds chunks and the complete payload, and requests only the vector changes implied by selected-input/profile digests without rerunning extraction

#### Scenario: Provider payload version changes
- **WHEN** a configured provider increments its payload version while attachment and extraction identities remain reusable
- **THEN** the orchestrator marks affected collection-scoped points stale, deterministically rebuilds complete payloads, and re-embeds only vectors whose selected input digest changed

#### Scenario: Collection gains a configured named vector
- **WHEN** Qdrant collection reconciliation adds a named vector absent from prior collection-scoped memberships
- **THEN** existing scopes are marked stale for that vector and planning reports guidance to run `index sync` without blocking synchronization of current work

#### Scenario: An extract-only job succeeds
- **WHEN** `index extract` successfully persists a validated artifact bundle
- **THEN** the ledger records extraction-stage completion and artifact identity but does not record chunk or vector-sync completion

#### Scenario: Vector synchronization fails after planning
- **WHEN** a later indexing job cannot confirm its vector write
- **THEN** the ledger does not record vector-sync completion and a retry can repeat deterministic upserts

### Requirement: The ledger SHALL distinguish temporary unavailability from confirmed target removal
Transient Zotero/API/source errors, authorization failures, missing local bytes, and isolated item/file not-found responses SHALL preserve the last successful target generation and point memberships. Confirmed deletion through Zotero deletion synchronization, confirmed trash state, fresh attachment metadata proving detachment from the indexed parent, or confirmed loss of V1 PDF compatibility SHALL create an immutable deletion job from retained memberships. A Zotero collection rename, reparenting, deletion, or membership change alone SHALL NOT confirm target removal. User-directed pruning of still-valid targets is outside V1 rather than being inferred from selector history.

#### Scenario: Previously indexed attachment is confirmed deleted
- **WHEN** the curated Zotero capability confirms that a previously indexed attachment was deleted, trashed, detached, or is no longer a compatible PDF
- **THEN** the orchestrator persists and dispatches a deletion job and marks the target removed only after all corresponding Qdrant deletions are confirmed

#### Scenario: Zotero lookup fails transiently
- **WHEN** the current target cannot be resolved because of a transport, authentication, timeout, or other non-authoritative failure
- **THEN** the orchestrator preserves the successful ledger generation and Qdrant memberships and reports temporary unavailability

### Requirement: Terminal failures SHALL release the active dispatch and permit corrected successors
The orchestrator SHALL classify transient transport, timeout, rate-limit, and retryable dependency failures as `retryable`. Invalid provider payload, unsupported model, invalid static configuration, and incompatible collection failures SHALL be terminal `failed` outcomes. A terminal failure SHALL release the synchronization scope's active-dispatch slot without advancing its successful generation. Corrected source or configuration SHALL create a new monotonic desired generation and successor job; confirmation from the failed predecessor SHALL remain stale.

#### Scenario: Corrected configuration follows a terminal failure
- **WHEN** a terminally failed job is followed by valid corrected configuration
- **THEN** the orchestrator creates a successor generation and may dispatch it while rejecting any later confirmation from the failed job
