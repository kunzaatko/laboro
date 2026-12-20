---
icon: lucide/clipboard-check
---

# Evaluation

[`laboro index eval`](indexing.md#index-eval) tells you whether one setup
retrieves better than another on *your* library: a chunk size, a vector, a
fusion weight, a reranker, element prefetches. It is only as good as its query
file. This page is about writing that file so that the numbers mean something,
and about reading the numbers once you have them. The format itself is in
[`index eval`](indexing.md#index-eval).

## What a query file is for

A query file is a list of questions you would ask, each with the passages that
answer it. Eval runs every question through each retrieval profile and checks
where the answering passages land. The answer unit is the passage (a chunk of
about 1,600 characters with its pages), because that is what
`zotero_semantic_search` returns and what a model reads.

Keep two files apart in your head, even if they are one file on disk:

- the **dev** queries, which you look at, rerun and tune against as often as you
  like;
- the **test** queries (`split = "test"`), which you run only to confirm a
  decision you already made on dev (`index eval --split test`).

Once you have tuned against a query, its result no longer tells you how a new
question would fare. A test split of a quarter to a third of the queries keeps
one honest check in reserve. Eval runs the dev queries unless you pass
`--split test` or `--split all`.

## Writing queries

### Write from the papers, not from the index

Read a paper (or the part you know well) and write the questions a reader
would ask of it, then find the pages that answer them. Do not start from what
search returns: a query written to match a hit you have seen measures your
memory of that hit, and every profile that returns it looks good.

Good habits:

- **Paraphrase.** Ask the way you would ask a colleague, not with the sentence
  from the paper. "How do they keep the reconstruction from drifting between
  frames?" rather than "temporal regularisation term".
- **Vary the specificity.** Some questions name a symbol or a dataset, some
  only describe an idea. Real questions are of both sorts.
- **Spread over papers and sections.** A dozen questions about one paper's
  method section mostly test that section's chunks.
- **Include questions the library cannot answer** (`answer = false`). They
  tell you whether a [relevance threshold](search.md#relevance-threshold)
  abstains when it should; without them, a threshold looks free.

### LLM-drafted queries

A chat model can draft many questions quickly from a paper's text. They are
useful as a start, but they share a bias: the model writes with the passage in
front of it, so its questions reuse the passage's own words. Keyword search
(BM25) then finds them easily, and a set full of them favours lexical matching
over what users actually ask. If you draft with a model:

- give it a section or a page, not a chunk, so its wording is less tied to one
  passage;
- ask for questions "as a reader who has not seen the text would ask them";
- rewrite each one in your own words, and drop those you would never ask;
- check every answer location yourself: models invent page numbers.

Keep a `kind` (for example `drafted`) on such queries if you mix them with your
own, so you can see whether the two groups disagree.

### Query kinds

`kind` is a free label; eval reports recall@10 per kind. Use it to cover the
kinds of question your library raises, and to see where a change helps or
hurts. Kinds that have been useful:

- `equation`: the answer is a display equation ("the loss that combines the
  data term and the total-variation prior");
- `notation`: what a symbol means;
- `figure`, `table`: the answer is a plot or a table ("which method has the
  lowest error on the second dataset");
- `method`, `concept`: the answer is prose;
- `off-topic`: unanswerable questions (`answer = false`).

**Plain-text queries guard element prefetches.** A profile that prefetches
equation, figure or table vectors can push a good prose passage down when an
element happens to match the query's words. Keep enough `method` and `concept`
queries (a third of the set is a good share) to see that: a change that helps
`figure` queries but costs `concept` queries is not an improvement.

### Several passages and grades

A question often has more than one good answer: the equation and the paragraph
that explains it, the figure and the results section that discusses it, the
same result in two papers. List each as a passage; a hit on any of them counts
for recall and MRR. Then grade them:

| `grade` | Meaning |
|---|---|
| 3 | the answer itself: someone reading only this passage has it |
| 2 | most of the answer, or the answer without its context |
| 1 (default) | related and useful, but not enough on its own |

nDCG@10 uses the grades: finding the grade-3 passage first scores higher than
finding a grade-1 passage first. A query with one passage scores as before, so
grades can be added to an existing file a query at a time.

Grade only what you have read. An unlisted passage that answers the question
counts as a miss, which is safer than guessing; when you notice one (a hit at
rank 1 that eval calls a miss), add it.

`contains` narrows a passage to the chunk that holds a phrase, when a page
holds several chunks. Pick a phrase of the answer itself, short and without
LaTeX, since MinerU's spacing in formulas varies.

### Elements

`element = "equation 3"` (or `"figure 2"`, `"table 1"`) names the equation,
figure or table that answers the question, with its number as the paper prints
it. Eval reports `element@10`: the share of such queries where a relevant hit
in the first 10 shows that element. It tells you whether search not only finds
the passage but also points at the element in it, which is what a model needs
to open a figure or quote an equation. Add it to the queries whose answer is
an element; leave it out of prose questions.

## Reading the results

### Noise

Retrieval is not perfectly repeatable. Approximate nearest-neighbour search,
fusion ties and reranker batching move a few hits between runs. On the
48-query set behind the [Benchmarks](benchmarks.md#retrieval), rerunning the
same profile moved **one query at rank 1** (recall@1 between 0.667 and 0.688),
and once a query by one rank. Run every comparison twice; a difference smaller
than what two runs of the same profile show is not a difference.

### How many queries a difference needs

One query moves recall@k by 1/n: 0.021 with 48 queries, 0.010 with 100, 0.005
with 200. The averages hide which queries moved, so compare **per query**:
count the queries that got better and those that got worse, and ignore the
ones that did not move. If the change did nothing, each moved query is a coin
flip. A change is convincing (a sign test at the 5% level) only when the moved
queries go one way at least this often:

| Queries that moved | Need at least, in one direction |
|---|---|
| 6 | 6 |
| 10 | 9 |
| 15 | 12 |
| 20 | 15 |
| 30 | 21 |
| 40 | 27 |

With 48 queries a typical change moves five to ten, so only near-unanimous
changes are distinguishable from noise. That is why a larger set matters:
aim for **150 to 300 queries** before deciding between setups that differ by a
few points, and keep at least 20 queries in each kind you want to read on its
own. Per-kind numbers over 5 or 8 queries say where to look, not what is true.

### Ablate one change at a time

Change one thing per profile, and keep the rest identical: the same index, the
same candidates, the same fusion. When two changes are measured together and
the result improves, you cannot tell whether both helped or one helped and the
other hurt. A ladder works well: a baseline, then each step adding one change
to the best previous step, all as profiles of one configuration and one
`index eval --all-profiles` run (see the
[retrieval profile ladder](benchmarks.md#retrieval-profiles)).

Indexing changes (chunking, enrichment, vector text) need their own index or
vector; define them side by side in one evaluation configuration so that one
sync builds them all.

### Then confirm on test

When dev says a change helps, run the test split once with the old and the new
profile. If test agrees, adopt it; if it does not, the dev gain was probably
tuned to the dev queries. Do not tune further against test.

## Keep the query file private

A query file describes what you read and what you work on, and its `contains`
phrases quote your papers. Keep it outside the repository you work in (for
example next to your configuration, in `~/.config/laboro/`), do not paste it
into issues or chats, and do not send it to a hosted model. Eval itself sends
each query's text only to the embedding endpoints and rerankers of the profiles
you run, as search does; the [usage log](indexing.md#the-usage-log) records no
query text.
