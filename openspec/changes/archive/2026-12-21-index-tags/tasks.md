## 1. Configuration

- [x] 1.1 `[tags]` grammar, defaults, validation and sample

## 2. Exclusion

- [x] 2.1 Drop excluded parents and attachments in planning; withdraw their keys with the reason `excluded`
- [x] 2.2 Remove their points in every sync; count them in status

## 3. State tags

- [x] 3.1 Item states per index from a plan (status) and from a run's outcomes (sync)
- [x] 3.2 Write changed tag sets after a sync and on `index status --tag`; warnings on conflicts
- [x] 3.3 Keep state tags out of the payload

## 4. Surface

- [x] 4.1 Docs: configuration and indexing pages
- [x] 4.2 Tests: exclusion in planning, removal reasons, state combination, tag set diff, payload stripping
