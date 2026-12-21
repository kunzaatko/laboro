## Why

`laboro index search` printed each hit as loosely indented lines with the excerpt as one long line, hard to scan and unlike the other commands.

## What Changes

- Each hit is a block separated by a blank line: the rank and title in bold; a dim line with the first creator, year, pages (a run as a range), item key, level and score; the section path; the page link; the matched elements; and the excerpt in italics behind a dim bar, wrapped to the terminal.
- Lines are cut to the terminal width like other output; piped output keeps the layout without styles or wrapping.
- A threshold that dropped every hit is printed as a note.

## Impact

- `src/delivery/cli.rs` (`render_hits`, `pages_text`, `wrap`), `src/delivery/output.rs` (a test look); `docs/search.md`.
