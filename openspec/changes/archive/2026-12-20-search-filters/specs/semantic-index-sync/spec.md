## MODIFIED Requirements

### Requirement: The CLI SHALL search with a profile
`laboro index search QUERY` SHALL run a retrieval profile (`--profile`, default `[retrieval].default`) with `--limit` (default 10) and an optional `--filter` (a JSON filter object, as `zotero_semantic_search` accepts it) and print the hits (rank, score, item, pages, links and a text excerpt) and the search's spend, or with `--json` an object with `hits` (as `zotero_semantic_search` returns them) and `usage`. It SHALL take no lock and write nothing but its usage log line.

#### Scenario: Inspecting a profile
- **WHEN** `laboro index search "loss function" --profile notation` runs
- **THEN** the hits of the `notation` profile are printed
