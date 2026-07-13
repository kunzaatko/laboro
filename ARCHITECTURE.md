## Rust Architecture Guidance

The application is a single Rust binary with separate `mcp` and `index` subcommands.

- `mcp` runs the MCP server
- `index` runs the indexing pipeline
- both subcommands must reuse shared internal service layers rather than calling MCP tools internally

### Internal architecture rules

- Keep MCP handlers thin; they adapt shared services to the MCP tool surface
- Keep Zotero read/write logic in shared internal services reused by both MCP and indexing
- Treat MinerU as an external service behind a Rust integration layer
- Normalize sync and async MinerU flows to the same domain output path
- Use deterministic chunk identities
- Derive Qdrant point IDs deterministically from chunk identity
- Metadata-only Zotero changes should trigger payload resync without invalidating OCR cache when attachment bytes and OCR processing identity are unchanged

### Abstraction rules

Use traits for runtime behavior seams only:
- OCR pipeline backends
- chunkers
- storage/service adapters

Use concrete structs/enums for shared data contracts:
- provenance
- normalized OCR outputs
- SQLite indexing-state records
- Qdrant payloads
- MCP request/response models
