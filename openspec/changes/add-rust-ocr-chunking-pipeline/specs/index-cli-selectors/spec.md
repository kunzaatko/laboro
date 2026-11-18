## ADDED Requirements

### Requirement: Full vector command semantics SHALL follow executor rollout
Add/upsert and vector-sync execution scenarios SHALL describe the eventual runtime enabled by later add-qdrant-semantic-ingestion-retrieval phases. Phase 5 SHALL implement real extract and pure/dry-run vector planning under the guards below, without claiming full add/sync execution is complete.

#### Scenario: The later vector executor is enabled
- **WHEN** later Qdrant phases implement and enable real vector execution
- **THEN** add/sync retain the specified eventual upsert/synchronization behavior rather than treating the Phase-5 fail-fast boundary as their permanent semantics

### Requirement: Phase-5 vector workflows SHALL remain plans-only
Phase 5 SHALL support pure/dry-run add/sync plans without real embedding or Qdrant execution. Planning SHALL NOT enqueue jobs, mutate state/cache, advance cursors, download source/models, or initialize vector services. Read-only observations and local in-memory reconstruction MAY inform plans without creating writable state or triggering migrations/recovery. Real extract SHALL remain executable separately.

#### Scenario: Dry-run inspects reusable extraction
- **WHEN** Phase-5 add/sync planning observes an existing ledger and retained bundle
- **THEN** it may read and reconstruct plan facts in memory without opening writable state, claiming work, downloading or mutating services

#### Scenario: Real extraction is requested
- **WHEN** Phase-5 `index extract` executes for an available compatible source
- **THEN** it may stage its source, run MinerU, persist validated artifacts and extraction-stage state without claiming vector-sync completion

### Requirement: Phase-5 deferred execution SHALL fail before side effects
Non-dry add/sync requiring deferred vector execution SHALL fail explicitly before writable ledger opening, migrations, jobs/claims, cursor or stage advancement, cache changes, source/model downloads, embedding or Qdrant mutation. It SHALL NOT report queued, applied or synchronized success. This guard SHALL remain until later Qdrant phases implement the real executor; it SHALL NOT be bypassed with production confirmation doubles.

#### Scenario: Non-dry invocation first determines whether work is needed
- **WHEN** a valid non-dry add/sync request has not yet established whether it needs the deferred executor
- **THEN** it may resolve targets and build a read-only plan before applying the execution guard, without state/cache writes, downloads, jobs or embedding/Qdrant credential resolution, model loading, clients or mutations
- **AND** ordinary Zotero metadata reads and their existing authentication remain permitted

#### Scenario: Non-dry add needs vector work
- **WHEN** a Phase-5 add invocation requires the deferred executor
- **THEN** it returns a clear unsupported-execution error and nonzero status with no job/state/cache/download or external mutation side effects

#### Scenario: Non-dry sync has vector or deletion work
- **WHEN** a Phase-5 sync requires payload/vector reconciliation, removal or point deletion
- **THEN** it fails at the same guard before side effects rather than advancing jobs/cursors or reporting synchronization success

### Requirement: Phase-5 read-only no-op plans SHALL remain genuine no-work
Non-dry add/sync MAY run read-only planning and SHALL reject only invocations needing deferred vector work. Empty compatible selections, empty scoped intersections and current unchanged targets MAY return no_work with exit zero when no operations remain. Planning SHALL NOT construct embedding/Qdrant capabilities or resolve their credentials. Required work SHALL NOT be hidden as no_work; a no-op result SHALL NOT imply vector writes occurred.

#### Scenario: Compatible selection or scoped intersection is empty
- **WHEN** read-only planning resolves no compatible targets or no targets in the selected ledger intersection
- **THEN** non-dry add/sync may return `no_work` without creating state/cache, allocating jobs or invoking the deferred executor

#### Scenario: Existing targets are current and unchanged
- **WHEN** read-only source/cache/ledger comparison establishes that every selected target is current with no required operation
- **THEN** non-dry add/sync may return `no_work` without vector credentials, clients, downloads or mutations rather than rejecting solely because targets were selected

#### Scenario: Selected ledger scope is empty
- **WHEN** Phase-5 sync finds no tracked targets or operations in its scope through read-only observation
- **THEN** it reports `no_work` without creating or migrating a ledger, enqueuing jobs or mutating cache/vector state

#### Scenario: Empty ledger sync needs no runtime
- **WHEN** ledger-first sync establishes an empty tracked scope
- **THEN** it returns `no_work` without constructing the Zotero/provider/embedding/Qdrant runtime or acquiring/creating writer ownership artifacts

### Requirement: The Rust application SHALL separate `mcp` and `index` concerns by subcommand
The Rust application SHALL expose an `mcp` subcommand for serving the MCP interface and an `index` subcommand for managing the RAG index.

#### Scenario: Start MCP server
- **WHEN** the user invokes the `mcp` subcommand
- **THEN** the application starts the MCP-serving concern rather than an indexing workflow

#### Scenario: Manage the index
- **WHEN** the user invokes the `index` subcommand
- **THEN** the application runs index-management behavior rather than starting the MCP server

### Requirement: The `index` concern SHALL expose `extract`, `add`, and `sync` workflows
The phase-1 indexing surface SHALL expose explicit extraction, add/upsert planning, and synchronization behavior as separate subcommands. `index extract` and `index add` SHALL accept repeatable `--collection <name>` and `--item <title-or-key>` selectors plus optional `--all`; they SHALL require at least one selector and resolve the union. `index add` SHALL bind work to the case-sensitive logical collection key supplied through `--into` and otherwise to the statically configured default logical collection. `index sync` SHALL resolve `--into` identically, SHALL accept the same union selectors, and without selectors SHALL synchronize every ledger-tracked target in the selected logical collection scope.

#### Scenario: Explicit extraction request
- **WHEN** the user invokes `index extract` for a selected scope
- **THEN** the application resolves the same targets used by indexing, persists successful extraction artifacts and extraction-stage state, and does not chunk, embed, or vector-upsert solely because of that command

#### Scenario: Explicit indexing request
- **WHEN** the user invokes `index add` with one or more target selectors after the later Qdrant executor is enabled
- **THEN** the application performs explicit indexing or upsert behavior for the union in the explicitly selected or configured default Qdrant collection

#### Scenario: Synchronize existing index state
- **WHEN** the user invokes `index sync` after the later Qdrant executor is enabled
- **THEN** the application synchronizes content that is already represented in local indexing state

#### Scenario: Explicit workflow has no selector
- **WHEN** the user invokes `index extract` or `index add` without `--all`, `--item`, or `--collection`
- **THEN** delivery rejects the command before target resolution

#### Scenario: Explicit workflow combines selectors
- **WHEN** the user supplies repeated `--item`, repeated `--collection`, or a mixture with `--all`
- **THEN** target resolution computes their set union and deduplicates parent items and attachment targets by stable identity

#### Scenario: Sync receives target selectors
- **WHEN** the user supplies one or more `--collection`, `--item`, or `--all` selectors to `index sync`
- **THEN** the resolver computes their union and intersects it with ledger-tracked targets in the selected logical collection scope

#### Scenario: Qdrant collection selector is omitted
- **WHEN** `index add` or `index sync` omits `--into`
- **THEN** delivery uses the statically configured default Qdrant collection

#### Scenario: Qdrant collection selector is unknown
- **WHEN** `index add` or `index sync` names a collection absent from static configuration
- **THEN** delivery returns an invalid-request error before target resolution or side effects

#### Scenario: Physical Qdrant name is not a configured logical key
- **WHEN** `--into` supplies a physical Qdrant collection name that is not also a declared logical collection key
- **THEN** delivery rejects it rather than bypassing static configuration

### Requirement: Phase-1 indexing SHALL support collection and item selectors
The phase-1 index surfaces SHALL support repeated selectors for Zotero collection names and specific Zotero parent items. Each collection name SHALL resolve to exactly one stable Zotero collection key and include all descendant collections recursively. The resolver SHALL union all selector results, deduplicate parent items by configured library plus stable item key, and deduplicate attachment targets by configured library plus parent and attachment keys. Ambiguous collection names SHALL fail without side effects.

#### Scenario: Index a collection
- **WHEN** the user invokes `index add --collection <name>`
- **THEN** the application resolves the unique collection key, traverses descendants, deduplicates parent items, and indexes all compatible PDF attachment targets

#### Scenario: Index a specific item
- **WHEN** the user invokes `index add --item <title-or-key>`
- **THEN** the application indexes or upserts the selected item

#### Scenario: Collection name is ambiguous
- **WHEN** more than one Zotero collection matches the supplied name
- **THEN** target resolution fails with guidance that the name must resolve uniquely

#### Scenario: Collection traversal reaches one item repeatedly
- **WHEN** descendant collections, multiple memberships, or overlapping selector clauses expose the same parent item more than once
- **THEN** the resolver plans that parent item once and resolves its compatible attachments once

#### Scenario: Item belongs to multiple Zotero collections
- **WHEN** one parent item belongs to several selected Zotero collections
- **THEN** its compatible attachment is one semantic target in the selected logical collection scope, while `zotero.parent_item.collections` preserves the complete current Zotero collection-membership list

#### Scenario: Item membership changes after indexing
- **WHEN** a parent item is added to or removed from a Zotero collection while its attachment identity remains stable
- **THEN** target and point identities remain stable, the complete current `zotero.parent_item.collections` payload value is rebuilt, and only vectors selecting a changed payload string are invalidated

### Requirement: `index add` SHALL support whole-library selection
The phase-1 indexing surface SHALL support a whole-library selector for explicit indexing requests. Combining `--all` with narrower selectors SHALL remain valid and SHALL produce the same deduplicated full-library target set.

#### Scenario: Index entire library
- **WHEN** the user invokes `index add --all`
- **THEN** the application indexes or upserts the full library scope

### Requirement: `index sync` SHALL default to the currently indexed scope
`index sync` SHALL select one logical collection key through `--into` or the configured default and synchronize every target represented in that logical collection's local ledger subset, including targets marked stale because its physical Qdrant collection gained a named vector or a provider payload version changed. Optional target selectors SHALL restrict reconciliation to the intersection of their union and that ledger subset. Targets outside the invocation scope SHALL be untouched and SHALL NOT be interpreted as desired deletion.

#### Scenario: Sync without selectors
- **WHEN** the user invokes `index sync` without target selectors
- **THEN** the application syncs all targets tracked in the explicitly selected or configured default Qdrant collection subset

#### Scenario: Sync one non-default Qdrant collection
- **WHEN** the user invokes `index sync --into <configured-non-default-collection>`
- **THEN** the application syncs ledger-tracked targets for that collection without mutating memberships or generations for another Qdrant collection

#### Scenario: Scoped sync excludes tracked targets
- **WHEN** target selectors restrict a sync invocation to only part of the selected collection's ledger subset
- **THEN** excluded targets remain unchanged and are not treated as absent desired memberships or removal candidates

### Requirement: Empty explicit selections SHALL produce a successful no-work plan
When a valid explicit selector union resolves no parent items, no compatible PDF attachments, or no ledger-tracked targets for a scoped sync, planning SHALL succeed with zero work and one brief warning. It SHALL NOT create ledger rows or side effects.

#### Scenario: Selected collection has no compatible PDF attachments
- **WHEN** `index extract` or `index add` resolves a valid scope with no compatible targets
- **THEN** delivery reports a successful no-work plan with a brief warning

### Requirement: Multi-target commands SHALL continue independent work and report aggregate outcome
After global configuration, selector, logical-collection, ledger, or collection-reconciliation validation succeeds, `extract`, `add`, and `sync` SHALL process independent targets even when another target has a retryable or terminal failure. A failure for one target SHALL NOT roll back a successfully committed target. Each target SHALL report one stable outcome: `applied`, `unchanged`, `skipped`, `retryable_failed`, `terminal_failed`, or `deleted`, with a stable reason code and brief message.

The aggregate status SHALL be `complete` when all executable targets succeed, `no_work` for a valid invocation with no operations, `partial` when at least one target succeeds and at least one fails, and `failed` when no target succeeds and at least one fails. Process exit status SHALL be `0` for `complete` or `no_work`, `1` for `partial` or `failed`, and Clap SHALL retain exit `2` for usage/parsing errors. Non-fatal warnings and skipped incompatible attachments SHALL not change exit `0` by themselves.

For dry-run, planned changes and `unknown_after_extraction` estimates SHALL not be failures. Any `! blocked` target SHALL make the aggregate `partial` or `failed` and exit `1`; warnings and skips remain exit `0`.

#### Scenario: One of several targets is temporarily unavailable
- **WHEN** eight targets apply and one target is retryably unavailable
- **THEN** the command continues independent work, reports eight `applied` and one `retryable_failed`, returns aggregate `partial`, and exits `1`

#### Scenario: Valid invocation produces no work
- **WHEN** the selected scope has no compatible or stale targets
- **THEN** the command reports `no_work`, may include a brief warning, and exits `0`

### Requirement: Delivery SHALL render non-mutating dry-run reports from semantic orchestration plans
Each phase-1 index workflow SHALL accept `--dry-run`. The delivery layer SHALL invoke the same semantic orchestration planning method used by execution and render its structured plan without performing extraction, cache writes, ledger writes, embedding requests, vector writes, or vector-database reads. The semantic module SHALL provide deterministic plan data but SHALL NOT own CLI rendering or dry-run output formatting.

`--dry-run` SHALL be a subcommand option on `index extract`, `index add`, and `index sync`. Repeatable selectors SHALL use repeated Clap options rather than comma-separated values. `--all` with narrower selectors SHALL be valid and redundant. `--into` SHALL be accepted only by `add` and `sync`.

The terminal renderer SHALL provide a Terraform-plan-like deterministic table with one row per planned operation. Rows SHALL be sorted by configured library, parent key, attachment key, logical collection key, and operation kind. The table SHALL use stable operation markers: `+` create/extract/embed/ingest, `~` replace payload/rechunk/re-embed/update, `-` remove active vector/delete point, `=` reuse/unchanged, and `!` blocked/unavailable. Each row SHALL expose at least operation, parent/attachment title and stable keys, logical collection, source kind, safe filename, known size, extraction/cache action, chunk count when known, named-vector work, token estimate/status when known, and reason. Secrets, raw local paths, and complete payloads SHALL NOT be rendered.

The report SHALL include a safe configuration header naming provider/chunker, selected embedding profiles, logical and physical Qdrant collection for add/sync, and whether the Qdrant/embedding stages are execution-only. It SHALL end with totals for selected targets, extraction/reuse, known chunks, payload replacements, vector additions/updates/removals, point deletions, unchanged, blocked/unavailable, embedding requests, exact/approximate token totals, and unknown-after-extraction values.

Planning SHALL represent each row as structured operation data rather than parsing rendered text. A reusable bundle MAY be rehydrated and chunked locally for exact known counts. A target requiring extraction SHALL report chunk/vector/token values as unknown until extraction. A deferred Web-binary source SHALL report source kind and known size but no path or download. Dry-run SHALL render confirmed-removal deletion intent and scoped-sync exclusions SHALL not appear as deletion rows.

#### Scenario: Dry-run extraction
- **WHEN** the user invokes `index extract` with `--dry-run`
- **THEN** the application reports a safe source descriptor containing source kind, filename, known size, selected extractor configuration, and planned extraction/cache work without exposing a raw local path or changing local state

#### Scenario: Dry-run add with a reusable artifact bundle
- **WHEN** the user invokes `index add` with `--dry-run` and a locally reusable extraction bundle exists
- **THEN** the delivery layer renders the semantic plan's in-memory provider-document/chunk results, including planned chunk count and selected source/chunker configuration, without contacting an embedding or vector service

#### Scenario: Dry-run reports synchronization collection
- **WHEN** `index add --dry-run` or `index sync --dry-run` resolves one or more targets
- **THEN** each planned target reports the explicit or default logical collection key and resolved physical Qdrant collection name that scope its ledger generation and mutations respectively

#### Scenario: Dry-run add requires extraction
- **WHEN** the user invokes `index add` with `--dry-run` for a target without a reusable extraction bundle
- **THEN** the delivery layer renders the semantic plan's planned extraction and later chunk-materialization intent plus the selected source, extractor, and chunker configurations without running extraction

#### Scenario: Dry-run has a reusable bundle
- **WHEN** planning can rehydrate and deterministically chunk a retained bundle
- **THEN** the table reports exact chunk count, named-vector operations, embedding request count, and exact or explicitly approximate local token totals without invoking an embedding backend

#### Scenario: Dry-run plans confirmed deletion
- **WHEN** authoritative source state requires deleting applied point memberships
- **THEN** the table displays explicit `-` vector/point operations and totals so the user can audit destructive intent before execution

#### Scenario: Dry-run cannot know post-extraction work
- **WHEN** a target must be extracted before chunks and embedding inputs exist
- **THEN** the extraction row is concrete while chunk, vector, and token totals are marked unknown-after-extraction rather than guessed
