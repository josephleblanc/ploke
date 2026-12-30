# Why the vector index costs four times as much for twice the items

2026-12-29, branch `wren/1-vector-index`. Release builds on one build machine, 384 dimensions, `m` 32 and `ef_construction` 200 as in
the app, batches of 32. Measured with [`tools/vector_lab`](tools/vector_lab/Cargo.toml): Cozo 0.7.6 with counters, apart from ploke.

## Answer

1. **For items that differ, the growth is that of HNSW itself.** Each new item is compared with nearly all others until there are
   about 1,000. Then the share falls: 62% of 2,000, 48% of 4,000, 33% of 8,000, 21% of 16,000. Twice the items need 4 times the
   comparisons up to 500 (the 10, 20 and 40 files of the task are 170 to 680 items). All distances together grow 2.9 times at 4,000,
   2.5 times at 16,000 and, in a plain HNSW, 2.3 times at 64,000. The cost of an item flattens slowly and never quite stops growing.
2. **More than 64 items with the same text are a second cause, a fault in Cozo.** Such an item costs about 65 times the distances
   of another, and a dropped link is never deleted, so that every visit reads more of them. It also makes the index **lose other
   items**. The generated packages of `xtask perf` have four such groups from 66 files on, which explains the jump at 80 files.
3. The made-up vectors of `new_mock` are a bad case: random in 384 dimensions, 3.5 to 3.8 times for each doubling from 1,000 on.
4. Beside the growth, Cozo needs about 15 times the time of a plain HNSW with the same number of distances, since it reads and decodes
   each vector from the store again for every item that is added.

No repair of the growth was built. Searches do not use the index since 2026-12-30, see "items lost after edits". What helps needs a decision of the owner (parameters, no index, Cozo, or another table).

## Growth

For each item added, in the last step of each size. "Links" are index rows read. Recall is the share of the true nearest that a search
finds, for `k` = `ef` = 160, which the app uses for 20 results (`top_k * 8`).

Vectors with clusters. Their local dimension (7.4) and nearest distance (0.59 of the mean) are those of the 187 vectors that a real
model made for `fixture_nodes` (7.2 and 0.56), compared at the same number of items.

| Items | Distances | same, plain HNSW | Vectors read | Links | ms | Total s (for twice) | Recall@20 / @160 | Search, ms |
|---|---|---|---|---|---|---|---|---|
| 500 | 892 | 891 | 373 | 3,489 | 2.3 | 0.8 | 1.000 / 1.000 | 2.3 |
| 1,000 | 1,356 | 1,354 | 713 | 4,358 | 3.4 | 2.5 (x3.1) | 1.000 / 1.000 | 3.2 |
| 2,000 | 1,986 | 1,986 | 1,235 | 5,257 | 4.6 | 7.2 (x2.9) | 1.000 / 1.000 | 4.7 |
| 4,000 | 2,796 | 2,798 | 1,911 | 6,219 | 7.2 | 21.6 (x3.0) | 1.000 / 0.999 | 7.3 |
| 8,000 | 3,630 | 3,624 | 2,632 | 7,158 | 11.5 | 67.7 (x3.1) | 1.000 / 0.998 | 10.6 |
| 16,000 | 4,359 | 4,346 | 3,278 | 7,928 | 13.0 | 172 (x2.5) | 1.000 / 0.996 | 12.7 |

Made-up vectors (`new_mock`), and all vectors equal:

| Items | mock: distances | ms | Total s | Recall@20 / @160 | equal: distances | dropped links read | ms | Total s |
|---|---|---|---|---|---|---|---|---|
| 1,000 | 1,914 | 4.1 | 2.9 | 1.000 / 1.000 | 131,507 | 56,767 | 54 | 42 |
| 2,000 | 4,265 | 7.3 | 10.2 | 1.000 / 0.996 | 131,881 | 103,960 | 80 | 122 |
| 4,000 | 9,611 | 13.5 | 37.1 | 0.990 / 0.979 | 132,211 | 236,283 | 164 | 451 |
| 8,000 | 21,050 | 26.0 | 141 | 0.956 / 0.928 | | | | |
| 16,000 | 39,232 | 43.7 | 490 | 0.903 / 0.833 | | | | |

Real packages, by the indexer of ploke with unchanged Cozo and made-up vectors: semver 168 items 0.1 s, syn 1,653 items 7.7 s, petgraph
2,338 items 14.3 s; generated files, 20 to 160: 0.5, 1.7, 8.6, 27.9 s (340 to 2,720 items). Between 40 and 80 files the groups
pass 64: 5.1 times. ash has 15,935 items. So it is a real cost at real sizes, not only at the start.

## Proof

- **Normal growth:** a plain HNSW written from the paper (`plain.rs`) takes the same number of distances within 1% from 500 to 16,000
  items, and the same recall: with clusters, and with made-up vectors if a new item gets 64 links as in Cozo. (The paper gives it 32:
  20,987 distances in place of 39,232 at 16,000 made-up vectors, no difference with clusters.)
- **Dropped links:** when a list is full, `hnsw_shrink_neighbour` marks the dropped link (`ignore_link`) and leaves it, and
  `hnsw_get_neighbours` reads it each time. With a Cozo that deletes it, equal vectors cost 32 ms for each item at 2,000 and at 4,000
  (before: 80 and 164), and twice the items cost twice as much (65 to 129 s). For vectors that differ this
  gains 0 to 17%, about the noise of a single run.
- **Reading vectors again:** the cache of vectors is made new for each item. Kept from item to item, and with dropped links
  deleted, 16,000 items take 99 s, not 172 (162 with the links alone), and the growth stays.
- **Equal texts:** the rule that chooses neighbours skips a candidate that is nearer to a chosen one than to the item. Between equal
  vectors all distances are 0, so nothing is skipped: each links to 64 others, and each of these lists is chosen anew, 2,016
  distances each. A list full of zeros drops every link to another item. What is added near the group is then linked to it, but
  nothing links back.

| Items | in groups over 64 | Items not found by their own vector | Recall@20 / @160 |
|---|---|---|---|
| ash, its real groups, clustered vectors | 756 of 15,935 (largest 161) | **272** | 0.96 to 0.99 / 0.97 to 0.98 |
| the same without equal texts | 0 of 13,586 | 0 | 1.000 / 0.996 |
| 160 generated files | 640 of 2,720 | **263** | 0.87 / 0.95 |

syn, tokio, petgraph, hyper and semver have no group over 22. Between 6 and 15% of the items of a package share their text with another.

## Found beside it

- **A search found items by code they no longer have.** Repaired, see the next section.
- The app leaves out hits with a squared distance over 100. Made-up vectors are about 256 apart, so with them the index gives no hits
  at all. Seen in the lab with the limit of the app, not in the app.

## Repaired: equal vectors (`wren/m-vectors`, 2026-12-30)

With items that macros make, more items share a text. Counted by `cargo run --release -p ploke-db --example equal_texts -- <folder>..`,
with vectors as in the first table above and equal ones for equal texts. "Lost": not found by their own vector, `k` = `ef` = 160.

| Package | Items (made) | Different texts | In groups over 64 (made) | Largest group | Lost: each item in the index | Lost: each vector once | Written in, s |
|---|---|---|---|---|---|---|---|
| syn 2.0.100 | 2,995 (1,246) | 2,662 | 103 (103) | 103 | 44 | 0 | 17.7 -> 11.6 |
| tokio 1.52.3 | 2,719 (750) | 2,448 | 0 | 10 | 0 | 0 | 12.1 -> 10.4 |
| ash 0.38.0 | 19,674 (3,739) | 13,713 | 4,216 (3,460) | 752 | 2,549 | 0 | 368 -> 159 |

One run each, before the methods of derives were left out. The numbers of lost items differ between builds: 44 and 74 in syn. The
times of ash were taken while tests ran on the same machine. Without vectors, ash takes 1.6 s to list and read in batches of 32, and 0.5 s to list for
keyword search.

The index is now over tables beside the table of embeddings, which stays as it was (`vector_index.rs`):

| Table | Holds |
|---|---|
| `<embeddings>_distinct {vector_id => vector}` | each different vector once, with the HNSW index |
| `<embeddings>_distinct_items {vector_id, node_id}` | the items that have it |
| `<embeddings>_distinct_places {node_id => vector_id}` | the same from the other side |

They have no history, are written in the script that writes the embeddings, and are made anew after loading. A search took the `k`
nearest vectors, then all their items; it reads the table of embeddings now, see "items lost after edits". A run asks the model once for each text.

- **This also replaces the repair of old hits below** (`while_deleted`, steps 2 and 3). A vector leaves the index when no item has it any
  more, and no history is deleted for that.
- **Turned down: embeddings that point to a table of texts** (option 3 below). It needs the texts of saved databases, or a model.
- **Turned down: one item of each group in the index, by a filter of the HNSW.** When that item goes, another has to take its place.
- **Repaired since: embeddings written while the index is made.** They were missing from search without a message. Each step now asks
  for the tables in its own transaction, and the tables are made before the earlier embeddings are read
  (`writes_between_the_steps_are_in_the_index`, and with threads `writes_while_the_index_is_made_are_in_it`).
- **Left:** vectors are stored twice, see below. A model that answers differently for the same text in two runs still makes groups of
  nearly equal vectors.

### Vectors are stored twice: sizes and ways out

Ploke's own packages, parsed one by one on 2026-12-30: 32,929 items with 29,721 different texts. Made-up vectors, one vector for each
text, no history. The code graph without vectors is a file of 269 MB. In MB (10^6 bytes):

| | 384 numbers: memory | file | 1,536 numbers: memory | file |
|---|---|---|---|---|
| embeddings | 56 | 69 | 208 | 272 |
| **second copy: each different vector once** | **50** | **62** | **187** | **245** |
| links of the HNSW index, of any length | about 184 | about 217 | about 184 | about 217 |

The links are calculated from 4,000 vectors of 16 numbers (24.8 MB in memory, 29.2 MB in the file). An index of all 29,721 vectors was not
made: it took more than 12 minutes. The two tables of items and places hold only IDs and were not measured.

The links also depend on how alike the vectors are. Cozo takes very long when many different vectors are exactly equally far from each
other: 21 s for 75 made-up ones, against under half a second for 100 random ones. Vectors of texts should not be like that (not checked), but those of tests can.

**Done: a saved file has neither the second copy nor the links.** Loading makes the index from the embeddings, so they were of no use
there. Lane `save` already removed them from the file, but SQLite kept their space: 800 vectors of 384 numbers took 10.7 MB with
an index and 1.8 MB without. Now the file is copied once more without them (`write_backup_to_path`). By the table, that is about 280 MB
less for ploke with 384 numbers and 460 MB with 1,536. While it saves, the larger file lies beside the new one.

In memory both copies are still there. The ways out:

1. **Embeddings name a vector instead of holding one.** 50 or 187 MB less in memory. The current vectors stay in `_distinct`. A
   vector that no item has now moves to a second table without an index, so that history stays; in one table with the index, old vectors
   would take places in a search again. It changes the table of embeddings of each model, about ten queries in `ploke-db`, and saved
   databases, which can be converted without a model.
2. **Only current embeddings name a vector, old ones hold it.** The same saving, and no second table, but each query of the
   history has to look in two places, and an edit has to write the old vector back before it goes.
3. **Leave it.** With 384 numbers the links are the larger part, so ways 1 and 2 save a sixth of what vectors take in memory, and with
   1,536 a third.

Suggested: leave it for now, and way 1 if a model with long vectors is used. It was not done, since it changes stored tables.

## Repaired: items lost after edits (`wren/m-vectors`, 2026-12-30)

After an edit, a search by meaning could miss items that nobody had edited. Check D18.2 of the app checks edits a macro in one package of
three: on the merge of that day it was wrong in 10 of 10 runs, with the repair right in 10 of 10. Making the index again brought the items back.

**Cause, read in Cozo's `runtime/hnsw.rs`:** links lead one way. `hnsw_remove_vec` deletes the links of a removed vector and does not join
those that hung on it; its comment says that this can disconnect the graph. A full list of links also drops a link from one side only. A search
starts at one entry point and follows links, so it never reaches what has no link that leads to it. No setting excludes that.

**The ways compared.** Release build, 384 numbers, one run each. "Lost" is the most items not found by their own vector among
160 hits, after single edits, edits of each third, and the removal of a third. 3,000: 1,000 of them searched.

| Way | Lost: 20 / 300 / 3,000 | Making the index: 300 / 3,000 | One edit: 300 / 3,000 | A third edited, 3,000 | Search: 300 / 3,000 |
|---|---|---|---|---|---|
| As it was: remove from the index | **7 / 4 / 3** | 0.3 s / 10 to 21 s | 2 to 3 ms / 6 to 13 ms | 4 to 13 s | 2 ms / 5 to 12 ms |
| `keep_pruned_connections: true` | 0 / 0 / 0 | 3 s / 75 s | 11 / 32 ms | 19 to 26 s | 7 / 13 to 20 ms |
| Old vectors stay as points without an item | 0 / 0 / 0 | as it was / 10 s | not noted / 5 ms | not noted | 2 to 3 / 6 to 7 ms |
| Make the index again after removals | not measured | as it was, after each edit | + the time of making | + the time of making | as it was |
| **Compare with every vector** | **0 / 0 / 0, by construction** | **none** | **0.4 / 0.5 ms** | **0.1 s** | **0.5 / 5 ms** |

- **Kept pruned links and old vectors that stay** lost nothing in these runs, but nothing guarantees it. The index took 88 MB, not 36, at
  3,000 random vectors with pruned links. Old vectors need a new index when there are many of them, which takes minutes for ash.
- **Making the index again** took 159 s for ash.

Costs of the comparison at the sizes of real packages, for the nearest alone, 384 numbers: 14,000 vectors (ash) 25 ms, 30,000 (ploke) 60 ms,
and 72 to 78 ms after everything was embedded again, since the history is passed over. The index needed 12.7 ms at 16,000 (table below).

The whole search as the app calls it (`search_similar_kinds`, all kinds, 160 hits, with the joins to files), middle of about 40 searches:

| | Items | 384 numbers | 1,536 numbers |
|---|---|---|---|
| semver, five versions | 168 | 7 ms | 7 ms |
| ash | 19,674 | 124 ms | 157 ms |
| ploke's own packages | 33,059 | 125 ms | 242 ms |

The same call with the index was not measured. Vectors are made up, with equal ones for equal texts. No item was lost in these searches.

**Built:** `nearest_items` in `vector_index.rs`. It takes the `k` nearest distances and all items at them, so a large group of equal texts does not
take the places of others. Tests: `every_item_is_found_after_edits` (20 to 20,000 items, random and grouped vectors; it failed before). A
test through the app with two files was tried and left out, since it also passed on the old code.

**No search of the app reads the index any more, and it is still made, kept up to date and held in memory.** Taking it out saves the time of making it
and, for ploke, about 230 MB of memory at 384 numbers. That is question 1 of the review of 2026-12-29, which the owner has not answered.
The repair is one commit and can be taken back.

## Repaired: hits by a vector that was replaced (`wren/1-old-hits`)

Steps 2 and 3 are replaced since 2026-12-30, see above. The measurements are of the repair as it was.

Through the app, the old code of an edited function found the function with its new text, in the first place and with full score, for
each of two models. Deleted and moved items were not shown, but their vectors stayed and took places. Now:

1. Each hit is joined with the current vector of its item, and dropped if they differ.
2. A vector that an edit retracts leaves the index. Cozo does that only for a deleted row, so the row is deleted and imported again
   (`while_deleted` in `hnsw_ext.rs`), after the edit is stored. History stays.
3. A new index leaves out the history. Cozo reads all of it: 60 to 79 s for 2,000 items after 200 edits, where the
   current vectors alone take about 7 s (table above).

2,000 items with clusters, each edit embeds a file of 30 items again and changes one of them. Searches near the edited file, `k` = `ef` =
160, by `vector_lab edits`. "Lost": items not found by their own vector among the first 10.

| | Edits | Places taken by old vectors | Current hits | Recall@20 / @160, near and elsewhere | Lost | Search, ms | To find 160 current hits | Removal for an edit, ms |
|---|---|---|---|---|---|---|---|---|
| only 1: old vectors stay | 20 | 139 | 21 | 0.85 / 0.45 | 10 | 3.8 | `k` 1,280, 26 ms | |
| | 200 | 159 | 1.4 | 0.26 / 0.10 | 836 | 4.4 | `k` 10,240, 216 ms | |
| **with 2** | 20 | 0 | 160 | 1.00 / 1.00 | 0 | 4.2 | `k` 160 | 2.6 |
| | 200 | 0 | 160 | 1.00 / 1.00 | 0 | 5.1 | `k` 160 | 4.7 |

- **Asking for more loses.** The unchanged items of an edited file get an equal vector with each edit. After 64 edits such a group is an
  island (the second cause above) and hides other items.
- **Making the index anew loses.** It takes seconds, and brings the history back unless that is taken out first.
- Removing seemed to leave the index whole (it does not always, see "items lost after edits"): no item was lost with 20 files edited in turn, with a file of 200 items (13 to 19 ms for an edit), or
  with 300 and 1,000 items. With 1,000 items every one could still be reached from the entry point. Embedding the 30 items again takes 120 to 170 ms, so removal adds about 2 to 3%.
- Steps 2 and 3 are not one transaction. If the import fails after the deletion, an error is given and the history of these vectors
  is lost; current vectors are not touched.

## Ways of searching by size of vector and workspace (`wren/m-vector-size`, 2026-12-30)

Measured for a decision of the owner; nothing in ploke changed. `cargo run --release -p ploke-db --example vector_ways -- <command>`,
4 cores, Cozo 0.7.6 unpatched, in memory. Vectors are made up, with clusters fitted to 187 real ones. Each figure is the middle of 40
questions in ms, from one run. Two runs of the same case differed by up to 1.6 times where Cozo reads much.

| | Way |
|---|---|
| **A** | Exact: Cozo compares with every current vector. What the app does since `e32f16877` |
| **H** | HNSW index of Cozo, `m` 32, `ef_construction` 200, as the app makes it |
| **S** | Split: an HNSW index that never changes after it is made, and a small table of the vectors written since, compared exactly |
| **M** | Exact, over a copy in memory outside Cozo: as f32, or short (one byte for each number, the best 200 compared again in Cozo) |

### What came out

1. **The index was slow mainly because of our own query.** `e69c37889` (2026-12-30, lane `vectors`) added a lookup that reads the whole table of
   embeddings. It makes the nearest 12 cost 7 to 29 times as much. The earlier query (`796c51eca`, nomon's) has no such lookup, and with it the
   index beats A 13 to 60 times for 12 hits, and 2 to 7 times for 160.
2. **With `ef` = 12 the index misses hits:** 0.91 to 0.99 of the nearest 12 on average, and for one question of 41 all of them (4,096 x 33,000, `m` 16).
   `ef` 160 found all 12 each time, and then costs as much as 160 hits.
3. **At equal recall a copy in memory was the fastest way at every size measured,** the short one even with one thread. It has no links that an edit could
   break. With `ef` 12, S is ahead of the short copy with 4 threads from about 8,000 to 15,000 items on for 1,536 numbers and more, by up to 1.9 times.
4. **S lost no item** in any test, but it gets slower with each changed item, and Cozo keeps every query waiting while it makes an index.
   A second database avoids that.

### Search time

First the nearest 12, then the nearest 160. S has `m` 16, `ef_construction` 64 and `ef` = hits. M takes the same time for both, so there is one figure.

| Numbers x items | A | H, query since `e69c37889` | H, nomon's query | S, nothing changed | S, 1,000 changed | M f32, 1 / 4 threads | M short, 1 / 4 threads |
|---|---|---|---|---|---|---|---|
| 384 x 3,000 | 9.1 / 8.9 | 4.8 / 9.6 | 0.7 / 4.4 | 0.8 / 4.3 | 2.2 / 15.3 | 0.1 / 0.05 | 0.7 / 0.7 |
| 1,536 x 3,000 | 12.7 / 12.5 | 7.4 / 15.7 | 0.9 / 5.9 | 1.5 / 6.1 | 3.3 / 11.9 | 0.5 / 0.2 | 1.2 / 1.0 |
| 4,096 x 3,000 | 26.5 / 27.0 | 14.6 / 27.6 | 1.7 / 11.0 | 2.5 / 12.7 | 6.8 / 24.2 | 2.4 / 0.7 | 2.3 / 1.9 |
| 8,192 x 3,000 | 52 / 52 | 28 / 54 | 3.1 / 21.3 | 4.5 / 21.4 | 13.9 / 47 | 7.5 / 2.1 | 4.4 / 3.4 |
| 384 x 15,000 | 46 / 44 | 38 / 54 | 1.3 / 11.4 | 1.1 / 8.1 | 2.4 / 10.7 | 0.9 / 0.3 | 1.2 / 1.0 |
| 1,536 x 15,000 | 84 / 101 | 44 / 59 | not run | 1.6 / 11.0 | 3.5 / 14.4 | 7.1 / 1.9 | 2.5 / 1.6 |
| 4,096 x 15,000 | 199 / 198 | 77 / 111 | 3.3 / 27.1 | 3.6 / 18.6 | 6.5 / 28.3 | 20.8 / 5.7 | 8.4 / 4.0 |
| 8,192 x 15,000 | 409 / 406 | not run | not run | 5.9 / 30.5 | 12.8 / 46 | 41.7 / 11.6 | 17.5 / 7.4 |
| 384 x 33,000 | 110 / 110 | not run | not run | 1.3 / 10.3 | 3.0 / 13.5 | 3.1 / 0.8 | 1.8 / 1.3 |
| 1,536 x 33,000 | 161 / 182 | not run | not run | 2.0 / 15.4 | 3.8 / 18.1 | 17.9 / 4.8 | 7.0 / 3.2 |
| 4,096 x 33,000 | 476 / 466 | not run | not run | 4.1 / 22.6 | 7.5 / 27.9 | 46 / 12.8 | 18.0 / 7.7 |
| 8,192 x 33,000 | 825 / 857 | not run | not run | not run | not run | 92 / 25 | 37 / 12.7 |
| 384 x 62,000 | not run | not run | not run | not run | not run | 8.2 / 2.3 | 2.8 / 1.7 |
| 1,536 x 62,000 | | | | | | 34 / 8.9 | 13.4 / 4.7 |
| 4,096 x 62,000 | | | | | | 85 / 23 | 32 / 10.5 |
| 8,192 x 62,000 | | | | | | 172 / 47 | 64 / 20.5 |
| 16,384 x 3,000 | | | | | | 16.4 / 4.6 | 10.3 / 6.9 |
| 16,384 x 15,000 | | | | | | 83 / 22.6 | 33.6 / 13.4 |

Not run, to save hours: S at 8,192 x 33,000, S with `m` 32 and `ef_construction` 200, H at 33,000 items, and all ways in Cozo at 62,000 items
and at 16,384 numbers.
In an earlier run H took 124 / 152 ms at 4,096 x 15,000 with the slow lookup, where this table has 77 / 111.

- **Recall.** A and M: 1.0 for every question. H: 0.965 to 0.99 for 12 hits, 0.996 to 0.999 for 160. S: 0.91 to 0.99 and 0.97 to 0.99.
- **S with `ef` 160 for 12 hits**, all found: 3.5, 6.2, 11.5, 26 ms (3,000 items), 7.8, 12.6, 18.6, 27 ms (15,000), 9.4, 14.8, 21.7 ms (33,000).
- **The app needs no 160 vectors today** (read, not measured). It takes 8 times the hits it shows, as slack for a filter by crate that comes
  later. Every search in `ploke-tui/src` asks for the whole workspace; only tests ask for one crate. The kinds searched are those with vectors.
- **The whole search** adds the lookup of kinds and files, about 22 to 24 ms in a graph of 42,490 items. With A it takes 145, 245, 474 and 924 ms at 33,000 items (384,
  1,536, 4,096, 8,192 numbers), with the f32 copy and one thread 24, 38, 69 and 114 ms.

### From which size on the index is ahead

Against A: at every size measured, once the slow lookup is gone. Against the copy in memory, items from which S is ahead with nothing changed. Read between the measured sizes, so rough:

| Numbers | 12 hits, `ef` 12 (misses some): f32, 1 thread | f32, 4 threads | short, 4 threads | 12 hits, all found (`ef` 160): f32, 1 thread | f32 or short, 4 threads |
|---|---|---|---|---|---|
| 384 | 17,000 | 45,000 | 33,000 | not reached | not reached |
| 1,536 | 5,000 | 13,000 | 15,000 | 27,000 | not reached |
| 4,096 | 3,000 | 9,000 | 10,000 | 13,000 | not reached |
| 8,192 | below 3,000 | 7,000 | 8,000 | 10,000 | not reached |

"Not reached": the copy was ahead at 33,000 items, or at 15,000 for 8,192 numbers. S was measured up to 33,000 items, so 45,000 is a guess from its slow growth.

### Where the time goes

The index does compare with far fewer vectors. For 160 hits it is 1,435 to 1,560 at 3,000 items and 2,970 to 3,090 at 15,000; for 12 hits about 250 and 420.
But one comparison through Cozo is dear:

| 160 hits | 384 x 15,000 | 4,096 x 15,000 |
|---|---|---|
| f32 copy, all 15,000 compared, 1 thread | 0.9 ms, 0.06 us each | 21 ms, 1.4 us each |
| Index in Cozo, about 3,000 compared | 11.4 ms, 3.8 us each | 27 ms, 8.8 us each |
| **The same links, walked in plain memory** | **0.5 ms** | **4.8 ms** |

The walk in plain memory found the same hits as Cozo in 41 of 41 questions (40 in one case). So HNSW does give the gain one expects of it, and Cozo's tables
take most of it back: about 25 times at 384 numbers, 5 to 6 times at 4,096. An HNSW outside Cozo would be as fast as the third row; it was not a candidate here.

- **Index in Cozo, 4,096 x 15,000, 27 ms.** Reading the same 3,086 vectors in a query of its own takes 12.8 ms and the 6,689 rows of links 5.4 ms. Both
  figures include up to 5 ms for handing over the IDs. The rest was not taken apart. By reading: keys are copied and hashed for each link.
- **The slow lookup.** `::explain` shows `stored_mat_join` for the query since `e69c37889`: Cozo copies the whole table, since the
  given columns (`node_id`, `vector`) do not stand at the start of the table without a gap. If the vector is compared after the lookup, it is a `stored_prefix_join`, and 12 hits take 0.9 instead of 4.8 ms (384 x 3,000) and 3.8
  instead of 77 ms (4,096 x 15,000).
- **A, 4,096 x 15,000, 197 ms:** walking the rows 16, reading the vectors out of them 142, distances 28, collecting 11. Of A too, most is reading.

### S: edits, and when to make a new index

15,000 items, 12 / 160 hits, ms:

| Numbers | Nothing changed | Near a file edited 200 times | 1,000 items changed | 3,000 | 5,000 |
|---|---|---|---|---|---|
| 384 | 1.1 / 8.1 | 2.8 / 15.9 | 2.4 / 10.7 | 5.4 / 18.4 | 7.3 / 19.6 |
| 1,536 | 1.6 / 11.0 | 3.8 / 21.8 | 3.5 / 14.4 | 7.0 / 21.9 | 12.5 / 56 |
| 4,096 | 3.6 / 18.6 | 8.5 / 38.8 | 6.5 / 28.3 | 15.0 / 73 | 26 / 53 |
| 8,192 | 5.9 / 30.5 | 10.3 / 65 | 12.8 / 46 | 33 / 109 | 51 / 100 |

At 33,000 items: 1,000 / 3,000 / 11,000 changed give 3.0, 5.1, 24 ms for 12 hits (384 numbers), 3.8, 9.5, 31 (1,536) and 7.5, 16.9, 55 (4,096).

- **Items lost: 0** in every step: one file edited 20 and 200 times, up to 11,000 items changed, a third edited three times, a third deleted, ten items
  edited 100 times (20 to 3,000 items, 384 numbers; 1,000 random ones of 1,536). H with removal lost up to 15 of 20, 4 of 40, 2 of 200 and 4 of 1,000 there.
- **Why it slows down:** the small table is compared in full, and old vectors take places in the index, so the search asks for more and again if too few are left.
  When all items had changed, a search took 47 to 141 ms at 3,000 items, longer than A.
- **The limit.** A new index never pays by the total of time: at 4,096 x 33,000 it takes 282 s, and 1,000 changed items add 3.4 ms, so 83,000 searches would have to
  follow. The limit is how long one search may take. **At about 1,000 changed items the nearest 12 take twice as long, at 15,000 and at 33,000 items;** at
  3,000 it is 4 to 5.5 times.
- **How often that is.** Ploke has 0.063 items for each line. An item that is edited again does not count again.

| Lines | Items | 1,000 changed items | 3,000 changed items | A fifth of all items |
|---|---|---|---|---|
| 200,000 | 12,500 | 8% | 24% | 2,500 items, 40,000 lines |
| 500,000 | 31,400 | 3.2% | 10% | 6,300 items, 100,000 lines |
| 1,000,000 | 62,700 | 1.6% | 4.8% | 12,500 items, 200,000 lines |

  1,000 items are about 16,000 lines. So a fixed share, such as a fifth, is too much for a large workspace; a fixed number fits.
- **What counts as changed.** All items of an edited file lose their vectors, also those whose text is the same (`write_update` in `store_crate.rs`; measured: 9 items for one added
  function). If the model gives exactly the same vector again, the index can keep it. If it varies a little, the whole file counts.

### Making the index, and who waits

| | Seconds |
|---|---|
| `m` 16, `ef_construction` 64, in batches, 3,000 items (384 / 1,536 / 4,096 / 8,192 numbers) | 4.2 / 5.9 / 11.7 / 19.9 |
| the same, 15,000 items | 41 / 58 / 104 / 198 |
| the same, 33,000 items | 138 / 172 / 282 / not run |
| `m` 32, `ef_construction` 200, with the embeddings, 3,000 items | 14 / 18 / 34 / 54 |
| the same, 15,000 items | 165 / 228 / 375 / not run |
| the same links made in plain memory, `m` 32 and 200: 384 x 15,000, 4,096 x 15,000 | 5.8, 67 |

- **Cheaper parameters** (16 and 64) take a quarter to a third of the time, and recall for 160 hits falls from 0.996 to 0.98 at 15,000 items. Making it at once instead of
  in batches made no clear difference (15% slower to 25% faster).
- **While `::hnsw create` runs, every other query of that database waits:** 11 s for 384 x 3,000 (32 and 200), 47 s for 384 x 15,000 (16 and 64), each time
  the whole time. The place is `transact` in Cozo's `storage/mem.rs`: a write takes the one lock over the whole store
  (`self.store.write()`) and holds it until the transaction ends. The locks for each table in `runtime/db.rs` come on top and are not the cause. Making the index in batches
  lets others in between two batches.
- **A second database avoids it, but not by copying.** `import_relations` and `import_from_backup` refuse tables of an index (`ImportIntoIndex`), and `restore_backup` needs an
  empty database. But the second database can stay where it is and answer the vector searches, and a new one takes its place when it is ready.
  Measured: while a second database made an index (4.2 s and 9.3 s; 3,000 items, 384 and 4,096 numbers), a query of the first never waited longer than 0.5 ms. Not built
  or measured: the search across two databases, and two indexes in memory while the new one is made.

### Memory, and time to fill

MB beside the table of embeddings, which stays in Cozo and has about the size of the f32 copy:

| Numbers x items | M f32 | M short | S (own copy of the vectors, and links) | M filled after loading, f32 / short, s |
|---|---|---|---|---|
| 384 x 33,000 | 53 | 14 | 317 | 0.1 / 0.1 |
| 1,536 x 33,000 | 205 | 52 | 473 | 0.3 / 0.4 |
| 4,096 x 33,000 | 543 | 137 | 814 | 0.6 / 0.7 |
| 8,192 x 33,000 | 1,084 | 272 | not run | 1.5 / 1.4 |
| 8,192 x 62,000 | 2,036 | 509 | not run | 3.1 / 2.9 |

The links do not depend on the length: about 14 MB for 3,000 items and 115 for 15,000 with `m` 32, and 105 and 265 for 15,000 and 33,000 with `m` 16.

### What each way costs and risks

| Way | One item written | Costs | Risks |
|---|---|---|---|
| A | 0.8 to 2.3 ms | nothing beside the embeddings | too slow for large workspaces with long vectors |
| H, removing old vectors | 9 to 33 ms; a file of 30 items 0.2 to 1 s | links, second copy | **loses items after edits**; waiting while it is made |
| H, old vectors stay (B) | about as H; a file of 30 items 55 to 220 ms | grows with each edit | after 10 items of 3,000 were edited 100 times, a search near them took 49 instead of 5 ms |
| S | 0.6 to 6.7 ms | links, second copy, a new index now and then | misses hits with a small `ef`; slower near edited files; needs a second database, or everything waits |
| M f32 | not measured | memory as the embeddings | the copy has to follow every write; grows with every item |
| M short | not measured | a quarter of that | as M f32; the first pick is by rounded numbers: no miss in 41 questions at each size, but no proof |

### Other questions

- **Lines on 139 of 160 places and 836 lost items, and "0 lost" for the same way.** Both hold. The first was measured before `e69c37889`: each edit
  added equal vectors for the 29 unchanged items of a file, and groups of over 64 hide others. Since each different vector is stored once, an
  unchanged vector stays one point. For a model that varies a little, B was not measured on the new tables; S was, with a variation of 0.001, and lost nothing.
- **Space of history.** A file of 50 items edited 200 times leaves 34 MB in the table of embeddings with 384 numbers (current: 0.09 MB) and 660 MB with 8,192 (1.65 MB). The row that
  retracts a vector holds it too, so each edit writes it twice. No way of searching changes that.
- **Vectors of other lengths than 1.** Cozo's distance here is squared Euclidean, which orders like cosine only at length 1. Share of the nearest 160 by cosine that is found: 0.84 with
  lengths from 0.9 to 1.1, 0.5 from 0.5 to 2, and with 20 to 30 practically no hit, because of the limit of 100. The local model gives length 1; the code for OpenRouter,
  OpenAI and Hugging Face does not check it. Dividing by the length when a vector is stored, and doing the same with the question, would settle it for all ways.
- **Two models for the same items.** Each search reads only the table of its own model. An edit takes the old vectors away for both, and only the active model gets new ones: the other
  lacked 10 of 188 items until it was made active and embedded again. No wrong hits.
- **Cozo's side.** Its maintainer says in issue 92 that HNSW and time travel cannot be combined; an index over a table without history, as `_distinct` is, is the way
  around that. In issue 128, 50,000 vectors of 48 numbers take nearly 5 minutes, against under 10 s in Milvus. He says it "shouldn't be this slow"; no fix is given there.

### Not verified

- Real vectors at these sizes: only 187 are on the machine, and questions are drawn like the items. With those 187, S and the f32
  copy lost nothing; the short copy was not run on them.
- Random vectors only in the test of edits (1,000 of 1,536 numbers): 160 hits took H 8.2 ms, S 7.2 and A 3.1.
- M beside a running app: how writes reach the copy, and its cost while others use the processor. The copy uses AVX2 where the processor has it.
- The first runs of M at 3,000 and 15,000 items were up to twice as slow for some sizes. The cause is not known; they were repeated twice, and the table has the repeats.

## Options

| | Build, 16,000 items | One search | Recall@20 / @160 | Price and risk |
|---|---|---|---|---|
| 0. As now | 172 s; 177 MiB beside 31 MiB of vectors | 12.7 ms | 1.000 / 0.996; ash 0.96 to 0.99 / 0.97 to 0.98 | lost items stay |
| **1. No index: a query reads all current vectors** | 0 | 98 ms (2,000 items: 11, 4,000: 23, 8,000: 47) | 1 / 1 | slower search in large workspaces; 1,536 dimensions take 3 times as long |
| 1b. The same, over a copy of the vectors in memory | 0; about 25 MiB | 2.2 ms | 1 / 1 | the copy must follow every write |
| 2. `ef_construction` 100 | about 55% of now | as now | at 8,000: 1.000 / 0.997 (now 0.998) | one number; same growth, lost items stay |
| 2b. `m` 16, `ef_construction` 64 | 28 to 35% | 0.7 to 0.8 of now | at 8,000: 1.000 / 0.988 | loses a little |
| 3. Each text embedded once: a table text to vector, and one item to text | ash: 15% fewer vectors | as now | as without equal texts | new tables, databases made again; fewer calls to the model; the growth stays |
| 4. Repair Cozo: keep the cache, delete dropped links | 99 s | as now | as now, items still lost | an own copy of Cozo to look after; the growth stays |

`m` 16 alone saves nothing (52.7 s against 56.5 at 8,000). `m` 8 with 20 is fast and finds 0.81 of 160 in ash.

Turned down: other batches or building the index last (same growth); one row with a list of vectors, for which Cozo keeps the cache (each
other vector then decodes the whole row; read, not measured); writing index rows ourselves (Cozo refuses imports into an index); a
small random change to equal vectors (hides the cause, and stores what the model did not say).

**Proposal: option 1.** (Since 2026-12-30 searches work this way; the index itself is still made.) It is exact, repairs the fault with equal texts, and can filter by crate and kind before it takes the nearest, where the
index first takes 160 of everything. For five of the six packages a search takes up to 13 ms. For ash it takes 85 ms more, which is
less than the call that embeds the question; the time to build pays for about 2,000 searches. If dependencies are indexed as full packages (task 5), 1b follows
behind the same function. Until then option 2 is a change of one number.

## Not verified

- Real vectors of a large crate: the clusters were fitted to 187 vectors. Texts that are nearly equal, as in ash, may be denser.
- Recall is for queries drawn like the items, not for questions in words. Levels are random, so recall with equal texts differs between
  builds (0.96 and 0.99).
- Option 1 inside `search_similar_kinds` is measured since, see "items lost after edits".

The program for these measurements, `crates/ploke-db/examples/vector_ways.rs`, is on branch `wren/m-vector-size` (`3b40f68bd`) only.
