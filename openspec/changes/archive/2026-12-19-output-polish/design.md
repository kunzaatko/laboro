## Context

Text output is produced in three places: the `Progress` reporter in `delivery::output` (result rows, notes and the live display), `delivery::status` (`index status`) and the `item` and `extract --dry-run` renderers in `delivery::cli`. The domain (`semantic::sync`, `semantic::extract`) hands the reporter finished strings through `Progress::note` and `Progress::finished`, so the reporter cannot colour an action or shorten a title without parsing the line.

## Decisions

### D1. Rows and log lines are typed at the progress hook

`semantic::progress` gains two display-only types:

- `Change`: `Add` (`+`), `Modify` (`~`), `Delete` (`-`), `Same` (`=`), `Fail` (`!`).
- `Row { change, head, title, tail }`: a plan or result row. `head` is the fixed columns (action, index), `title` the part a terminal may shorten, `tail` the key and details.

`Progress::note(&str)` is replaced by `Progress::row(&Row)` (plan rows, skips) and `Progress::log(Level, &str)` with `Level::{Error, Warning, Note}` (refused deletions, incomplete listings, failed lookups, document point results). `Progress::finished` carries an `Option<&Row>`. `Row`'s `Display` is the plain, whole row, so piped output and tests need no renderer. Alternatives: keep strings and recolour by pattern (the existing `highlight` does that for `ok`/`FAILED`), rejected because a title cannot be found again in a finished string.

### D2. Change symbols and colours

| Symbol | Colour | Means | Examples |
|---|---|---|---|
| `+` | green | something new | `index`, `needs_extraction`, `found`, a field to fill, a PDF to attach |
| `~` | yellow | something existing changes | `reindex`, `update-metadata`, a field conflict (kept) |
| `-` | red | removal | `delete` |
| `=` | dim (whole row) | nothing changes | `unchanged`, `cached`, `duplicate`, `skip`, a present PDF |
| `!` | red | failure | `failed`, `not_found`, `unavailable` |

`-` no longer means "skipped" (`extract --dry-run`, `item enrich`): skipped rows are `=`. A sync result row combining indexes takes `+` when every index was new, `=` when none changed, `!` when one failed and `~` otherwise. The action words stay in the rows, so piped output reads the same apart from the leading symbol; summary lines (`Totals …`, `index: summary: …`, `item enrich: …`) are unchanged. `index status` colours its coverage counts with the same palette (not indexed green, re-index and metadata updates yellow, not in library red).

### D3. Log lines

One function renders `{marker} {message}` with `error:` (red, bold), `warning:` (yellow, bold) and `note:` (dim). The reporter prints them like result rows: through `MultiProgress::println` while the display is live, so they always start on their own line above it, and as plain lines otherwise. The `tracing` subscriber uses a formatter with the same markers (ERROR → `error:`, WARN → `warning:`, INFO → `note:`, DEBUG/TRACE → `debug:`/`trace:`), without timestamps or module paths; its writer already suspends the display. Command errors (`error: …`), item warnings and the authorization notice use the same function.

### D4. Estimates

A dim `≈` and a space precede every estimated value: the per-vector and enrichment estimates and the `to index` cost in `index status` (`≈ 240K tokens, ≈ $0.0048 for ≈ 600 pages`), page counts that include file-size estimates, and estimated pages in the live item list (`≈ 12 p`). Exact zeros and `unknown` take no `≈`. The `estimate` row label becomes `to index`, matching the total row. The stage bars' time left belongs to the display being rewritten in parallel (stage bars and meter); the same helper (`output::approx`) is to be applied there.

### D5. Collection sizes from telemetry

Qdrant reports a collection's storage only in its REST telemetry: `GET {rest_url}/telemetry?details_level=3` → `result.collections.collections[]` (`id` = collection name) → `shards[].local.vectors_size_bytes` and `payloads_size_bytes`, summed over local shards. Level 3 is the lowest that includes the shards (about 25 KB on a server with 13 collections, against 130 KB at level 4); the per-segment `disk_usage_bytes`/`ram_usage_bytes` are zero on 1.20 and unused. Laboro's client speaks gRPC, so a REST address is needed: `[qdrant].rest_url`, optional, defaulting to the gRPC URL with port 6333 (Qdrant's default REST port; servers behind a proxy set it). The request sends `[qdrant].api_key_env`'s key as `api-key` and uses the gRPC client's timeout. One request serves every index. When it fails, each size is unknown, the error is shown once as a `telemetry` row (and `telemetry_error` in JSON) and the section is not an error.

Text: `laboro_main 391 points, vectors 3.4 MiB, payload 988 KiB, layout matches config`. "Layout" is the collection's named vectors (names, sizes, distance, BM25 modifier) compared with the index's configuration; a difference keeps the rebuild hint.

### D6. Titles fit the terminal

Rows with a title shorten only the title (`…`, at least 12 characters) so that the row fits the stream's terminal width: result and plan rows of `index sync`/`rebuild`/`extract`, and the item rows of `item enrich`/`add`. Width and colours are decided per stream (stdout for dry runs and item reports, stderr for live runs). Piped output keeps rows whole.

## Risks / Trade-offs

- Scripts matching the first word of a row (`unchanged …`, `index: Title …`) see a leading symbol, and `fill=` moves to per-field rows. Summary lines and JSON are unchanged, and they are what the docs point scripts to.
- `rest_url` defaults by port convention; a Qdrant behind a single reverse-proxied port shows sizes as unknown until it is set.
