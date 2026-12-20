## Why

The pipeline snapshots of a real PLOS ONE paper (`src/semantic/snapshots/pipeline/`) show where chunking and enrichment go wrong on MinerU output (epic `ZoteroMCP-nb7`): front matter is chunked and enriched like body text, the title is lost, a figure inside a sentence leaves a fragment chunk, an equation loses its lead-in, an equation number in its own block splits a run, text drawn in a figure enters the flow, and element prompts give the element twice.

## What Changes

- **Front matter** (nb7.1, nb7.2): when a document opens with its title, the blocks before the first heading of the title's page, or before an abstract heading on that page, form one section without a heading path; titles in it are text. Its chunks are embedded but get no context note.
- **Unmarked continuations** (nb7.3): a text block starting lowercase continues the last paragraph when that ends without terminal punctuation or a colon.
- **Lead-ins after equations** (nb7.4): the last sentence of the text that follows an equation group introduces the next equation.
- **Equation numbers as text** (nb7.5): a text block that is only `(13a)`, right after an untagged equation, becomes its `\tag`.
- **Text inside figures** (nb7.6, partly): a block at least half inside an image or chart box of its page is left out. Panel captions are unchanged.
- **Element prompts** (nb7.7): the context window marks the element (`[Equation (4)]`) instead of repeating it.
- `CHUNKER_VERSION` 6; element prompt version 4. No configuration or payload change.

## Capabilities

### Modified Capabilities
- `semantic-point-payload`: document structure (title and front matter), element policy, equation context.
- `semantic-index-sync`: element prompts and front-matter enrichment.

## Impact

- `src/semantic/mineru/units.rs` (document normalisation, front matter, continuation and lead-in rules), `src/semantic/mineru/chunker.rs` (`Chunk::front_matter`, `Chunk::element_range`, `CHUNKER_VERSION`), `src/semantic/enrich.rs`, the pipeline and chunker snapshots, `docs/chunking.md`.
- Every attachment is re-chunked and re-embedded at the next sync; element descriptions are requested again.
