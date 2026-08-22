## Purpose

Derive a reviewable MinerU content-list schema from representative output examples while preserving the element-type distinctions required by generated Rust parsing types.

## ADDED Requirements

### Requirement: The project SHALL derive supported MinerU schemas from developer-local examples

The project SHALL provide a deterministic developer workflow that derives the supported `content_list_v2` base ("global") schema from a developer-local MinerU output-example corpus using the project's standard JSON-to-schema inference behavior. The workflow SHALL version-control ONLY the resulting base schema and every type-specific ("content part") schema artifact; the source example corpus itself is NOT versioned (it lives in git-ignored working output).

#### Scenario: Regenerate the complete output schema
- **WHEN** a developer runs the MinerU content-list schema-generation workflow against the developer-local corpus
- **THEN** it produces a valid base JSON Schema from the complete example outputs using the same quicktype JSON-to-schema behavior as the general schema-generation recipe, and only the generated schema artifacts are version-controlled

#### Scenario: Corpus input is malformed
- **WHEN** an example is not the expected page-array and block-array structure or contains a block without the required discriminator
- **THEN** schema generation fails with an actionable error and does not present incomplete output as a supported schema

### Requirement: The workflow SHALL derive one schema per observed element type
The workflow SHALL derive the distinct discriminator values from the top-level `MineruElement.type` field in the example corpus, sort them deterministically, and create one valid JSON-array input and one inferred schema artifact for every observed value. It SHALL NOT infer discriminator values from `content.type`.

#### Scenario: Element types are grouped
- **WHEN** the corpus contains content-list blocks with multiple top-level `type` values
- **THEN** every block is assigned to the schema-inference input for its matching type and each resulting schema represents only that type's observed block and content fields

#### Scenario: Regeneration order varies
- **WHEN** the same corpus files are supplied in a different filesystem order
- **THEN** discovered types, per-type artifact names, and generated schema contents remain deterministic

### Requirement: Build-time schema composition SHALL preserve discriminated element variants
Before generating Rust types, the build SHALL compose the base and per-type `content_list_v2` schemas into a single schema that represents `MineruElement` as a discriminated union. Each union variant SHALL require the top-level `type` field, constrain it to exactly one observed string value, retain the common element fields, and use the content shape inferred for that type.

#### Scenario: Generate Rust types from a composed schema
- **WHEN** the build processes the version-controlled base and per-type content-list schema artifacts
- **THEN** it applies the composition successfully before type generation and produces Rust types that distinguish the supported element variants

#### Scenario: A composed variant receives an invalid discriminator
- **WHEN** a content-list block has a missing, unknown, or mismatched top-level `type` value
- **THEN** the composed schema rejects the block rather than accepting it through a flattened optional-field content shape

### Requirement: Schema composition failures SHALL be atomic and diagnosable
The build SHALL apply the schema composition as an RFC 6902 JSON Patch to an owned in-memory schema document. If composition cannot be applied or the resulting schema cannot be consumed by the Rust type generator, the build SHALL fail with context identifying the relevant schema artifact or patch operation and SHALL NOT continue with a partially composed document.

#### Scenario: Composition patch fails
- **WHEN** a required base definition or per-type schema artifact is missing or incompatible
- **THEN** the build reports the failed composition and stops before generating provider parsing types
