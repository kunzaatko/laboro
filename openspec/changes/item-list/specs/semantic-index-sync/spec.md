## MODIFIED Requirements

### Requirement: The index CLI SHALL expose extract, sync and rebuild
The `index` command SHALL provide `extract` (warm the MinerU cache only), `sync` (extract, chunk, enrich when configured, embed, and write points), `rebuild` (recreate the collection, then run an unscoped sync), `eval` (measure retrieval against a query file) and `status` (report index state and coverage). There SHALL be no `add` command and no `--into` option.

#### Scenario: Options
- **WHEN** `extract` or `sync` is invoked
- **THEN** it accepts `--collection NAME_OR_KEY...` (exact collection names or keys) and `--item TITLE_OR_KEY...`, each taking one or more values and repeatable, `--all` and `--dry-run`, and requires at least one selector
- **AND** `sync` also accepts `--force`

#### Scenario: No selector
- **WHEN** `index sync` runs without selectors
- **THEN** it fails with usage guidance naming `--all`, `--collection` and `--item`
