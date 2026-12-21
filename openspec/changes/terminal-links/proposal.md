## Why

Commands print `zotero://` links (search hits), PDF URLs (`item add`, `item enrich`, the review) and endpoint URLs (headers, `index status`) as plain text, so they have to be copied to be opened.

## What Changes

- On a terminal with colours, every `http(s)://` and `zotero://` URL in rows, headers, status, logs and search hits is printed as an OSC 8 hyperlink showing the URL itself. Plain, piped and `--json` output is unchanged.
- Trailing sentence punctuation stays outside the link; a shortened line keeps its link's whole URL.

## Impact

- `src/delivery/output.rs` (`Look::linkify`, applied in `render_row`, `key_values` and log lines), `src/delivery/cli.rs` (search hits); `docs/cli.md`.
