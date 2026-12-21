## Why

An agent reported that moving an attachment to another item failed. Zotero's local API handles it, but Laboro got three things wrong:

- `patch_item` with `{"parentItem": false}`, which makes an attachment or note standalone, was rejected before it reached Zotero.
- `attach_file` reported the attachment's version from before the upload registration, so the next write with that version conflicted (e.g. attach, then move).
- Nothing in the tool told the agent that moving an item is a `patch_item` of `parentItem`.

## What Changes

- `parentItem` in an item patch accepts a key or `false`.
- `attach_file` returns the version after the upload registration.
- The `changes.fields` schema names `parentItem` as the way to move or detach an attachment or note.

## Impact

- `openapi/zotero-web-api.json` (`ItemPatch.parentItem`), `src/zotero/service.rs`, `src/zotero/driver.rs`, `src/zotero/contracts.rs`.
- The `zotero_write_items` tool surface (one schema description).
