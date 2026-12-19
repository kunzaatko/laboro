## Decisions

- `dimensions` is required and always sent: OpenAI-compatible servers that support shortened embeddings (OpenAI, Ollama, vLLM) honour it, and the configured size is what the collection is created with. A server that rejects the parameter or returns another size fails loudly instead of producing a collection of an unexpected size.
- The probe request and the "dimension probes" usage group are removed; `vector_schema` takes the sizes from the configuration, so writing runs, dry runs and `index status` agree without contacting an endpoint.
- Endpoint identities change from `"dimensions": null` to the configured number for configurations that left it unset, so their cache entries and fingerprints change once.
