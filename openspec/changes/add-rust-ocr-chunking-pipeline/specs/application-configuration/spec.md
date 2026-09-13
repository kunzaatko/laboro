## ADDED Requirements

### Requirement: One application-owned loader SHALL own configuration sources
The application SHALL load configuration through one `pub(crate)` configuration capability. Capability modules SHALL receive typed namespaced configuration or resolved runtime values and SHALL NOT parse TOML, inspect configuration CLI arguments, or read configuration environment variables independently. A generic untyped configuration map SHALL NOT be passed into runtime capabilities.

#### Scenario: MCP and index entry points start
- **WHEN** either delivery entry point constructs Zotero or semantic services
- **THEN** it invokes the same application configuration loader and passes resolved typed sub-configurations to capability constructors

### Requirement: Configuration SHALL distinguish raw typed input from resolved runtime values
The loader SHALL deserialize one strict typed root configuration by composing namespaced configuration types owned by their capabilities. This change owns loader/source policy plus Zotero, semantic provider, and storage namespaces. `add-qdrant-semantic-ingestion-retrieval` owns the concrete embedding, Qdrant, named-collection, and retrieval namespace types and namespace-local validation. The centralized loader SHALL remain the sole source reader, invoke every namespace validator/resolver, and assemble one immutable `ResolvedConfig`. Parsing/source merge, semantic validation, reference resolution, secret resolution, and runtime client construction SHALL remain distinct stages.

#### Scenario: A collection references an unknown embedding profile
- **WHEN** TOML parses successfully but a collection vector references no configured profile of the required kind
- **THEN** semantic validation fails before FastEmbed, remote embedding, SQLx, or Qdrant construction

### Requirement: Configuration sources SHALL have deterministic precedence
The application SHALL apply sources from lowest to highest precedence as built-in defaults, platform-derived defaults, one TOML file, documented allowlisted environment overrides, and explicit CLI overrides. Configuration-bearing CLI fields SHALL use optional values so an omitted CLI argument does not replace a lower-precedence value.

#### Scenario: TOML and CLI both select a Qdrant collection
- **WHEN** a command supplies an explicit `--into` value and configuration defines a default collection
- **THEN** the command value selects that invocation's collection without mutating the immutable configured default

### Requirement: Configuration-file discovery SHALL distinguish default and explicit paths
The loader SHALL use an explicitly supplied `--config <path>` when present and otherwise discover the platform-default configuration path through `directories::ProjectDirs`. An absent platform-default TOML file SHALL be accepted and built-in/platform defaults SHALL be used. An explicitly supplied missing or unreadable file SHALL fail with its path and safe source context.

#### Scenario: Default TOML does not exist
- **WHEN** no `--config` argument is supplied and the platform-default file is absent
- **THEN** loading succeeds from built-in, platform, environment, and CLI sources

#### Scenario: Explicit TOML does not exist
- **WHEN** `--config` names a missing file
- **THEN** loading fails rather than silently continuing with defaults

### Requirement: User-facing TOML structs SHALL reject unknown fields
Every user-facing raw configuration struct SHALL use strict unknown-field handling, including nested provider, profile, vector, collection, and retrieval tables. Logical profile and collection names SHALL be case-sensitive.

#### Scenario: A field name is misspelled
- **WHEN** TOML contains an unknown field such as `defualt_collection`
- **THEN** parsing fails with a path-oriented diagnostic rather than silently ignoring it

### Requirement: Unused named profiles SHALL be permitted when internally valid
Embedding, collection, and retrieval profiles MAY be configured without being selected by a current default or command. Every configured profile SHALL still pass its local field validation and every reference it contains SHALL resolve.

#### Scenario: Experimental collection is not the default
- **WHEN** a valid configured collection is not referenced by the current default or retrieval profile
- **THEN** startup accepts it and CLI `--into` may select it

### Requirement: Secrets SHALL use explicit environment-name references
TOML SHALL store environment-variable names such as `api_key_env`, never secret values. The loader SHALL resolve each required secret once into `secrecy::SecretString` during runtime resolution. Errors and diagnostics MAY include the field and environment-variable name but SHALL NOT include its value. Resolved secrets SHALL NOT be serialized or included in configuration snapshots.

#### Scenario: Referenced secret is absent
- **WHEN** an enabled backend references an unset or empty secret environment variable
- **THEN** resolution fails with the field and variable name, a redacted message, and no client construction

### Requirement: Existing Zotero environment variables SHALL be ordinary supported defaults and overrides
The centralized loader SHALL replace `ZoteroConfig::from_env`; there SHALL be no separate legacy loader or migration period. Built-in Zotero defaults SHALL remain local URL `http://localhost:23119/api/`, web URL `https://api.zotero.org`, library ID `0`, library type `users`, and default secret reference `ZOTERO_API_KEY`. `ZOTERO_LOCAL_BASE_URL`, `ZOTERO_WEB_BASE_URL`, `ZOTERO_LIBRARY_ID`, and `ZOTERO_LIBRARY_TYPE` SHALL be documented allowlisted environment overrides in the normal source-precedence pipeline. Unset or empty `ZOTERO_API_KEY` SHALL resolve as no remote API key.

#### Scenario: No TOML exists but Zotero environment is configured
- **WHEN** the platform-default TOML is absent and documented `ZOTERO_*` variables are set
- **THEN** the ordinary centralized loader produces the corresponding resolved Zotero configuration without invoking compatibility-specific code

### Requirement: Semantic configuration SHALL own logical collection defaults and references
The Qdrant change's semantic-vector namespace SHALL declare exactly one default logical collection identity. Logical collection map keys SHALL be the case-sensitive identities used by CLI `--into` and collection-scoped ledger records; each entry SHALL resolve its physical Qdrant collection name. Every vector-to-embedding and retrieval-to-collection/vector reference SHALL resolve through that namespace before runtime construction.

#### Scenario: Default collection is absent
- **WHEN** semantic indexing is configured but its default logical collection is missing or unknown
- **THEN** configuration validation fails before index planning

### Requirement: Configuration SHALL be immutable for one process lifetime
V1 SHALL load and resolve configuration once during process startup. Dynamic file watching and hot reload are outside scope; changes require process restart.

#### Scenario: TOML changes while MCP is running
- **WHEN** the configuration file changes after service construction
- **THEN** running services continue using the immutable resolved configuration until restart

### Requirement: Commands SHALL validate configuration broadly but construct only required runtime capabilities
Every command SHALL parse the complete root configuration and validate all configured local fields and cross-references, including valid unused profiles. Secret resolution and runtime construction SHALL be command-scoped. `index extract` and every `--dry-run` SHALL NOT resolve embedding/Qdrant secrets, initialize FastEmbed, connect to Qdrant, or construct remote embedding clients. `index add` and `index sync` execution SHALL resolve and construct only the selected collection's provider, embedding, SQLx, and Qdrant dependencies. `mcp` SHALL construct Zotero delivery and semantic-search services from resolved configuration but MAY defer Qdrant connection and FastEmbed model initialization until the semantic tool is invoked.

#### Scenario: Extraction dry-run has invalid remote credentials
- **WHEN** static profile references are valid but a remote embedding secret is absent and the user invokes `index extract --dry-run`
- **THEN** planning succeeds without resolving that secret or constructing the remote embedding backend

#### Scenario: Add execution selects a remote embedding profile
- **WHEN** `index add` executes for a collection whose vector references a remote backend
- **THEN** the loader resolves only that required backend secret and runtime construction fails safely if it is absent

#### Scenario: Unused profile is structurally invalid
- **WHEN** an unused configured profile contains an unknown field or unresolved profile reference
- **THEN** startup validation fails even though no client for that profile would have been constructed

### Requirement: Configuration errors SHALL be structured and redacted
Internal configuration errors SHALL distinguish source read, TOML parse, unknown/invalid field, missing secret reference, unknown profile/collection reference, and invalid cross-field configuration. Delivery SHALL add command context without exposing credentials, complete resolved configuration, or raw dependency objects.

#### Scenario: Diagnostics are formatted
- **WHEN** a configuration error includes a secret-bearing backend
- **THEN** tests confirm that no resolved secret value appears in `Display`, `Debug`, tracing fields, or serialized error output
