## ADDED Requirements

### Requirement: Vectors SHALL support multivector and learned sparse types
`[vectors.NAME].type` SHALL also accept `multivector` and `sparse`. A multivector SHALL be stored with MaxSim comparison and no HNSW graph; a sparse vector SHALL come from its endpoint. Either SHALL fail at load when its endpoint's adapter lacks that capability, naming the vector and the adapter.

#### Scenario: ColBERT multivector
- **WHEN** a chunk-level vector has `type = "multivector"` and an endpoint with `api = "vllm"`
- **THEN** its collection stores one multivector per chunk with MaxSim comparison and `hnsw_config.m = 0`

#### Scenario: Unsupported sparse input
- **WHEN** a `sparse` vector names an endpoint with `api = "openai"`
- **THEN** loading fails, naming the vector and the adapter
