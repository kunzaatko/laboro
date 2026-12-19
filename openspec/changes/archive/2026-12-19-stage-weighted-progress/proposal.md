## Why

The live indexing display is hard to read and its numbers are not all genuine:

- The overall bar counts pages a second time next to the extraction bar, and its pages stayed at zero until a document finished every stage.
- Early versions estimated progress from benchmark defaults rather than from the run; the user rejected anything not measured.
- Times tick once a second while showing tenths, and their format differs from `index status`.
- The configuration header wraps on narrow terminals once several indexes or endpoints are configured.
- Document titles blend into the rest of the line, and the write stage gets a bar although Qdrant writes take milliseconds.

## What Changes

- **Stage bars:** extraction (pages), enrichment and embedding (queued requests and chunks), each with its own time left once a first unit has completed. No write bar.
- **Overall row:** a percentage of the estimated total time (elapsed ÷ (elapsed + time left)), with elapsed and time left; the time left is composed stage by stage. A moving wave replaces any bar whose time is not known yet.
- **Item list:** below the bars, one line per document in flight: spinner, its clock since it was queued, italic title, pages and its stages (`extracted ✓, enriching 10/30, embedding 5/100`). A finished line shows ✓, stops its clock, fades and disappears.
- **One document:** only its item line and the elapsed time.
- **Times:** one duration format everywhere, ticking every 100 ms while tenths of a second show.
- **Header:** indexes and embeddings as a tree, one setting per line.
- **Other commands:** `extract`, `rebuild`, `eval`, `item enrich` and `item add` use the same layout with their own stages. Piped output is unchanged.

## Capabilities

### Modified Capabilities

- `semantic-index-sync`: the live display, its estimates and the header.

## Impact

`src/delivery/{meter,output}.rs`, `src/format.rs`, the event calls in `src/semantic/{sync,extract,eval}.rs` and the translation operation, docs (indexing, items). Piped output, JSON and the summary lines are unchanged.
