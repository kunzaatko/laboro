## Why

v0.12.0 removed `[retrieval.NAME].group_by_item`. A configuration that still set it failed with only "unknown field `group_by_item`, expected one of …", which does not say that the key was valid before, when it went or what replaces it. Earlier releases removed `[embedding]`, `[search]`, `[mineru].timeout_seconds`, the `price_per_*` keys and the flat `[enrichment]` keys the same way. There is also no command that only checks the configuration.

## What Changes

- A key an earlier release accepted fails loading with one line naming the key, the release that removed it and what to do, e.g. `retrieval.hybrid.group_by_item: removed in 0.12.0; delete it`. One table in code lists them; other unknown keys keep today's error.
- `laboro config check` loads and resolves the configuration without contacting any service, prints the file and `ok` or the error, and exits non-zero on error.
- A troubleshooting page in the documentation.

## Capabilities

### Modified Capabilities
- `semantic-index-configuration`: removed keys name their release and replacement (`group_by_item` among them); `config check`.

## Impact

- `src/config/grammar.rs` (the removed-key table), `src/config/mod.rs` (the error), `src/delivery/cli.rs` (`config check`).
- `docs/troubleshooting.md`, `docs/configuration.md`, `zensical.toml`.
