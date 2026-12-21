## ADDED Requirements

### Requirement: Argument values SHALL complete from local state
Shell completion SHALL offer Zotero keys for `--item`, `--collection` and `--scope`, with titles or collection paths as descriptions, or titles and collection names when the value starts with a quote, read from the library map in the cache directory, and index and retrieval profile names for `--index` and `--profile` from the configuration named by `--config` on the line, else the default one. Completion SHALL make no Zotero request and SHALL offer no keys before the map exists.

#### Scenario: Completing an item before and after a listing
- **WHEN** a user completes `laboro index sync --item` with no library map, then runs `laboro item list --all` and completes again
- **THEN** the first completion offers nothing and the second offers the library's item keys with their titles

#### Scenario: Completing a quoted title
- **WHEN** a user completes `laboro index sync --item "Struct`
- **THEN** the titles starting with "Struct" are offered, each with its key

### Requirement: Library listings SHALL update the library map
Every item or collection listing the CLI or MCP server reads SHALL update `<cache_dir>/library/<library>.json`: a whole-library listing replaces that part of the map, a partial listing adds to it, and trashed collections are left out. The map SHALL be only a cache: a failed write SHALL not fail the command.

#### Scenario: A collection listing
- **WHEN** `laboro item list --collection Thesis` lists the collection's items
- **THEN** their keys and titles are added to the map, and the library's collections replace the map's collections
