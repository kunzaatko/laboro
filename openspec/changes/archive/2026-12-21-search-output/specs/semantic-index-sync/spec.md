## MODIFIED Requirements

### Requirement: The CLI SHALL search with a profile
`laboro index search QUERY` SHALL run a retrieval profile (`--profile`, default `[retrieval].default`) with `--limit` (default 10) and an optional `--filter` (a JSON filter object, as `zotero_semantic_search` accepts it) and print the hits and the search's spend, or with `--json` an object with `hits` (as `zotero_semantic_search` returns them) and `usage`. It SHALL take no lock and write nothing but its usage log line.

#### Scenario: Inspecting a profile
- **WHEN** `laboro index search "loss function" --profile notation` runs
- **THEN** the hits of the `notation` profile are printed

## ADDED Requirements

### Requirement: Search hits SHALL print as blocks
`laboro index search` SHALL print each hit as a block, separated by a blank line: the rank and title; the first creator, year, pages (a run of pages as a range), item key, level and score; the section path; the link; the matched elements; and the excerpt behind a bar, in italics on a styled terminal and wrapped to its width. Lines SHALL fit the terminal's width.

#### Scenario: Reading the hits on a terminal
- **WHEN** a search prints a chunk hit on pages 117 and 118 to an 80-column terminal
- **THEN** its block shows `pp. 117–118` and no line is wider than 80 columns
