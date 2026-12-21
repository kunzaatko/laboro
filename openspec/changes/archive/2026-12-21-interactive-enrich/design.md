## Context

`operation::enrich` plans every item (lookups, merge, PDFs), then `apply` patches all planned items and `attach_missing_pdfs` attaches PDFs afterwards. A web writer replans each item against a fresh read before its patch.

## Decisions

- **Review hook in the operation.** `enrich` takes an optional review: called with an item's plan before its write, it returns a decision: apply a selection (the fields to fill, the conflicting fields to overwrite, whether to attach the PDF), skip, or stop. Without a review, every planned change except overwrites is applied, as today. The operation stays free of terminal code; the CLI implements the review.
- **Write per item.** The write loop handles one item at a time: review, patch, then its PDF. Stopping marks the remaining planned items `declined` and writes nothing more.
- **Replanning keeps the selection.** When a web writer replans an item, the fresh plan is filtered to the reviewed selection: a deselected fill stays unwritten, and a selected overwrite is applied only if the field still differs.
- **Blocking terminal input.** The CLI's review runs inside `tokio::task::block_in_place`; the live display is cleared before each prompt and the result line printed after each write.
- **No new dependency.** The prompt and the checkbox list are drawn with `console` (`Term::read_key`, `clear_last_lines`), already used by the display. A checkbox list with `j`/`k`/`g`/`G`/space/Enter/Esc is about a hundred lines.
- **`declined`.** A new `EnrichStatus` variant, counted in the summary; not a failure.

## Risks

- Overwriting creators replaces the whole creator list. The checkbox line shows both lists.
