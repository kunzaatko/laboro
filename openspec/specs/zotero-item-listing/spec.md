# zotero-item-listing Specification

## Purpose

Define `laboro item list`, which prints the metadata of selected Zotero items as text or JSON so they can be filtered and passed to other commands, and the list-valued selector flags those commands share.

## Requirements

### Requirement: The CLI SHALL list item metadata
`laboro item list` SHALL list the selected top-level items, each once in selection order, selected by `--item` (keys or exact titles), `--collection` (names or keys, including subcollections) and `--all`, defaulting to all items when no selector is given. With `--json` it SHALL print a JSON array of the items' full Zotero `data` objects; otherwise one tab-separated line per item with key, item type, year and title. It SHALL NOT write.

#### Scenario: Keys of items without a DOI
- **WHEN** a user runs `laboro item list --collection Thesis --json | jq -r '.[] | select((.DOI // "") == "") | .key'`
- **THEN** the keys of the collection's items without a DOI are printed, one per line

#### Scenario: Plain listing
- **WHEN** a user runs `laboro item list --item ABCD1234`
- **THEN** one line `ABCD1234<TAB>journalArticle<TAB>2023<TAB><title>` is printed

### Requirement: Selector flags SHALL accept lists
`--item` and `--collection` SHALL accept one or more values per flag and SHALL remain repeatable on every command that has them; `--collection` SHALL accept a collection key as well as an exact name, a key match taking precedence.

#### Scenario: Keys from a listing
- **WHEN** a user runs `laboro item enrich --item $(laboro item list --collection Thesis --json | jq -r '.[].key')`
- **THEN** every listed item is selected for enrichment

#### Scenario: Collection keys
- **WHEN** a user passes `--collection ABCD1234` and a collection has that key
- **THEN** that collection and its subcollections are selected
