## MODIFIED Requirements

### Requirement: Only unscoped sync SHALL delete absent attachments
`sync --all` SHALL delete points of attachments that are indexed in the collection but absent from the complete listing. It SHALL delete nothing when the listing is empty or when any parent's attachment listing failed. When the deletion set exceeds half of the indexed attachments and more than 10 attachments, it SHALL refuse to delete unless `--force` is given. Selector-scoped syncs SHALL NOT delete points of absent attachments.

#### Scenario: Incomplete listing
- **WHEN** listing the attachments of any parent item fails during `sync --all`
- **THEN** no points of absent attachments are deleted and the run reports that deletion was skipped because the listing is incomplete

#### Scenario: Attachment trashed in Zotero
- **WHEN** an indexed PDF is deleted from Zotero and `sync --all` runs
- **THEN** its points are deleted

#### Scenario: Suspicious listing
- **WHEN** the local API returns only 3 of 200 indexed attachments
- **THEN** no points are deleted, the run reports the refused deletion count, and the exit status is non-zero

## ADDED Requirements

### Requirement: Every sync SHALL remove trashed items
Every sync and rebuild SHALL list Zotero's trash and delete the points of indexed attachments and items in it, or whose parent item is, whatever the selection, without the absence guard. `index status` SHALL count them.

#### Scenario: Trashed paper outside a scoped sync
- **WHEN** an indexed paper is moved to Zotero's trash and `index sync --item OTHER` runs
- **THEN** the trashed paper's points are planned as `delete … in trash` and deleted

#### Scenario: Trashed parent
- **WHEN** an item is trashed but its PDF attachment is not
- **THEN** the attachment's points are deleted
