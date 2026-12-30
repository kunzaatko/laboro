# Changelog

## [0.27.0](https://github.com/kunzaatko/laboro/compare/v0.26.0...v0.27.0) - 2026-12-30

### Features
- *(mcp)* [**breaking**] Items once per search, page-aware reads, figures and slimmer schemas by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* [**breaking**] Leaner results, collection names, concise hits and URI reads by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Archive mcp-call-economy by [@kunzaatko](https://github.com/kunzaatko)
- Archive tool-annotations and mcp-surface-polish by [@kunzaatko](https://github.com/kunzaatko)

## [0.26.0](https://github.com/kunzaatko/laboro/compare/v0.25.0...v0.26.0) - 2026-12-29

### Features
- *(mcp)* Annotate every tool with a title and the MCP behaviour hints by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Archive sync-row-format, extract-row-format, finished-lanes, image-byte-limit by [@kunzaatko](https://github.com/kunzaatko)

## [0.25.0](https://github.com/kunzaatko/laboro/compare/v0.24.1...v0.25.0) - 2026-12-24

### Features
- *(embedding)* Max_image_bytes bounds the decoded image bytes of a request by [@kunzaatko](https://github.com/kunzaatko)

### Bug Fixes
- *(mineru)* Lift the server's one-hour per-file limit in the recipes and name it when it fires by [@kunzaatko](https://github.com/kunzaatko)

### Build and CI
- *(mineru)* Update pinned server version to 4.5.0 by [@kunzaatko](https://github.com/kunzaatko)

### Maintenance
- Use then_some where clippy 1.101 flags lazy evaluation by [@kunzaatko](https://github.com/kunzaatko)

## [0.24.1](https://github.com/kunzaatko/laboro/compare/v0.24.0...v0.24.1) - 2026-12-23

### Bug Fixes
- *(output)* Fit eval queries to the terminal and drop zero cache counts from sync rows by [@kunzaatko](https://github.com/kunzaatko)
- *(ci)* Configure Rust 1.94 through stable action by [@kunzaatko](https://github.com/kunzaatko)
- *(extract)* Rows in the columns of index sync by [@kunzaatko](https://github.com/kunzaatko)

### Documentation
- Banner-styled recordings, eval and usage recordings, linked diagrams by [@kunzaatko](https://github.com/kunzaatko)

## [0.24.0](https://github.com/kunzaatko/laboro/compare/v0.23.0...v0.24.0) - 2026-12-23

### Features
- *(progress)* Show how long a finished stage took by [@kunzaatko](https://github.com/kunzaatko)

### Bug Fixes
- *(sync)* One row layout and re-index reasons by [@kunzaatko](https://github.com/kunzaatko)

### Refactoring
- Share Zotero test fixtures, file upload and add/remove merge by [@kunzaatko](https://github.com/kunzaatko)

### Documentation
- VHS recordings of the main commands by [@kunzaatko](https://github.com/kunzaatko)
- Setup overview page, narrow diagrams, key tables and tabs by [@kunzaatko](https://github.com/kunzaatko)

## [0.23.0](https://github.com/kunzaatko/laboro/compare/v0.22.1...v0.23.0) - 2026-12-22

### Features
- *(mcp)* Log tool calls and resource reads on request by [@kunzaatko](https://github.com/kunzaatko)

### Refactoring
- *(mcp)* Write call log arguments and results as nested JSON by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* [**breaking**] Write tools take no versions by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Archive mcp-call-log by [@kunzaatko](https://github.com/kunzaatko)
- Archive write-versions by [@kunzaatko](https://github.com/kunzaatko)

### Documentation
- *(mcp)* Ask agents to review translated metadata by [@kunzaatko](https://github.com/kunzaatko)

## [0.22.1](https://github.com/kunzaatko/laboro/compare/v0.22.0...v0.22.1) - 2026-12-21

### Features
- *(cli)* Describe retrieval profiles in completions by [@kunzaatko](https://github.com/kunzaatko)

## [0.22.0](https://github.com/kunzaatko/laboro/compare/v0.21.2...v0.22.0) - 2026-12-21

### Features
- *(cli)* Complete tags and file paths by [@kunzaatko](https://github.com/kunzaatko)
- *(cli)* Complete items, collections, indexes and profiles by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Archive library-completions by [@kunzaatko](https://github.com/kunzaatko)

## [0.21.2](https://github.com/kunzaatko/laboro/compare/v0.21.1...v0.21.2) - 2026-12-21

### Features
- *(sync)* Defer re-indexing that needs model requests until --update by [@kunzaatko](https://github.com/kunzaatko)

### Bug Fixes
- *(status)* Report image tokens and cost-only usage by [@kunzaatko](https://github.com/kunzaatko)

### Refactoring
- [**breaking**] Remove index migrate by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Archive deferred-updates, remove-migrate and image-token-reporting by [@kunzaatko](https://github.com/kunzaatko)
- Propose deferred-updates by [@kunzaatko](https://github.com/kunzaatko)

## [0.21.1](https://github.com/kunzaatko/laboro/compare/v0.21.0...v0.21.1) - 2026-12-21

### Features
- *(output)* Readable secondary text on light terminals by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Archive light-background by [@kunzaatko](https://github.com/kunzaatko)

## [0.21.0](https://github.com/kunzaatko/laboro/compare/v0.20.0...v0.21.0) - 2026-12-21

### Features
- *(chunker)* Take an element's preceding text from its section's blocks by [@kunzaatko](https://github.com/kunzaatko)
- *(status)* Estimate only what the caches lack by [@kunzaatko](https://github.com/kunzaatko)
- *(enrich)* [**breaking**] Enrichment inputs independent of chunk sizes by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Archive stable-enrichment by [@kunzaatko](https://github.com/kunzaatko)
- Propose stable-enrichment by [@kunzaatko](https://github.com/kunzaatko)
- Archive the finished changes since v0.19.0 by [@kunzaatko](https://github.com/kunzaatko)

## [0.20.0](https://github.com/kunzaatko/laboro/compare/v0.19.1...v0.20.0) - 2026-12-21

### Features
- *(mcp)* Scope the server to collections by [@kunzaatko](https://github.com/kunzaatko)
- *(index)* Exclusion tag and index state tags by [@kunzaatko](https://github.com/kunzaatko)

### Bug Fixes
- *(mcp)* List a collection's tags through its items by [@kunzaatko](https://github.com/kunzaatko)
- *(zotero)* Send empty tag, collection and creator lists in item patches by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Archive index-tags by [@kunzaatko](https://github.com/kunzaatko)
- Archive mcp-scope by [@kunzaatko](https://github.com/kunzaatko)
- Propose mcp-scope by [@kunzaatko](https://github.com/kunzaatko)
- Propose index-tags by [@kunzaatko](https://github.com/kunzaatko)

## [0.19.1](https://github.com/kunzaatko/laboro/compare/v0.19.0...v0.19.1) - 2026-12-21

### Features
- *(index)* List every removal and link the Qdrant dashboard by [@kunzaatko](https://github.com/kunzaatko)

## [0.19.0](https://github.com/kunzaatko/laboro/compare/v0.18.3...v0.19.0) - 2026-12-21

### Features
- *(cli)* Print search hits as readable blocks by [@kunzaatko](https://github.com/kunzaatko)
- *(cli)* Print URLs as clickable terminal hyperlinks by [@kunzaatko](https://github.com/kunzaatko)

### Bug Fixes
- *(index)* Remove trashed items in every sync by [@kunzaatko](https://github.com/kunzaatko)
- *(zotero)* Move and detach attachments reliably by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Back off on rate limits and report tool failures honestly by [@kunzaatko](https://github.com/kunzaatko)

### Documentation
- *(getting-started)* Remove zotero-mcp upgrade guidance by [@kunzaatko](https://github.com/kunzaatko)

## [0.18.3](https://github.com/kunzaatko/laboro/compare/v0.18.2...v0.18.3) - 2026-12-20

### Features
- *(item)* Count applied, partial, declined and remaining items in the review by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Return tool results as structured content with output schemas by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Archive structured-tool-output by [@kunzaatko](https://github.com/kunzaatko)

## [0.18.2](https://github.com/kunzaatko/laboro/compare/v0.18.1...v0.18.2) - 2026-12-20

### Bug Fixes
- *(embeddings)* Keep image requests within max_image_pixels by [@kunzaatko](https://github.com/kunzaatko)

## [0.18.1](https://github.com/kunzaatko/laboro/compare/v0.18.0...v0.18.1) - 2026-12-20

### Bug Fixes
- *(progress)* Every run reaches an overall estimate by [@kunzaatko](https://github.com/kunzaatko)

### Documentation
- Put the name and tagline in the banner and round its corners by [@kunzaatko](https://github.com/kunzaatko)
- Widen the banner to the page width by [@kunzaatko](https://github.com/kunzaatko)
- Add the Laboro logo and banner by [@kunzaatko](https://github.com/kunzaatko)

### Build and CI
- *(release)* Push the Homebrew formula once, normalized by [@kunzaatko](https://github.com/kunzaatko)

## [0.18.0](https://github.com/kunzaatko/laboro/compare/v0.17.0...v0.18.0) - 2026-12-20

### Features
- *(progress)* Mark whether each stage has work in hand by [@kunzaatko](https://github.com/kunzaatko)

### Bug Fixes
- *(enrichment)* Bound answers and chunk texts by [@kunzaatko](https://github.com/kunzaatko)
- *(progress)* Queue a document's embedding total before its first request by [@kunzaatko](https://github.com/kunzaatko)
- *(progress)* Leave cache hits out of the time per request by [@kunzaatko](https://github.com/kunzaatko)

## [0.17.0](https://github.com/kunzaatko/laboro/compare/v0.16.0...v0.17.0) - 2026-12-20

### Features
- *(embeddings)* Max_image_pixels skips images over a provider's limit by [@kunzaatko](https://github.com/kunzaatko)

## [0.16.0](https://github.com/kunzaatko/laboro/compare/v0.15.0...v0.16.0) - 2026-12-20

### Features
- *(cache)* Key caches and fingerprints by model, not provider by [@kunzaatko](https://github.com/kunzaatko)
- *(config)* Model = { id, cache_as } shares caches across names and providers by [@kunzaatko](https://github.com/kunzaatko)

## [0.15.0](https://github.com/kunzaatko/laboro/compare/v0.14.0...v0.15.0) - 2026-12-20

### Features
- *(enrich)* Review each item with item enrich --apply --interactive by [@kunzaatko](https://github.com/kunzaatko)
- *(progress)* Show each stage's cost so far by [@kunzaatko](https://github.com/kunzaatko)
- *(progress)* Show each stage's average rate by [@kunzaatko](https://github.com/kunzaatko)

### Bug Fixes
- *(progress)* Time enrichment and embedding over the whole run by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Propose interactive-enrich by [@kunzaatko](https://github.com/kunzaatko)

## [0.14.0](https://github.com/kunzaatko/laboro/compare/v0.13.1...v0.14.0) - 2026-12-20

### Features
- *(chunker)* Place figures and tables in the chunk that mentions them by [@kunzaatko](https://github.com/kunzaatko)
- *(chunker)* Keep front matter together and out of context notes by [@kunzaatko](https://github.com/kunzaatko)

### Bug Fixes
- *(enrich)* Keep element prompt windows inside their section by [@kunzaatko](https://github.com/kunzaatko)
- *(payload)* Keep a preprint's repository and archive ID by [@kunzaatko](https://github.com/kunzaatko)
- *(chunker)* Give spanned table cells once and take the column header after group rows by [@kunzaatko](https://github.com/kunzaatko)
- *(enrich)* Give an element once in its description prompt by [@kunzaatko](https://github.com/kunzaatko)
- *(chunker)* Keep an equation's lead-in when it follows another equation by [@kunzaatko](https://github.com/kunzaatko)
- *(chunker)* Join a sentence MinerU split at a float or page break by [@kunzaatko](https://github.com/kunzaatko)
- *(chunker)* Leave out text drawn inside a figure by [@kunzaatko](https://github.com/kunzaatko)
- *(chunker)* Tag an equation with the number MinerU split off as text by [@kunzaatko](https://github.com/kunzaatko)

### Documentation
- Describe the chunking fixes from the pipeline snapshots by [@kunzaatko](https://github.com/kunzaatko)
- *(config)* Tidy the sample configuration by [@kunzaatko](https://github.com/kunzaatko)

### Tests
- *(semantic)* Update the table paper's snapshots for the chunking fixes by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Add a pipeline snapshot paper with tables by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Add pipeline snapshots of one paper by [@kunzaatko](https://github.com/kunzaatko)

### Maintenance
- *(deps)* Bump actions/checkout from 4 to 7 by [@dependabot[bot]](https://github.com/dependabot[bot])
- *(deps)* Bump rmcp from 3.14.0 to 3.15.0 in the cargo group by [@dependabot[bot]](https://github.com/dependabot[bot])

## [0.13.1](https://github.com/kunzaatko/laboro/compare/v0.13.0...v0.13.1) - 2026-12-20

### Build and CI
- *(dist)* Build only the laboro package in releases by [@kunzaatko](https://github.com/kunzaatko)

## [0.13.0](https://github.com/kunzaatko/laboro/compare/v0.12.0...v0.13.0) - 2026-12-20

### Features
- *(mcp)* [**breaking**] Drop or reject read options Zotero cannot apply by [@kunzaatko](https://github.com/kunzaatko)
- *(cli)* Brief help, more --json, usage errors exit 2, generated reference by [@kunzaatko](https://github.com/kunzaatko)
- *(config)* Name the release and replacement of removed keys; add config check by [@kunzaatko](https://github.com/kunzaatko)
- *(cli)* Add --version, --verbose, --quiet and --color by [@kunzaatko](https://github.com/kunzaatko)

### Bug Fixes
- *(zotero)* Compile the test-support driver helpers only with that feature by [@kunzaatko](https://github.com/kunzaatko)
- *(config)* Print the cause of a read or parse error once by [@kunzaatko](https://github.com/kunzaatko)

### Refactoring
- *(zotero)* Slim the indexing source and read services to what is used by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Archive cli-global-options, cli-surface, config-check and honour-read-options by [@kunzaatko](https://github.com/kunzaatko)
- Propose cli-surface by [@kunzaatko](https://github.com/kunzaatko)
- Archive search-filters and hierarchical-points by [@kunzaatko](https://github.com/kunzaatko)

### Documentation
- Add a troubleshooting page and mention config check by [@kunzaatko](https://github.com/kunzaatko)

### Build and CI
- Add cargo-deny, Dependabot and a pull request template by [@kunzaatko](https://github.com/kunzaatko)
- Run lint and unit tests on pushes to trunk by [@kunzaatko](https://github.com/kunzaatko)

### Maintenance
- *(github)* Add bug report and feature request issue forms by [@kunzaatko](https://github.com/kunzaatko)

### Spec
- Propose config-check by [@kunzaatko](https://github.com/kunzaatko)

## [0.12.0](https://github.com/kunzaatko/laboro/compare/v0.11.0...v0.12.0) - 2026-12-20

### Features
- *(semantic)* Bare dates in date_added ranges and a truncated flag on facets by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Figure image vectors by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* [**breaking**] Enrichment per target with named chat models by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Reranker api `tei` and OpenRouter rerank usage by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* [**breaking**] Qdrant-structured search filters over named fields, and facets by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Group element matches under their chunks by [@kunzaatko](https://github.com/kunzaatko)
- *(eval)* Graded relevant passages, element share and dev/test splits by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Element and page points by [@kunzaatko](https://github.com/kunzaatko)

### Bug Fixes
- *(index)* Rebuild only the selection by [@kunzaatko](https://github.com/kunzaatko)
- *(translation)* Fill fields of another item type through their base field by [@kunzaatko](https://github.com/kunzaatko)
- *(usage)* Show image-only embedding tokens without a zero text count by [@kunzaatko](https://github.com/kunzaatko)

### Refactoring
- *(search)* [**breaking**] Remove group_by_item by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Move page points to their own change by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Archive rebuild-selection by [@kunzaatko](https://github.com/kunzaatko)
- Mark rebuild-selection tasks done by [@kunzaatko](https://github.com/kunzaatko)
- Add rebuild-selection change by [@kunzaatko](https://github.com/kunzaatko)
- Hierarchical-points: rerank, enrichment per target and image vectors as built and measured by [@kunzaatko](https://github.com/kunzaatko)
- Propose search-filters by [@kunzaatko](https://github.com/kunzaatko)
- Hierarchical-points: grouped search as built and phase 3 results by [@kunzaatko](https://github.com/kunzaatko)
- Hierarchical-points: reasoning effort and the measured providers by [@kunzaatko](https://github.com/kunzaatko)
- Hierarchical-points: image-token price and measured models by [@kunzaatko](https://github.com/kunzaatko)
- Hierarchical-points: design of the chunk hierarchy, enrichment per target and evaluation set by [@kunzaatko](https://github.com/kunzaatko)
- Split multimodal-vectors into hierarchical-points, multivector-rescoring and page-points by [@kunzaatko](https://github.com/kunzaatko)
- Multimodal-vectors: tick the adapter verification by [@kunzaatko](https://github.com/kunzaatko)
- Record phase 1 and page text points of multimodal-vectors by [@kunzaatko](https://github.com/kunzaatko)
- Multimodal-vectors: add the vllm adapter by [@kunzaatko](https://github.com/kunzaatko)
- Multimodal-vectors: verified adapter table and page rendering options by [@kunzaatko](https://github.com/kunzaatko)

### Documentation
- *(config)* Fold element descriptions into the chunk vector and recommend a Cohere-reranked profile by [@kunzaatko](https://github.com/kunzaatko)
- Search filters and facets; search-filters tasks, decisions and live check by [@kunzaatko](https://github.com/kunzaatko)
- Drop the element and page profile examples by [@kunzaatko](https://github.com/kunzaatko)
- Element and page points, their profiles and measurement by [@kunzaatko](https://github.com/kunzaatko)

## [0.11.0](https://github.com/kunzaatko/laboro/compare/v0.10.0...v0.11.0) - 2026-12-19

### Features
- *(mineru)* [**breaking**] End the run when MinerU stops answering; per-page parse timeout by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* [**breaking**] Read documents in layers with zotero_read_document by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Outline an extraction over MinerU's Markdown by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* [**breaking**] Remove the ping tool by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* [**breaking**] Summarize items in search results and zotero_get_items by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* [**breaking**] Page search and tags by offset, list collections as one tree by [@kunzaatko](https://github.com/kunzaatko)
- *(progress)* Mark the live display's time left as an estimate by [@kunzaatko](https://github.com/kunzaatko)
- *(progress)* Extraction phases and estimates from measured phases by [@kunzaatko](https://github.com/kunzaatko)
- *(mineru)* Generate the MinerU client from the server's OpenAPI document by [@kunzaatko](https://github.com/kunzaatko)
- Git-like plan rows, level-marked log lines, ≈ for estimates, collection sizes in status by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Serve MCP Streamable HTTP on loopback addresses by [@kunzaatko](https://github.com/kunzaatko)
- *(config)* [**breaking**] Prices as one `price` table per endpoint by [@kunzaatko](https://github.com/kunzaatko)

### Bug Fixes
- *(progress)* No extraction estimate while a document parses past its measure by [@kunzaatko](https://github.com/kunzaatko)

### Refactoring
- *(config)* Drop the hint for former price keys by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Archive price-tables, mcp-http-transport, output-polish, mineru-client-and-phases and mcp-tool-ergonomics by [@kunzaatko](https://github.com/kunzaatko)
- Add dead-server, retry and parse-timeout decisions to mineru-client-and-phases by [@kunzaatko](https://github.com/kunzaatko)
- Propose mcp-tool-ergonomics by [@kunzaatko](https://github.com/kunzaatko)
- Propose mineru-client-and-phases by [@kunzaatko](https://github.com/kunzaatko)
- Propose output-polish by [@kunzaatko](https://github.com/kunzaatko)
- Propose mcp-http-transport by [@kunzaatko](https://github.com/kunzaatko)
- Propose price-tables by [@kunzaatko](https://github.com/kunzaatko)

### Documentation
- *(architecture)* The meter's extraction timeline and the MinerU phase events by [@kunzaatko](https://github.com/kunzaatko)
- MinerU phases and estimates, server concurrency in the recipes by [@kunzaatko](https://github.com/kunzaatko)

### Maintenance
- *(git)* Ignore TODO.md by [@kunzaatko](https://github.com/kunzaatko)

## [0.10.0](https://github.com/kunzaatko/laboro/compare/v0.9.0...v0.10.0) - 2026-12-19

### Features
- [**breaking**] Require embedding dimensions; measure each embedding endpoint; redraw every 100 ms by [@kunzaatko](https://github.com/kunzaatko)
- *(progress)* Stage bars with working-time estimates, a pipeline time left and item lines by [@kunzaatko](https://github.com/kunzaatko)
- *(cli)* Fit item list to the terminal by [@kunzaatko](https://github.com/kunzaatko)
- *(zotero)* Select items by citation key by [@kunzaatko](https://github.com/kunzaatko)
- *(zotero)* Name every Zotero item field in the read item schema by [@kunzaatko](https://github.com/kunzaatko)
- *(progress)* Show only measured progress; a spinner names the step of a single document by [@kunzaatko](https://github.com/kunzaatko)
- *(progress)* Advance pages within a document by stage-weighted progress by [@kunzaatko](https://github.com/kunzaatko)
- *(progress)* Report MinerU parsing and the stages each target runs by [@kunzaatko](https://github.com/kunzaatko)
- *(eval)* Measure abstention with `answer = false` queries by [@kunzaatko](https://github.com/kunzaatko)
- *(usage)* Record and price cached and cache-write prompt tokens by [@kunzaatko](https://github.com/kunzaatko)
- *(search)* Relevance thresholds and weighted RRF for retrieval profiles by [@kunzaatko](https://github.com/kunzaatko)

### Bug Fixes
- *(progress)* Compute time left without a panicking Duration multiply by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Archive retrieval-tuning, item-list-layout-and-citation-keys, required-embedding-dimensions and stage-weighted-progress by [@kunzaatko](https://github.com/kunzaatko)
- Record stage-weighted-progress implementation notes and complete its tasks by [@kunzaatko](https://github.com/kunzaatko)
- Tick item-list-layout-and-citation-keys tasks; record implementation notes by [@kunzaatko](https://github.com/kunzaatko)
- Rework stage-weighted-progress into a stage and item view; propose item-list-layout-and-citation-keys by [@kunzaatko](https://github.com/kunzaatko)
- Record MinerU task status findings and complete stage-weighted-progress tasks by [@kunzaatko](https://github.com/kunzaatko)
- Propose retrieval-tuning and stage-weighted-progress by [@kunzaatko](https://github.com/kunzaatko)

### Documentation
- Describe the stage bars, item lines and time-left estimates by [@kunzaatko](https://github.com/kunzaatko)
- List layout and citation key selectors by [@kunzaatko](https://github.com/kunzaatko)
- Explain how indexing progress and time left are estimated by [@kunzaatko](https://github.com/kunzaatko)
- Relevance thresholds, weighted RRF, cache prices and abstention eval by [@kunzaatko](https://github.com/kunzaatko)

### Maintenance
- *(git)* Ignore the asciinema cast files by [@kunzaatko](https://github.com/kunzaatko)

## [0.9.0](https://github.com/kunzaatko/laboro/compare/v0.8.0...v0.9.0) - 2026-12-18

### Features
- *(zotero)* Write through the local API first by [@kunzaatko](https://github.com/kunzaatko)

### Bug Fixes
- *(zotero)* Trash_item and trash_attachment move items to Zotero's trash by [@kunzaatko](https://github.com/kunzaatko)
- *(zotero)* Honour Backoff and Retry-After on every response by [@kunzaatko](https://github.com/kunzaatko)

### Refactoring
- *(chunker)* Check regex patterns at compile time with lazy-regex by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Archive local-first-writes by [@kunzaatko](https://github.com/kunzaatko)

### Documentation
- Document local-first writes by [@kunzaatko](https://github.com/kunzaatko)

### Tests
- *(mcp)* Pin the write-result and item-bundle wire format with snapshots by [@kunzaatko](https://github.com/kunzaatko)
- Drop tests that restate constants and policies by [@kunzaatko](https://github.com/kunzaatko)
- *(integration)* Run the write tests through the local API by [@kunzaatko](https://github.com/kunzaatko)

### Build and CI
- *(changelog)* Group OpenSpec commits under Specifications by [@kunzaatko](https://github.com/kunzaatko)
- *(changelog)* End each release with a blank line; skip merge and release commits by [@kunzaatko](https://github.com/kunzaatko)

## [0.8.0](https://github.com/kunzaatko/laboro/compare/v0.7.0...v0.8.0) - 2026-12-18

### Features
- *(cli)* Readable numbers and styled output; drop the currency setting by [@kunzaatko](https://github.com/kunzaatko)
- *(status)* Report index cost and estimate the rest by pages by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Record model usage per point, log spend and report it by [@kunzaatko](https://github.com/kunzaatko)

### Bug Fixes
- *(sync)* Check MinerU before a rebuild empties the collections by [@kunzaatko](https://github.com/kunzaatko)
- *(cli)* Pluralise spend and cost lines and report a sync that spent nothing by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Local-first-writes prerequisite met (metadata-translation archived) by [@kunzaatko](https://github.com/kunzaatko)
- Write the purposes left as placeholders by archives by [@kunzaatko](https://github.com/kunzaatko)
- Archive usage-costs and readable-output by [@kunzaatko](https://github.com/kunzaatko)
- Usage-costs in US dollars without --command; propose readable-output by [@kunzaatko](https://github.com/kunzaatko)
- Record usage-costs implementation decisions and tick tasks by [@kunzaatko](https://github.com/kunzaatko)
- Propose usage-costs (model usage, prices, usage log, index cost estimate) by [@kunzaatko](https://github.com/kunzaatko)
- Archive zotero-desktop-links, embedding-profiles and retrieval-profiles by [@kunzaatko](https://github.com/kunzaatko)

### Documentation
- Document prices, spend, index cost estimates and the usage log by [@kunzaatko](https://github.com/kunzaatko)

## [0.7.0](https://github.com/kunzaatko/laboro/compare/v0.6.1...v0.7.0) - 2026-12-18

### Features
- *(semantic)* [**breaking**] Embedding and retrieval profiles by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Zotero desktop links in points and hits; laboro:// resources by [@kunzaatko](https://github.com/kunzaatko)

### Bug Fixes
- *(semantic)* Score document hits of attachment-keyed eval queries by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Zotero-desktop-links: page links verified in Zotero 10 by [@kunzaatko](https://github.com/kunzaatko)
- Record profile implementation decisions and results by [@kunzaatko](https://github.com/kunzaatko)
- Archive metadata-translation, item-list and batched-zotero-reads by [@kunzaatko](https://github.com/kunzaatko)
- Plan desktop links, embedding and retrieval profiles, multimodal vectors by [@kunzaatko](https://github.com/kunzaatko)

### Documentation
- Embedding and retrieval profiles by [@kunzaatko](https://github.com/kunzaatko)

## [0.6.1](https://github.com/kunzaatko/laboro/compare/v0.6.0...v0.6.1) - 2026-12-18

### Bug Fixes
- *(just)* fix(just): build the translation server from source on non-arm64 hosts by [@kunzaatko](https://github.com/kunzaatko) in [#7](https://github.com/kunzaatko/laboro/pull/7)

### Performance
- *(zotero)* perf(zotero): batched zotero reads by [@kunzaatko](https://github.com/kunzaatko) in [#8](https://github.com/kunzaatko/laboro/pull/8)

## [0.6.0](https://github.com/kunzaatko/laboro/compare/v0.5.0...v0.6.0) - 2026-12-17

### Features
- *(cli)* Item list, list values for --item and --collection, collections by key by [@kunzaatko](https://github.com/kunzaatko)

## [0.5.0](https://github.com/kunzaatko/laboro/compare/v0.4.0...v0.5.0) - 2026-12-17

### Features
- *(translation)* Open-access PDFs and local-first writes by [@kunzaatko](https://github.com/kunzaatko)
- *(zotero)* Local authorisation endpoint and local write path by [@kunzaatko](https://github.com/kunzaatko)
- Zotero_lookup_identifier, zotero_enrich_items and laboro item add|enrich by [@kunzaatko](https://github.com/kunzaatko)
- *(config)* [translator] namespace by [@kunzaatko](https://github.com/kunzaatko)
- *(zotero)* Metadata translation domain, translator client and cache by [@kunzaatko](https://github.com/kunzaatko)

### Bug Fixes
- *(zotero)* Drop the trailing slash of SDK base URLs by [@kunzaatko](https://github.com/kunzaatko)
- *(translation)* Expire cached not-found answers after an hour by [@kunzaatko](https://github.com/kunzaatko)
- *(zotero)* Accept the 204 that registers an upload by [@kunzaatko](https://github.com/kunzaatko)
- *(zotero)* Keep type-specific item fields by [@kunzaatko](https://github.com/kunzaatko)

### Refactoring
- *(cache)* Share the atomic cache-file writer by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Record PDFs, local writes and the deviations of metadata-translation by [@kunzaatko](https://github.com/kunzaatko)
- Local-first-writes: backend override on the command line only by [@kunzaatko](https://github.com/kunzaatko)
- Local-first-writes: per-call backend override and web API backoff by [@kunzaatko](https://github.com/kunzaatko)
- Propose local-first-writes (Zotero 10 local API writes, web fallback) by [@kunzaatko](https://github.com/kunzaatko)
- Propose metadata-translation (add by identifier, enrich from the translation server) by [@kunzaatko](https://github.com/kunzaatko)

### Documentation
- Adding and enriching items by [@kunzaatko](https://github.com/kunzaatko)
- *(readme)* Add badges by [@kunzaatko](https://github.com/kunzaatko)

### Build and CI
- *(translator)* Build the translation server from source by [@kunzaatko](https://github.com/kunzaatko)
- *(just)* Translation server in the services pod by [@kunzaatko](https://github.com/kunzaatko)

## [0.4.0](https://github.com/kunzaatko/laboro/compare/v0.3.0...v0.4.0) - 2026-12-17

### Features
- *(index)* Concurrent pipeline with page-weighted progress by [@kunzaatko](https://github.com/kunzaatko)
- *(config)* LABORO_CONFIG_DIR, LABORO_CACHE_DIR and concurrency keys by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Archive remote-indexing by [@kunzaatko](https://github.com/kunzaatko)
- Remote-indexing: tidy task list by [@kunzaatko](https://github.com/kunzaatko)
- Remote-indexing: show planning steps and plan concurrently by [@kunzaatko](https://github.com/kunzaatko)
- Propose remote-indexing (env directory overrides, concurrent pipeline, page-weighted progress) by [@kunzaatko](https://github.com/kunzaatko)

### Documentation
- *(indexing)* Concurrency and the multi-stage progress display by [@kunzaatko](https://github.com/kunzaatko)
- *(benchmarks)* Retrieval by MinerU tier by [@kunzaatko](https://github.com/kunzaatko)
- *(readme)* Move usage documentation to the site by [@kunzaatko](https://github.com/kunzaatko)
- Point AGENTS.md and CONTRIBUTING.md at the documentation site by [@kunzaatko](https://github.com/kunzaatko)
- Add the Zensical documentation site by [@kunzaatko](https://github.com/kunzaatko)

### Build and CI
- *(docs)* Build the site and deploy it to GitHub Pages by [@kunzaatko](https://github.com/kunzaatko)
- *(just)* Add docs and docs-build recipes by [@kunzaatko](https://github.com/kunzaatko)

## [0.3.0](https://github.com/kunzaatko/laboro/compare/v0.2.0...v0.3.0) - 2026-12-16

### Features
- *(cli)* Add index status and terminal progress output by [@kunzaatko](https://github.com/kunzaatko)
- *(qdrant)* Report the server version and collection state by [@kunzaatko](https://github.com/kunzaatko)
- *(cli)* Add config init and config path by [@kunzaatko](https://github.com/kunzaatko)

### Bug Fixes
- *(zotero)* Cloak API keys to a three-character prefix by [@kunzaatko](https://github.com/kunzaatko)

### Refactoring
- [**breaking**] Rename the application to laboro and discover config in ~/.config by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Archive laboro-cli by [@kunzaatko](https://github.com/kunzaatko)
- Propose laboro-cli (rename, config discovery, status, progress output) by [@kunzaatko](https://github.com/kunzaatko)

### Documentation
- *(readme)* Add the About the name section by [@kunzaatko](https://github.com/kunzaatko)
- Describe index status and the progress output by [@kunzaatko](https://github.com/kunzaatko)
- *(architecture)* Draw the data flow and layering diagrams in Mermaid by [@kunzaatko](https://github.com/kunzaatko)

### Build and CI
- *(release)* Grant the crates.io job only contents: read by [@kunzaatko](https://github.com/kunzaatko)
- *(dev)* Run Qdrant and MinerU in one Podman pod by [@kunzaatko](https://github.com/kunzaatko)
- *(release)* Publish the crate to crates.io from a dist publish job by [@kunzaatko](https://github.com/kunzaatko)

### Maintenance
- *(just)* Remove the unused gen-schema recipe by [@kunzaatko](https://github.com/kunzaatko)

## [0.2.0](https://github.com/kunzaatko/laboro/compare/v0.1.0...v0.2.0) - 2026-12-16

### Features
- *(cli)* Add shell completion support for Homebrew by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Per-call search mode for zotero_semantic_search by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* BM25 keyword index and keyword and hybrid search by [@kunzaatko](https://github.com/kunzaatko)

### Bug Fixes
- *(semantic)* Retry transient enrichment failures and name timeouts by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Archive hybrid-search by [@kunzaatko](https://github.com/kunzaatko)
- Record hybrid search eval and keep hybrid RRF as the default by [@kunzaatko](https://github.com/kunzaatko)
- Propose hybrid-search (BM25 text index fused with dense retrieval) by [@kunzaatko](https://github.com/kunzaatko)

### Documentation
- *(readme)* Record enrichment variants under hybrid search by [@kunzaatko](https://github.com/kunzaatko)
- Describe search modes and the BM25 index by [@kunzaatko](https://github.com/kunzaatko)

### Tests
- Split tests into ci, default and gate nextest profiles by [@kunzaatko](https://github.com/kunzaatko)

### Build and CI
- *(deps)* Update qdrant pin to 1.20.3 and record dependency MSRV by [@kunzaatko](https://github.com/kunzaatko)
- *(deps)* Migrate to progenitor 0.17 by [@kunzaatko](https://github.com/kunzaatko)
- *(deps)* Migrate to rmcp 3 by [@kunzaatko](https://github.com/kunzaatko)
- *(deps)* Migrate to zip 9, sha2 0.11, base64 0.23, httpmock 0.9 and comfy-table 8 by [@kunzaatko](https://github.com/kunzaatko)
- *(deps)* Update semver-compatible dependencies by [@kunzaatko](https://github.com/kunzaatko)

## [0.1.0] - 2026-12-15

### Features
- *(cli)* Add index eval to measure retrieval for a query file by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Optional LLM enrichment stage in sync by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Science-aware chunking units, element policy and cross-references by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Server instructions and document/documentation resources by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Zotero_semantic_search tool by [@kunzaatko](https://github.com/kunzaatko)
- *(index)* Embed and sync chunks into Qdrant by [@kunzaatko](https://github.com/kunzaatko)
- *(mineru)* Client for the MinerU 4.x API server by [@kunzaatko](https://github.com/kunzaatko)
- *(index)* Add durable extraction and dry-run planning by [@kunzaatko](https://github.com/kunzaatko)
- *(schema)* Generate curated Zotero and MinerU projections by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Materialize provider-owned Qdrant payloads by [@kunzaatko](https://github.com/kunzaatko)
- *(zotero)* Add indexing-source read capabilities by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Phase 1 configuration, module boundaries, and CLI contracts by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Implement bundle-first MinerU CLI extraction backend by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Implement MinerU bundle rehydration and Qdrant payload index paths by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Implement text-only ContentProvider for Zotero full text by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Implement provider-agnostic retention and retrieval contracts by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Implement ZIP-backed extraction artifact cache by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Implement MinerU HTTP client and runtime supervisor by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Implement discriminated MinerU parsing and text extraction by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Implement RFC 6902 composition for MinerU schema generation by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Implement build-time generation of MinerU parsing types by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Implement core chunking, provenance, and extraction contracts by [@kunzaatko](https://github.com/kunzaatko)
- Implement tracing subscriber and observable driver verification by [@kunzaatko](https://github.com/kunzaatko)
- *(integrations)* Implement Zotero interaction driver and shared service shell by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Implement write-side v1 tool surface with batch operations by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Implement read-side v1 tool surface by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Align configuration and public MCP contracts for v1 tool catalog by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Add tool-surface listing example by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Add Zotero write tool adapters by [@kunzaatko](https://github.com/kunzaatko)
- *(justfile)* Add workspace-aware test recipes and integration helpers by [@kunzaatko](https://github.com/kunzaatko)
- *(build.rs)* Add INFO logging, timing stats, rerun-if-changed by [@kunzaatko](https://github.com/kunzaatko)
- *(read-tools)* Implement read-side client path and MCP read tools (tasks 2.1, 2.2) by [@kunzaatko](https://github.com/kunzaatko)
- *(write-tools)* Implement web-API write path with conflict handling (tasks 3.1, 3.2) by [@kunzaatko](https://github.com/kunzaatko)
- *(integrations)* Generate Zotero web API client and document routing boundary by [@kunzaatko](https://github.com/kunzaatko)
- *(skeleton)* Bootstrap Rust crate by [@kunzaatko](https://github.com/kunzaatko)

### Bug Fixes
- *(semantic)* Recognise spaced equation tags from the advanced and basic tiers by [@kunzaatko](https://github.com/kunzaatko)
- *(ci)* Prepare Homebrew tap before patching formula by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Treat tables and figures as floats in the text flow by [@kunzaatko](https://github.com/kunzaatko)
- *(mineru)* Tolerate deduplicated uploads and reset poll connections by [@kunzaatko](https://github.com/kunzaatko)
- *(mineru)* Run the pinned MinerU under Python 3.13 by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Sort canonical JSON keys explicitly by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Harden extraction cache and artifact validation by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Remediate phase-1 review findings by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Align MinerU generated types and mock responses by [@kunzaatko](https://github.com/kunzaatko)
- *(justfile)* Fix command substitution in gen-mineru-content-list by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Graceful NoAttachment for non-attachment and parent-no-attachment by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Treat no-fulltext 404 as graceful result in get_attachment_content by [@kunzaatko](https://github.com/kunzaatko)
- Make ZoteroService public to enable test-support re-exports by [@kunzaatko](https://github.com/kunzaatko)
- *(zotero)* Use JSON format for driver health checks to avoid SDK deserialization failure by [@kunzaatko](https://github.com/kunzaatko)
- *(release)* Remove the git cliff trailing end of file new-line by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Address review findings for write-side v1 tool surface by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Address review findings for read-side v1 tool surface by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Address review findings for v1 tool contract scaffolding by [@kunzaatko](https://github.com/kunzaatko)
- Use versioned delete methods in read test bootstrap/cleanup by [@kunzaatko](https://github.com/kunzaatko)
- *(tests)* Harden review-fix harness and visibility by [@kunzaatko](https://github.com/kunzaatko)
- *(build.rs)* Replace .expect() with ? per AGENTS.md convention by [@kunzaatko](https://github.com/kunzaatko)
- *(justfile)* Correct string interpolation in release dry-run branch by [@kunzaatko](https://github.com/kunzaatko)
- *(read-tools)* Address adversarial review findings by [@kunzaatko](https://github.com/kunzaatko)
- *(write-tools)* Address adversarial review findings by [@kunzaatko](https://github.com/kunzaatko)

### Performance
- *(zotero)* Increase remote rate limit to 10 req/s by [@kunzaatko](https://github.com/kunzaatko)

### Refactoring
- *(zotero)* Constant field allowlist instead of catalog pipeline by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Shear unreachable ledger, orchestration and reconciliation by [@kunzaatko](https://github.com/kunzaatko)
- *(cli)* Global --config, shared --into; refresh layout docs by [@kunzaatko](https://github.com/kunzaatko)
- *(zotero)* Move large unit-test modules into sibling files by [@kunzaatko](https://github.com/kunzaatko)
- Resolved config types and driver-owned MCP server by [@kunzaatko](https://github.com/kunzaatko)
- *(zotero)* Typed library identity; dissolve integrations module by [@kunzaatko](https://github.com/kunzaatko)
- Compile the module tree once and scope dead-code expectations by [@kunzaatko](https://github.com/kunzaatko)
- Improve atomic file persistence and MD5 encoding by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Remove superseded MinerU HTTP service infrastructure by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Enforce a 4-element invariant for MinerU bounding boxes by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Privatize MinerU integration submodules by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Introduce SchemaId newtype for chunk metadata namespaces by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Introduce MineruElement seam for provider-content abstraction by [@kunzaatko](https://github.com/kunzaatko)
- Harden Zotero write contracts and refine test suites by [@kunzaatko](https://github.com/kunzaatko)
- Restructure delivery module to consolidate CLI and MCP transport by [@kunzaatko](https://github.com/kunzaatko)
- *(openapi)* Reuse standard Zotero response components by [@kunzaatko](https://github.com/kunzaatko)
- Deduplicate Zotero generated schema types in OpenAPI input by [@kunzaatko](https://github.com/kunzaatko)
- Organize Zotero implementation into a bounded module by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Consolidate library tools into a dedicated router and integrate ZoteroDriver by [@kunzaatko](https://github.com/kunzaatko)
- *(integrations)* Migrate Zotero read/write services to generic substrate by [@kunzaatko](https://github.com/kunzaatko)
- *(build)* Extract OpenAPI schema path into a named constant by [@kunzaatko](https://github.com/kunzaatko)
- *(progenitor)* Switch to builder interface pattern by [@kunzaatko](https://github.com/kunzaatko)
- *(reads)* Replace ZoteroLocalClient with generated client methods by [@kunzaatko](https://github.com/kunzaatko)
- *(progenitor)* Move client generation to build.rs by [@kunzaatko](https://github.com/kunzaatko)

### Specifications
- Archive science-aware-chunking by [@kunzaatko](https://github.com/kunzaatko)
- Record science-aware chunking eval results and enrichment guidance by [@kunzaatko](https://github.com/kunzaatko)
- Propose science-aware-chunking by [@kunzaatko](https://github.com/kunzaatko)
- Archive add-mcp-resources by [@kunzaatko](https://github.com/kunzaatko)
- Archive simplify-semantic-index-mvp by [@kunzaatko](https://github.com/kunzaatko)
- Supersede semantic changes with simplify-semantic-index-mvp by [@kunzaatko](https://github.com/kunzaatko)
- Clarify Phase-5 execution and ledger contracts by [@kunzaatko](https://github.com/kunzaatko)
- Mark artifact cache tasks complete by [@kunzaatko](https://github.com/kunzaatko)
- Specify local attachment staging by [@kunzaatko](https://github.com/kunzaatko)
- Tighten identity and vector lifecycle rules by [@kunzaatko](https://github.com/kunzaatko)
- Tighten collection and embedding execution rules by [@kunzaatko](https://github.com/kunzaatko)
- Formalise V1 runtime and payload contracts by [@kunzaatko](https://github.com/kunzaatko)
- Formalise configuration and failure semantics by [@kunzaatko](https://github.com/kunzaatko)
- Refine replay and lifecycle contracts by [@kunzaatko](https://github.com/kunzaatko)
- Specify sync cursors and protocol error handling by [@kunzaatko](https://github.com/kunzaatko)
- Refine Zotero source and configuration boundaries by [@kunzaatko](https://github.com/kunzaatko)
- Define Zotero indexing source contracts by [@kunzaatko](https://github.com/kunzaatko)
- Formalise semantic capability boundaries by [@kunzaatko](https://github.com/kunzaatko)
- Define centralised application configuration by [@kunzaatko](https://github.com/kunzaatko)
- Refine scoped index workflows and Qdrant operations by [@kunzaatko](https://github.com/kunzaatko)
- Specify scoped semantic indexing contracts by [@kunzaatko](https://github.com/kunzaatko)
- Refine semantic indexing and Qdrant point contracts by [@kunzaatko](https://github.com/kunzaatko)
- Remove compose topology and formalize semantic orchestration’s ledger role by [@kunzaatko](https://github.com/kunzaatko)
- Simplify FastEmbed model constraints and remove BYO-ONNX deferral by [@kunzaatko](https://github.com/kunzaatko)
- Specify async-openai integration for remote embedding transport by [@kunzaatko](https://github.com/kunzaatko)
- Define embedding backends and refine Qdrant retrieval contract by [@kunzaatko](https://github.com/kunzaatko)
- Refine embedding-profile vector naming and explicit source modes by [@kunzaatko](https://github.com/kunzaatko)
- Refine semantic indexing orchestration and launder SQLx state by [@kunzaatko](https://github.com/kunzaatko)
- Mark MinerU CLI extraction tasks as complete by [@kunzaatko](https://github.com/kunzaatko)
- Refine MinerU extractor configuration and backend seam by [@kunzaatko](https://github.com/kunzaatko)
- Pivot MinerU integration from HTTP service to uvx CLI extraction by [@kunzaatko](https://github.com/kunzaatko)
- Mark semantic storage, text-only provider, and cache tasks as complete by [@kunzaatko](https://github.com/kunzaatko)
- Mark core semantic foundation and verification tasks as complete by [@kunzaatko](https://github.com/kunzaatko)
- Refine MinerU schema generation to exclude source examples from VCS by [@kunzaatko](https://github.com/kunzaatko)
- Specify discriminated union generation for MinerU schemas by [@kunzaatko](https://github.com/kunzaatko)
- Refine semantic indexing to use provider-owned document and chunking models by [@kunzaatko](https://github.com/kunzaatko)
- Archive restructure-delivery-module change by [@kunzaatko](https://github.com/kunzaatko)
- Refine semantic indexing and retrieval specifications by [@kunzaatko](https://github.com/kunzaatko)
- Propose restructuring the delivery module by [@kunzaatko](https://github.com/kunzaatko)
- Archive Zotero schema and response cleanup changes by [@kunzaatko](https://github.com/kunzaatko)
- Mark tasks complete for reuse-zotero-standard-responses by [@kunzaatko](https://github.com/kunzaatko)
- Propose reuse of standard Zotero response components by [@kunzaatko](https://github.com/kunzaatko)
- Propose deduplication of Zotero generated schema types by [@kunzaatko](https://github.com/kunzaatko)
- Archive bounded-context change and promote to baseline spec by [@kunzaatko](https://github.com/kunzaatko)
- Mark tasks complete for add-zotero-bounded-context by [@kunzaatko](https://github.com/kunzaatko)
- Archive library-driver change and promote to baseline specs by [@kunzaatko](https://github.com/kunzaatko)
- Formalise purpose and structure of Zotero read/write tool specs by [@kunzaatko](https://github.com/kunzaatko)
- Refine indexing, retrieval, and topology specs to align with bounded Zotero context by [@kunzaatko](https://github.com/kunzaatko)
- Introduce bounded Zotero context change by [@kunzaatko](https://github.com/kunzaatko)
- Propose refactor of Zotero library tools driver by [@kunzaatko](https://github.com/kunzaatko)
- Archive add-zotero-api-mcp-core-tool-schemas by [@kunzaatko](https://github.com/kunzaatko)
- Add v1 Zotero MCP tool schema specification by [@kunzaatko](https://github.com/kunzaatko)
- Archive completed zotero-api-mcp-core change and sync specs by [@kunzaatko](https://github.com/kunzaatko)
- Expand verification architecture for zotero-api-mcp-core by [@kunzaatko](https://github.com/kunzaatko)
- Mark Rust MCP foundation task 1.1 as complete by [@kunzaatko](https://github.com/kunzaatko)
- Add architectural proposals for four major workstreams by [@kunzaatko](https://github.com/kunzaatko)
- Initialise openspec configuration by [@kunzaatko](https://github.com/kunzaatko)

### Documentation
- Describe science-aware chunking, enrichment, tiers and index eval by [@kunzaatko](https://github.com/kunzaatko)
- Describe the simplified semantic index; skip bibliography hits by [@kunzaatko](https://github.com/kunzaatko)
- *(architecture)* Document Phase-5 indexing capabilities by [@kunzaatko](https://github.com/kunzaatko)
- Refine semantic and Qdrant architectural invariants by [@kunzaatko](https://github.com/kunzaatko)
- Overhaul ARCHITECTURE.md and AGENTS.md to reflect bounded context shift by [@kunzaatko](https://github.com/kunzaatko)
- Update MCP tool catalog and bump qdrant-client stub by [@kunzaatko](https://github.com/kunzaatko)
- *(orchestrator)* Refine agent workflows and evidence rules by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Add v1 tool catalog documentation and integration test stubs by [@kunzaatko](https://github.com/kunzaatko)
- Update workspace docs and bugfix workflow by [@kunzaatko](https://github.com/kunzaatko)
- *(env)* Add example Zotero configuration values to .env.example by [@kunzaatko](https://github.com/kunzaatko)
- Add architecture, contributing, and agent guidelines by [@kunzaatko](https://github.com/kunzaatko)
- *(architecture)* Add Rust application architecture guidance by [@kunzaatko](https://github.com/kunzaatko)
- *(openapi)* Add OpenAPI 3.1.0 spec for MinerU async PDF parsing API by [@kunzaatko](https://github.com/kunzaatko)
- *(openapi)* Add complete Zotero Web API v3 OpenAPI 3.0.3 specification by [@kunzaatko](https://github.com/kunzaatko)

### Tests
- *(zotero)* Use slice::from_ref for single item write operation by [@kunzaatko](https://github.com/kunzaatko)
- Remove semantic boundary source-scan tests by [@kunzaatko](https://github.com/kunzaatko)
- Implement Zotero read and write integration tests by [@kunzaatko](https://github.com/kunzaatko)
- Use non-throttling policies for mock-server unit tests by [@kunzaatko](https://github.com/kunzaatko)
- Establish baseline snapshots for V1 MCP tool surface by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Pivot to individual snapshots for each Zotero tool by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Add snapshot testing for Zotero tool surface contracts by [@kunzaatko](https://github.com/kunzaatko)
- Complete verification suite for Zotero library driver and gateway by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Add attachment-content integration test stub by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Replace self-fulfilling invariant tests with behavioral tests by [@kunzaatko](https://github.com/kunzaatko)
- *(mcp)* Enforce routing, output, and semantic-separation invariants by [@kunzaatko](https://github.com/kunzaatko)
- Tighten generated mock linting and integration commands by [@kunzaatko](https://github.com/kunzaatko)
- *(httpmock)* Add generated helper coverage by [@kunzaatko](https://github.com/kunzaatko)
- Harden write guard cleanup paths by [@kunzaatko](https://github.com/kunzaatko)
- Cover write integration edge cases by [@kunzaatko](https://github.com/kunzaatko)
- Add isolated write-fixture guard by [@kunzaatko](https://github.com/kunzaatko)
- Add read integration coverage by [@kunzaatko](https://github.com/kunzaatko)
- *(fixtures)* Add workspace fixture helper harness by [@kunzaatko](https://github.com/kunzaatko)
- *(workspace)* Add minimal test harness stubs by [@kunzaatko](https://github.com/kunzaatko)
- *(verification)* Add routing boundary and write semantics tests (tasks 4.1, 4.2) by [@kunzaatko](https://github.com/kunzaatko)

### Build and CI
- *(release)* Release v0.1.0 by [@kunzaatko](https://github.com/kunzaatko)
- *(release)* Update cargo-dist to 0.34.0 by [@kunzaatko](https://github.com/kunzaatko)
- *(mineru)* Commit regenerated base and per-type schemas for content_list_v2 by [@kunzaatko](https://github.com/kunzaatko)
- *(deps)* Bump base64, md-5, and rand versions by [@kunzaatko](https://github.com/kunzaatko)
- Gate test_support module behind feature flag by [@kunzaatko](https://github.com/kunzaatko)
- *(deps)* Restore regex for Progenitor httpmock helpers by [@kunzaatko](https://github.com/kunzaatko)
- *(deps)* Prune unused dependencies and update cargo-shear config by [@kunzaatko](https://github.com/kunzaatko)
- *(deps)* Configure cargo-shear to ignore uuid by [@kunzaatko](https://github.com/kunzaatko)
- *(ci)* Add cargo-shear to pre-commit hooks by [@kunzaatko](https://github.com/kunzaatko)
- *(tasks)* Add @lint recipe to run clippy with deny warnings by [@kunzaatko](https://github.com/kunzaatko)
- Introduce workspace-wide clippy lint configuration by [@kunzaatko](https://github.com/kunzaatko)
- *(tasks)* Add @doc recipe to build documentation by [@kunzaatko](https://github.com/kunzaatko)
- *(tasks)* Rename is-dry-run to dry-run in release recipe by [@kunzaatko](https://github.com/kunzaatko)
- *(tasks)* Simplify GitHub authentication in justfile by [@kunzaatko](https://github.com/kunzaatko)
- Align workspace test commands and docs by [@kunzaatko](https://github.com/kunzaatko)
- *(deps)* Enable schemars derive on generated Zotero types and tidy deps by [@kunzaatko](https://github.com/kunzaatko)

### Maintenance
- feature/initial version by [@kunzaatko](https://github.com/kunzaatko) in [#1](https://github.com/kunzaatko/laboro/pull/1)
- *(manifest)* Defer homepage until documentation is ready by [@kunzaatko](https://github.com/kunzaatko)
- *(lint)* Activate a curated workspace clippy lint set by [@kunzaatko](https://github.com/kunzaatko)
- *(config)* Note follow-up configuration questions by [@kunzaatko](https://github.com/kunzaatko)
- *(git)* Ignore a test item fetch by [@kunzaatko](https://github.com/kunzaatko)
- Ignore Zotero data exports and test output directory by [@kunzaatko](https://github.com/kunzaatko)
- Update justfile doc recipe to include private items by [@kunzaatko](https://github.com/kunzaatko)
- Remove Beads and OpenCode orchestration infrastructure by [@kunzaatko](https://github.com/kunzaatko)
- Add gen-mineru-content-list recipe to justfile by [@kunzaatko](https://github.com/kunzaatko)
- Ignore MinerU middle schema file by [@kunzaatko](https://github.com/kunzaatko)
- *(beads)* Remove interactions log and ignore it by [@kunzaatko](https://github.com/kunzaatko)
- Remove obsolete OCR and chunking stubs by [@kunzaatko](https://github.com/kunzaatko)
- *(zotero)* Add todo for mime-type dependency by [@kunzaatko](https://github.com/kunzaatko)
- *(git)* Ignore beads concurrency lock by [@kunzaatko](https://github.com/kunzaatko)
- Fix justfile gen-schema argument handling by [@kunzaatko](https://github.com/kunzaatko)
- Add gen-schema recipe to justfile by [@kunzaatko](https://github.com/kunzaatko)
- Migrate justfile scripts from bash to fish shell by [@kunzaatko](https://github.com/kunzaatko)
- *(git)* Ignore MinerU tests and rg ignore by [@kunzaatko](https://github.com/kunzaatko)
- *(git)* Ignore openspec skills by [@kunzaatko](https://github.com/kunzaatko)
- Add just recipe for MCP tool-surface snapshot review by [@kunzaatko](https://github.com/kunzaatko)
- *(config)* Add Zotero MCP server configuration to opencode.jsonc by [@kunzaatko](https://github.com/kunzaatko)
- Tighten clippy lint command in justfile by [@kunzaatko](https://github.com/kunzaatko)
- *(ci)* Rename cargo-dist-generate hook to dist-generate by [@kunzaatko](https://github.com/kunzaatko)
- *(changelog)* Use triple-dot range for GitHub compare links by [@kunzaatko](https://github.com/kunzaatko)
- *(git)* Ignore the TODO.md file by [@kunzaatko](https://github.com/kunzaatko)
- *(beads)* Remove unused trait-seam formula by [@kunzaatko](https://github.com/kunzaatko)
- *(beads)* Remove passive issues export and ignore mutation artifacts by [@kunzaatko](https://github.com/kunzaatko)
- *(beads)* Simplify formula pouring and integrate quality-pass skill by [@kunzaatko](https://github.com/kunzaatko)
- *(opencode)* Simplify beads-graph-builder bash permissions by [@kunzaatko](https://github.com/kunzaatko)
- *(beads)* Add quality-pass-runner formula and orchestrator quality workflow by [@kunzaatko](https://github.com/kunzaatko)
- *(justfile)* Remove silent recipe prefixes and refine integration test commands by [@kunzaatko](https://github.com/kunzaatko)
- *(beads)* Add interactions and issues by [@kunzaatko](https://github.com/kunzaatko)
- *(beads)* Add research-first-epic-runner formula + pour tool-schemas molecule by [@kunzaatko](https://github.com/kunzaatko)
- *(opencode)* Expose beads-graph-builder agent by removing hidden by [@kunzaatko](https://github.com/kunzaatko)
- *(beads)* Add interactions and issues by [@kunzaatko](https://github.com/kunzaatko)
- Convert repo to a Cargo workspace for tests by [@kunzaatko](https://github.com/kunzaatko)
- *(beads)* Add interactions by [@kunzaatko](https://github.com/kunzaatko)
- *(opencode)* Allow read-only access to cargo registry sources by [@kunzaatko](https://github.com/kunzaatko)
- *(dev)* Remove redundant doc test invocation from test recipe by [@kunzaatko](https://github.com/kunzaatko)
- *(opencode)* Allow read-only access to cargo registry sources by [@kunzaatko](https://github.com/kunzaatko)
- *(git)* Ignore beads-viewer files by [@kunzaatko](https://github.com/kunzaatko)
- *(opencode)* Assign models to orchestration agents and normalise read permissions by [@kunzaatko](https://github.com/kunzaatko)
- *(opencode)* Add beads orchestration scaffolding by [@kunzaatko](https://github.com/kunzaatko)
- *(gitignore)* Ignore generated opencode command artefacts by [@kunzaatko](https://github.com/kunzaatko)
- *(project)* Bootstrap Rust project with CI, release pipeline, and dev tooling by [@kunzaatko](https://github.com/kunzaatko)
- *(gitignore)* Add Cargo /target directory to ignore list by [@kunzaatko](https://github.com/kunzaatko)
- *(gitignore)* Ignore output and qdrant_storage directories by [@kunzaatko](https://github.com/kunzaatko)
- *(beads)* Initialize beads issue tracking by [@kunzaatko](https://github.com/kunzaatko)
- *(config)* Add opencode repository references by [@kunzaatko](https://github.com/kunzaatko)

### Bd
- Update sync.remote by [@kunzaatko](https://github.com/kunzaatko)

### Style
- *(zotero)* Suppress clippy::result_large_err on Client::execute by [@kunzaatko](https://github.com/kunzaatko)
- *(semantic)* Rename generated MineruElement to Element in provider module by [@kunzaatko](https://github.com/kunzaatko)
- *(integrations)* Fix whitespace in zotero_web attributes by [@kunzaatko](https://github.com/kunzaatko)
- Fix whitespace and trailing newlines in beads config and orchestrator agent by [@kunzaatko](https://github.com/kunzaatko)
- Migrate dead_code allows to expects with reason by [@kunzaatko](https://github.com/kunzaatko)
- *(agents)* Format descriptions as folded blocks by [@kunzaatko](https://github.com/kunzaatko)


