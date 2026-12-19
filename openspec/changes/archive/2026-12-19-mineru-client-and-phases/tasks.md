## 1. Generated client

- [x] 1.1 `build_support/mineru_openapi.py` (D1 rules) and `just mineru-openapi`; vendor `openapi/mineru-api.json` from MinerU 4.4.6.
- [x] 1.2 `build_support/mineru.rs`: generate `OUT_DIR/mineru.rs` with Progenitor; rerun on the spec.
- [x] 1.3 `semantic::mineru::client` on the generated operations; same-origin URL parsing and the hand-written fallback for other origins (D2).
- [x] 1.4 Poll back-off to 4 s, trace-level poll events (D7).

## 2. Phases and estimates

- [x] 2.1 `Progress::mineru` events from the client (D3); the item line shows `queued`, `uploading`, `extracting`, `downloading`.
- [x] 2.2 Per-document measurements and rates, union busy time, parallelism (D4).
- [x] 2.3 The extraction timeline as the extract time left and the start of the pipeline; no configured concurrency (D5).
- [x] 2.4 One row for single-stage runs (D6).

## 3. Tests, recipes and docs

- [x] 3.1 Client tests with httpmock: request sequence, phases, foreign origins without the key, errors, back-off.
- [x] 3.2 Meter tests with simulated instants: serial and parallel servers, unknown until measured, upload and download at the ends; display tests for the phases and the single-stage row.
- [x] 3.3 `just mineru-serve` / `services-up` take the server concurrency (D8); docs (indexing, configuration, items) and `sample.toml`.

## 4. Failures and timeouts

- [x] 4.1 One shared counter of requests without an answer; retry after 4 s; 15 in a row end the run with `MineruError::Gone` (D9).
- [x] 4.2 Body and decode errors retried like dropped connections; downloads start over (D10).
- [x] 4.3 `[mineru].parse_timeout = { per_page, minimum }` replaces `timeout_seconds`; the deadline starts at `running` and scales with the weighed pages; 120 s per-request timeout (D11).
- [x] 4.4 Tests: the run stops after the threshold and an answer resets the count; a cut-off download is retried; the deadline does not run while queued and fires after `per_page × pages` of running.
- [x] 4.5 `sample.toml`, `docs/{configuration,indexing}.md`.
