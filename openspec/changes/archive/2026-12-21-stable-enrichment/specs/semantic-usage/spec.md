## MODIFIED Requirements

### Requirement: Status SHALL report index cost and estimate the rest
`index status` SHALL report per index, dense vector and enrichment target the recorded tokens and cost, the tokens per page, and an estimate for the PDFs in scope not indexed or due for re-indexing. A PDF with a cached MinerU result SHALL count only its enrichment requests and texts the caches lack, at the recorded rate per request or point; other PDFs count by pages, document vectors per document. With nothing indexed, the estimate is unavailable. Status SHALL send no model request.

#### Scenario: Partly indexed library
- **WHEN** `main` holds 100 indexed PDFs of 1,000 pages whose `body` usage totals 400,000 tokens, and 50 PDFs of 600 pages are not indexed
- **THEN** status reports 400 tokens per page for `body` and an estimate of 240,000 tokens and their cost for the rest

#### Scenario: Re-indexing served by the caches
- **WHEN** every PDF to re-index has a cached MinerU result and every enrichment answer and vector text it needs is cached
- **THEN** status estimates no tokens and no cost for them and shows them as all cached
