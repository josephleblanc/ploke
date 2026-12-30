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
