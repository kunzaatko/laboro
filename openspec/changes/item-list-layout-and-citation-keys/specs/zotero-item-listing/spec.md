## MODIFIED Requirements

### Requirement: The CLI SHALL list item metadata
`laboro item list` SHALL list the selected top-level items, each once in selection order, selected by `--item` (keys, citation keys or exact titles), `--collection` (names or keys, including subcollections) and `--all`, defaulting to all items when no selector is given. With `--json` it SHALL print a JSON array of the items' full Zotero `data` objects; otherwise a table as the terminal listing requirement describes. It SHALL NOT write.

#### Scenario: Keys of items without a DOI
- **WHEN** a user runs `laboro item list --collection Thesis --json | jq -r '.[] | select((.DOI // "") == "") | .key'`
- **THEN** the keys of the collection's items without a DOI are printed, one per line

#### Scenario: Plain listing
- **WHEN** a user runs `laboro item list --item ABCD1234 | cat`
- **THEN** one line `ABCD1234<TAB>journalArticle<TAB>2023<TAB>smith2023optics<TAB><title>` is printed with the whole title

## ADDED Requirements

### Requirement: The text listing SHALL fit the terminal
On a terminal, the text listing SHALL print aligned, styled columns of key, citation key, item type, year and title fitted to the terminal width, truncating only the title. Piped, it SHALL print one tab-separated line per item with key, item type, year, citation key and title, untruncated and unstyled.

#### Scenario: Narrow terminal
- **WHEN** `laboro item list` runs in an 80-column terminal on items with 200-character titles
- **THEN** every line fits in 80 columns, the columns line up and the titles end with an ellipsis

### Requirement: Items SHALL be selectable by citation key
A `--item` value that is not the key of an item SHALL be looked up with Zotero's quick search in `everything` mode and matched exactly against the `citationKey` field of top-level items before exact titles are tried. A citation key matching several items SHALL fail the command, naming the items.

#### Scenario: Selecting by citation key
- **WHEN** a user runs `laboro index sync --item smith2023optics` and one item has that citation key
- **THEN** that item's attachments are synced

#### Scenario: Shared citation key
- **WHEN** two items have the citation key `smith2023`
- **THEN** the command fails and names both items
