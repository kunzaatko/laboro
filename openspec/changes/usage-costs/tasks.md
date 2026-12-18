## 1. Usage capture

- [x] 1.1 Embedding, chat (enrichment) and rerank clients return reported usage (tokens, searches, provider cost); httpmock tests incl. absent usage and OpenRouter-style `usage.cost`.
- [x] 1.2 Proportional attribution over a batch (largest remainder); unit tests.
- [x] 1.3 Embedding cache format with usage (new directory version); enrichment cache entries with usage.

## 2. Payload and configuration

- [x] 2.1 `index.usage` on chunk and document points; `PAYLOAD_VERSION` bump; snapshots.
- [x] 2.2 Price keys and `[usage]`; validation; `config init` shows them commented; docs.

## 3. Reports

- [x] 3.1 Usage log writer (append, never fails the command, no text or secrets); MCP search, `index search`, `index eval`, `index sync`/`rebuild` write it.
- [x] 3.2 Spend in sync/rebuild summaries, `index search`, `index eval` (text and JSON), grouped as in D7.
- [x] 3.3 `index status`: index cost per index/vector/enrichment, tokens per page, estimate for the rest by pages (documents per item); text and JSON.
- [x] 3.4 `laboro usage` with `--since`, `--command`, `--json`.

## 4. Verification

- [x] 4.1 Test library: sync with prices set, status estimate on a partly indexed scope, rebuild from cache spends zero and keeps usage, MCP search writes a log line. (`index rebuild --all` itself stops at the MinerU check because one test PDF is not extracted, after recreating the collection; the from-cache refill was checked with a scoped sync into the emptied collection.)
- [x] 4.2 Docs: configuration (prices), indexing (spend, estimate), a short "Costs" section; `just docs-build`.
- [x] 4.3 `just format`, clippy, `just test`, `openspec validate usage-costs --strict`.
