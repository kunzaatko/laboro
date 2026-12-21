## 1. Configuration

- [ ] 1.1 `[tags]` grammar, defaults, validation and sample

## 2. Exclusion

- [ ] 2.1 Drop excluded parents and attachments in planning; withdraw their keys with the reason `excluded`
- [ ] 2.2 Remove their points in every sync; count them in status

## 3. State tags

- [ ] 3.1 Item states per index from a plan (status) and from a run's outcomes (sync)
- [ ] 3.2 Write changed tag sets after a sync and on `index status --tag`; warnings on conflicts
- [ ] 3.3 Keep state tags out of the payload

## 4. Surface

- [ ] 4.1 Docs: configuration and indexing pages
- [ ] 4.2 Tests: exclusion in planning, removal reasons, state combination, tag set diff, payload stripping
