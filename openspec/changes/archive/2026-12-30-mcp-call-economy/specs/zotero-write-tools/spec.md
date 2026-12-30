## ADDED Requirements

### Requirement: Tag updates SHALL not mix replacing with adding or removing
An `update_tags` operation SHALL either replace the tags (`set`) or change them (`add`, `remove`); combining `set` with `add` or `remove` SHALL fail that operation as invalid, writing nothing for it.

#### Scenario: set with add
- **WHEN** an `update_tags` operation has `set` and `add`
- **THEN** the operation fails as invalid and the item's tags are unchanged
