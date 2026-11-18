# Spec Delta

## ADDED Requirements

### Requirement: Zotero generation SHALL use reviewed offline inputs
The build SHALL generate the Zotero client and its HTTP mock helpers from the same validated in-memory OpenAPI document, augmented only with approved catalog/overlay source shapes. It SHALL read checked-in inputs without network access, source-tree writes, or developer-local example dependencies. Existing shared parameter and response schemas SHALL remain canonical.

#### Scenario: Client and test helpers are regenerated
- **WHEN** a clean build consumes the committed OpenAPI document, catalog snapshot, provenance, and curated overlay
- **THEN** client and HTTP mock helpers agree on the augmented field shapes and retain existing operation, parameter, and response behavior

### Requirement: Generation SHALL detect relevant input changes deterministically
Generation SHALL register the build entry point, build-support modules, schema directories, schema files, snapshot provenance, and overlays as inputs. File discovery SHALL be sorted and enumeration errors SHALL fail with context. Identical reviewed inputs SHALL produce byte-identical generated source independent of directory iteration order or fetch time.

#### Scenario: A schema is added or removed
- **WHEN** a per-type MinerU schema or a Zotero generation input is added, removed, or changed
- **THEN** the next build reruns the affected generation and does not retain stale generated accessors

#### Scenario: Repeated builds use the same inputs
- **WHEN** two clean output directories are generated from identical committed inputs
- **THEN** corresponding generated Rust files are byte-identical and contain no timestamps or environment-specific source paths

### Requirement: Source augmentation SHALL preserve approved typed data
Approved fields absent from the handwritten OpenAPI read model SHALL be added before SDK generation so typed responses retain them. Augmentation SHALL reject incompatible existing definitions rather than replace them silently. It SHALL NOT create a catch-all model-facing payload, make optional bibliographic fields universally required, or admit unapproved fields into curated records.

#### Scenario: Typed response data is separated from write data
- **WHEN** generation prepares approved read augmentation
- **THEN** it clones original ItemData as ReadItemData and redirects response Item.data to the read copy; all maintenance-added curated strings/charset, ReadRelations and operational ReadTrashFlag shapes belong only to that copy
- **AND** SDK types remain Zotero-private without raw-JSON extras or operational fields entering curated payloads

#### Scenario: A response contains an approved field missing from the old SDK
- **WHEN** the SDK decodes an item containing `DOI` or attachment `charset`
- **THEN** the value is available to the generated typed projection rather than discarded by unknown-field handling

#### Scenario: The base OpenAPI defines a conflicting type
- **WHEN** an approved overlay field conflicts with an existing source property definition
- **THEN** generation fails naming the property and conflicting inputs before emitting a client or mock surface

### Requirement: Read augmentation SHALL preserve recursive write contracts
Original ItemData, the createItems request body and its recursively reachable schemas, write Relations and ItemPatch SHALL remain unchanged by read augmentation. ReadItemData SHALL own every read-specific field addition and shape change. Existing create/PATCH serialization and relation-write limitations SHALL remain intact; no new write capability or source/payload version change SHALL result from this isolation repair.

#### Scenario: Create-body write isolation is regressed
- **WHEN** tests compare OpenAPI before and after read augmentation
- **THEN** original ItemData, createItems body and every reachable request shape, Relations and ItemPatch are recursively equal, not merely equal in top-level field names
- **AND** typed read fixtures retain approved values while existing create/PATCH bodies and curated Zotero JSON/version remain unchanged

### Requirement: SDK construction defaults SHALL be selective and empty
Generated ItemData (writes), ReadItemData (reads), Item, CollectionData and Collection SHALL support Rust Default for empty construction convenience. Optional members SHALL initialize to None or empty collections; required fields SHALL NOT invent source values. Callers SHALL supply required fixture values, including item_type and wrapper data/key/version. Default support SHALL remain limited to these five concrete DTOs, without global derives or enum defaults.

#### Scenario: A fixture supplies required values and defaults its optional members
- **WHEN** ItemData or ReadItemData is constructed with explicit item_type and otherwise Default, with any supplied fixture fields overriding their defaults
- **THEN** optional scalar members are None and collection members are empty without an explicit None/empty initializer for every field

### Requirement: Rust construction defaults SHALL preserve required wire fields
SDK Default support SHALL NOT modify OpenAPI or Schemars required fields, add Serde missing-field defaults, or relax deserialization validation. Construction convenience SHALL remain distinct from accepting incomplete source responses. Item, CollectionData and Collection callers SHALL explicitly supply required fixture values rather than treating an empty default as a valid source record.

#### Scenario: Item type is missing from source JSON
- **WHEN** the generated ItemData or ReadItemData deserializer receives JSON without required itemType after Default support is enabled
- **THEN** deserialization still fails, even though Rust callers can construct an empty default before supplying required values

#### Scenario: All five construction defaults preserve serialized and required-field behavior
- **WHEN** regression tests exercise ItemData, ReadItemData, Item, CollectionData and Collection with explicit required values plus defaults and with required source JSON fields omitted
- **THEN** serialization matches equivalent explicit empty-field construction, missing required JSON still fails, and Schemars retains required itemType/name on their respective data types
