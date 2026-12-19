## Why

When `[embeddings.NAME].dimensions` was unset, sync sent one probe request per endpoint to learn the vector size, and a dry run fell back to the collection's size. The probe costs a request on every writing run, shows up in usage as "dimension probes", and leaves the vector size implicit in the configuration.

## What Changes

- **BREAKING:** `[embeddings.NAME].dimensions` is required (a positive integer). It is sent with every embedding request, and responses of another size are rejected.
- The dimension probe is removed; collections are created and checked against the configured sizes only.
- Endpoint identities (and so the embedding cache keys and fingerprints) carry the configured size; configurations that left it unset re-embed once.

## Capabilities

### Modified Capabilities

- `semantic-index-configuration`: `dimensions` is required.
- `semantic-index-sync`: no probe; the dry run uses the configured sizes.

## Impact

`src/config/{grammar,profiles}.rs`, `src/semantic/{embedding,qdrant,sync}.rs`, `src/delivery/{status,output,usage}.rs`, the sample configuration and the configuration docs.
