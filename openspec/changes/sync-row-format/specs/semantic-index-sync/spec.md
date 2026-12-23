## MODIFIED Requirements

### Requirement: Plan and result rows SHALL start with a change symbol
Every row of a plan or result (sync, rebuild, extract, their dry runs) SHALL start with `+` for something new, `~` for a change, `-` for a deletion, `=` for nothing changing and `!` for a failure, coloured green, yellow, red, dim and red on a terminal. Sync rows SHALL then show the action, the index, the title (or `(untitled)`), the key and the detail. Summary lines with `key=value` counts SHALL keep their form.

#### Scenario: Dry run of a changed library
- **WHEN** a dry run plans one new attachment, one re-index, one deletion and one unchanged attachment
- **THEN** their rows start with `+ index`, `~ reindex`, `- delete` and `= unchanged`, and the totals line is unchanged

#### Scenario: A skipped attachment
- **WHEN** a sync skips an attachment that is not an indexable PDF
- **THEN** its row shows `skip`, the parent item's title and the attachment key in the same columns as the other rows

## ADDED Requirements

### Requirement: Dry runs SHALL say why an attachment changes
A `reindex` plan row SHALL say `embedding changed` when the index's embedding space differs from its points', else `content or settings changed`; an `update-metadata` row SHALL say `metadata changed` or `stale points`.

#### Scenario: A changed title
- **WHEN** an indexed item's title changes in Zotero and a dry run plans it
- **THEN** its row reads `~ update-metadata`, the index, the title, the key and `metadata changed`
