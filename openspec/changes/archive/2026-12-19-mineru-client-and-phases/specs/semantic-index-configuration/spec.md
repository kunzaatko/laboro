## MODIFIED Requirements

### Requirement: The MinerU namespace SHALL describe a server
`[mineru]` SHALL accept the following keys:
- `url`: absolute URL, default `http://127.0.0.1:8000`.
- `api_key_env`: optional environment variable name.
- `tier`: one of `flash`, `basic`, `standard`, `advanced`, default `standard`.
- `ocr_mode`: `auto`, `txt` or `ocr`, default `auto`.
- `parse_timeout`: `{ per_page, minimum }` in positive seconds, default `{ per_page = 120, minimum = 600 }`.
- `poll_interval_ms`: default 1000.

There SHALL be no executable, argument passthrough, or uvx setting.

#### Scenario: Tier is invalid
- **WHEN** `tier = "fast"` is configured
- **THEN** loading fails, listing the accepted tiers

#### Scenario: Tier is absent
- **WHEN** `[mineru]` has no `tier`
- **THEN** tasks request the `standard` tier

#### Scenario: Only the per-page time is set
- **WHEN** `parse_timeout = { per_page = 30 }` is configured
- **THEN** a 100-page PDF may parse for 3000 s and a 10-page PDF for the default minimum of 600 s
