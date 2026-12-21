## ADDED Requirements

### Requirement: Attachments and notes SHALL move by their parent
A `patch_item` whose fields set `parentItem` SHALL move an attachment or note: a key moves it under that item, `false` makes it standalone. The `changes.fields` schema SHALL say so.

#### Scenario: An attachment moves to another item
- **WHEN** a caller patches an attachment with `{"parentItem": "KEY"}`
- **THEN** the attachment becomes a child of item KEY

#### Scenario: An attachment becomes standalone
- **WHEN** a caller patches an attachment with `{"parentItem": false}`
- **THEN** the patch reaches Zotero unchanged and the attachment has no parent

### Requirement: A new attachment's version SHALL be current
`attach_file` SHALL report the attachment's version after its file is registered, so a following write with that version does not conflict.

#### Scenario: Attach, then move
- **WHEN** a caller attaches a file and then patches the attachment with the returned `new_version`
- **THEN** the patch succeeds
