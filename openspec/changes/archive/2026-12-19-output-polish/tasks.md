## 1. Progress hook

- [x] 1.1 `Change`, `Row` and `Level` in `semantic::progress`; `row`, `log` and `finished(Option<&Row>)` replace `note` (D1).
- [x] 1.2 Sync and extract emit rows and log lines; dry-run, delete, document point and result rows carry their change (D2).

## 2. Rendering

- [x] 2.1 Row rendering with coloured symbols, dim unchanged rows and titles fitted to the width; log lines with level markers, through the live display (D2, D3, D6).
- [x] 2.2 The `tracing` formatter with the same markers; command errors, item warnings and notices through the same function (D3).
- [x] 2.3 `item enrich` and `item add` rows: symbols, per-field fills and conflicts, PDF rows; `extract --dry-run` symbols (D2).
- [x] 2.4 `≈` for estimated values in `index status` and the item list (D4).

## 3. Status

- [x] 3.1 `[qdrant].rest_url` with its default; telemetry request and parser (D5).
- [x] 3.2 Status wording (`layout matches config`), sizes in text and JSON, unknown on failure; coverage colours (D2, D5).

## 4. Tests and docs

- [x] 4.1 Tests: row rendering with and without colour and truncation, log lines, telemetry parsing via httpmock, status with failed telemetry.
- [x] 4.2 Docs: indexing (plans, log lines, status), items, configuration (`rest_url`); `sample.toml`.
