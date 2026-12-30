# Time and memory: start, nomon, wren, merged

Lane `speed` of [MERGE.md](MERGE.md). The tables below the text are made by [`tools/speed`](tools/speed/table.pl); do not edit them here,
edit `tools/speed/text.md` and run step 4.

@@STATE@@

## Run it again for a new commit of merged

From the root of this worktree. Steps 2 and 3 go to the build machine. On a new machine the build takes about 8 minutes (measured for the first
version built), later 2.7. Step 3 took 12.3 minutes, and since then nomon no longer runs `petgraph` in it, which took one more.

```bash
# 1. local: the sources of merged, beside the driver (another commit works too)
bash docs/active/agents/2026-12-27_project-survey/tools/speed/prepare.sh merged wren/merged
# 2. build (in the background, more than 2 minutes)
cd cmp-perf/drv-merged && CARGO_TARGET_DIR=/home/dev/cmp-target cargo build --release --offline > /tmp/m-speed-build-merged.log 2>&1; tail -3 /tmp/m-speed-build-merged.log
# 3. measure (in the background)
cargo --version && bash docs/active/agents/2026-12-27_project-survey/tools/speed/setup.sh && bash docs/active/agents/2026-12-27_project-survey/tools/speed/again.sh /tmp/m-speed-merged.jsonl
# 4. local: keep the result, and write this file
cp /tmp/m-speed-merged.jsonl cmp-perf/results/merged.jsonl && bash docs/active/agents/2026-12-27_project-survey/tools/speed/write.sh
```

- `again.sh` runs nomon, wren and merged in turns for times, since they depend on the machine. Memory, bytes and rows do not, so only merged is
  measured for those. `quick.sh` and `more.sh` fill all columns. `ash.sh` is `ash` with vectors.
- The drivers of start, nomon and wren are packed in `cmp-perf/bin`, the results in `cmp-perf/results`. `cmp-perf` is not committed and must not be ignored by git,
  or it is not sent to the build machine. If it is lost: `prepare.sh start 69c448be0`, `prepare.sh nomon 796c51eca`, `prepare.sh wren 789265879`, build each,
  `strip` and `gzip` them into `cmp-perf/bin`.
- `cmp-perf/ploke-src` is the source of ploke at `69c448be0`, only `.rs` and `.toml`, the same for all versions.

## How it is measured

One driver is compiled against each version and calls what the app calls: `index_workspace`, the scan after a change, the tools. Versions run in turns on one machine
with 4 cores. Embeddings are a local hash, so no network. "Ready" and "current" end when the index of keywords is made, the last step. Values are medians.
"Live memory" is what the allocator has given out; "peak memory" and "at rest" are the resident size of the process. For `ploke` and `ash` "without vectors", an edit is the scan and a
rebuild of the keyword index. "unseen": the version does not have the edited file in its graph.

- 3 to 5 runs for each time, except where the text says one; other agents used the same host, and single runs differed by up to 2 times (`tokio`, first round, left out and measured again). Differences below about 15% say nothing.
- Equal hash vectors mean equal texts. Real embeddings of nearly equal items lie closer together, which was not measured.

## Causes of what is slow or large in nomon's version

### a. Collecting, vectors and keyword index take 3 times as long for 1.8 times the items

`syn`: 1,653 items with a vector in wren's version, 2,995 in nomon's. Three different causes, not one:

| Step | wren to nomon | Cause | Evidence |
|---|---|---|---|
| Collect items | 0.12 to 4.0 s | Not the made items but the paging. Each batch of 32 asks each kind of item again, and each such query reads the whole table and joins each item with the row of its file. Pages times table: 1.8 times the items are 3.3 times the work | The same items in pages of 32 / 128 / all at once: `syn` 2.0 / 0.66 / 0.21 s, `ash` 43 / 13.6 / 3.3 s, `ploke` 85 / 23 / 2.1 s |
| Vectors | 8.2 to 25.8 s | The growth of the vector index itself. Made-up vectors cost 3.5 to 3.8 times for twice the items ([measured in wren's run](vector-index-wren.md)), so 3.0 times is expected for 1.8 times; it is 3.1 | `tokio` has 1.5 times the items and 2.1 times the time, the same exponent (1.9), without any group of equal texts over 64. `syn` has one group of 103, which is therefore not the main cause |
| Keyword index | 0.16 to 0.60 s | Made items: each costs 2.5 times as much to look up as a written one. And the way from each item to its file is looked up twice, in `read_all_snippets` and again in `collect_rebuild_sources` | `syn`: 0.36 s to read the texts (1,246 made items 0.22 s, 1,749 written ones 0.13 s), then 0.20 s to build, of which 0.10 s is the second lookup |

The join with the row of the file has a cost of its own in large files. `file_mod` lists all items of its file, and nomon's query decodes that list for each item. `ash` has 57,000 lines
in one file: its written items take 8.9 s, and nomon's keyword index 13.0 s against 1.2 s in wren's version, which reads the row once (`file_row`).

Why a made item costs more (read in the code, not measured apart): `made_texts` in `item_text.rs` reads the row of its call for the place, for the outcome and for the text, and each time Cozo decodes the whole
row with `made_text`.

**Proposal.** (1) Carry over all three parts of wren's repair: one query for each run, one query for the keyword index, and the row of a file read once. (2) Move `made_text` out of `macro_call` into a
table of its own, so that looking for a place does not read texts. (3) The growth of the vector index is the owner's open decision from wren's run (no index, or `ef_construction` 100); made items make it more
urgent, since each item more costs more than the last.

### b. Memory for made items, and text that is stored twice

Storing equal text once does not save memory. Texts of whole calls are hardly ever equal, and the second table costs more than it saves:

| | made texts | equal text, bytes | rows of the texts in memory | with each text once | bytes in items | bytes that no item uses |
|---|---|---|---|---|---|---|
| `syn` | 1,782 | 0 (0%) | 1.51 MB | 1.74 MB (+16%) | 405 kB | **865 kB (68%)** |
| `tokio` | 533 | 2 kB (0.5%) | 0.42 MB | 0.49 MB (+16%) | 335 kB | 11 kB (3%) |
| `ash` | 238 | 0 (0%) | 0.56 MB | 0.59 MB (+5%) | not measured | not measured |
| `ploke` | 939 | 1 kB (0.02%) | 3.58 MB | 3.71 MB (+3%) | 3,094 kB | 364 kB (11%) |
| `serde` | 474 | 76 kB (79%) | 0.16 MB | 0.09 MB (-41%) | 66 kB | 29 kB (31%) |
| `objc2-quartz-core` | 6,693 | 521 kB (7%) | 8.17 MB | 8.41 MB (+3%) | 628 kB | **6,638 kB (91%)** |

What does save: text that nothing reads. A call that only makes other calls stores its whole text too, and each step of a chain repeats the last one with small changes. Only `item_text.rs` reads
`made_text`, by the place of an item. In `objc2-quartz-core` the unused text is 6.6 of 17 MB of the graph (39%), in `syn` 0.87 of 17 MB (5%), in `ploke` 0.3%.

**Proposal.** Store `made_text` only for calls that have an item of their own in it. That keeps every place valid. Before that, lane `tools` has to say whether it wants to show what a call in the middle of a
chain made; it could be made again from the source.

Nomon's graph is not larger for each item: 2,325 bytes against 2,569 in `syn`, 1,842 against 2,222 in `ploke`. It is smaller because of `crate_ids` (lists) in place of `id_crate` (a row for each ID), and since it
has no mirror tables for types. If merged takes over wren's mirror tables, that costs about 25 MB for `ploke` (12.5 + 7.2 + 5.1).

### c. Peak while indexing

| Where the peak is | Packages | Cause | Evidence |
|---|---|---|---|
| Storing | `petgraph`, `syn`, `ash`; `ploke` probably | All rows of a crate are held as values, then all are given to one import, while the database fills | Rows as values + graph in memory: `syn` 33.5 + 17.0 MB, peak 52.8; `petgraph` 33.2 + 16.5, peak 45.9; `ash` 166 + 81, peak 226 |
| Parsing | `objc2-quartz-core` 70 MB (wren 3), `toml_edit` 44 (8), `anstream` 38 (2.5), `serde` 34 (17) | Dependencies are read for their macros by the visitor that reads a package to store it. It builds the whole graph of each file, holds all files of the dependency, and keeps only names and macros at the end | The live memory after parsing is as low as in wren's version for `anstream` and `toml_edit` |
| Linking | `tokio` 66 MB | The same in all versions: the graphs of all files and the merged one side by side | wren 66, start 63 |

After each edit the dependencies are read again: the scan takes 3.4 s in `objc2-quartz-core` (wren 0.05), 0.54 s in `anstream` (0.04), 0.64 s in `toml_edit` (0.15).

**Proposal.** (1) Keep what was read of a package from a registry between scans, by folder and features: its files do not change. That takes the cost away from every scan but the first. (2) Read dependencies with a visitor that
only takes modules, `use` lines, macro definitions and macro calls. (3) Import the tables of a crate one after the other in one transaction, and drop the rows of each once it is written. Whether Cozo's
`multi_transaction` keeps this as fast has to be tried.

### d. What merged adds to that

Found by comparing nomon with `36d9916a0`, `5f04faa39`, `b1b8e59d9` and with `515700b61`, which is `b1b8e59d9` with the lanes `cache` and `pace`. The packages with many derives lose, `ploke` and `ash`.

| `ploke` | nomon | wren | `36d9916a0` | `5f04faa39` | `b1b8e59d9` | `515700b61` | `c4226c064` | `dc8c8cab8` |
|---|---|---|---|---|---|---|---|---|
| First index without vectors, s | 4.8 | 8.8 | 12.3 | 13.7 | 13.6 | 8.8 | 9.6 | 7.1 |
| Scan of the largest crate, s | 2.7 | 3.2 | 4.7 | 6.5 | 6.0 | 4.9 | 4.9 | 3.5 |
| Scan of a small crate, ms | 14 | 299 | 17 | 498 | 491 | 507 | 89 | 78 |
| Edges of an item, ms | 11 | 592 | 13 | 622 | 548 | 568 | 557 | 45 |
| Peak memory, MB | 460 | 455 | 703 | 771 | 768 | 781 | 795 | 651 |
| Graph in memory, MB | 141 | 155 | 220 | 238 | 238 | 248 | 251 | 236 |

The values of nomon and wren are from the run with `dc8c8cab8`. Each version was measured in turns with them, but in different runs, which differ by about 10%.

**Parsing, repaired in `515700b61`.** The name of a derive is looked up in the dependencies, as that of a macro is, and each crate of a workspace did that for itself. Counted with a line of output in a copy, for one index of `ploke`: nomon
read a dependency 20 times (504 files), `36d9916a0` 123 times (2,566 files), of these `serde_core`, `serde` and `serde_derive` 16 times each. Parsing and merging the files took 3.2 s in nomon's version, 8.1 s in `b1b8e59d9`, 3.3 s in `515700b61`.
In `objc2-quartz-core` the scan after an edit went from 4.7 to 2.2 s. What is left there is the expansion of its own 8,473 calls (1.7 s).

**Gaps, repaired.** In `515700b61`: `macro_calls::gaps` reads all macro calls that are not expanded, 4,172 in `ploke`, in 0.41 to 0.44 s. The tool for edges calls it for each question (three quarters of its 0.55 s), and each scan does so once in `users_to_read_again` (0.40 of 0.5 s for a small crate). `ash` has almost none, and its
edges take 13 ms. Proposal: `gaps_in` starts from the item and goes down; `users_to_read_again` asks only for the causes `NotInPackage` and `Unreadable`, since it skips the others after loading them.
Since then: `cf8356668` for the scan (507 to 89 ms), and the tool for edges no longer asks for all gaps (557 to 45 ms in `dc8c8cab8`). Nomon's version needs 11 ms for edges; where the rest goes is below.

**More rows.** `ploke` has 1,058,486 rows in `b1b8e59d9`, nomon's version 608,053 (1.74 times). Impls: 3,621 to 18,100, nearly all from derives. Mean of 3 runs of a copy with timers, `ploke`, ms:

| | nomon | `515700b61` |
|---|---|---|
| First index: make rows | 916 | 2,303 |
| First index: compare with the stored crate | 425 | 840 |
| First index: import into the database | 882 | 1,655 |
| First index: links between packages | - | 150 |
| Scan of the largest crate: make rows | 415 | 1,064 |
| Scan of the largest crate: compare | 1,279 | 2,263 |
| Scan of the largest crate: links between packages | - | 43 |
| Scan of the largest crate: `users_to_read_again` | - | 412 |

**Where making the rows takes its time.** `ploke`, first index, mean of 3 runs of a copy of `c4226c064` with timers (they add about a fifth). Time is from the end of the row before to the
end of this one, so it has what is worked out for the row. Whole step: 1,085 to 2,823 ms.

| Step or table | nomon: rows, ms, ns for each row | merged: rows, ms, ns for each row | more, ms |
|---|---|---|---|
| `type_user` + `outside_user` (step `put_type_users`) | - | 84,755, 481, 5,680 | 481 |
| `dependency` | - | 451, 168, 371,000 | 168 |
| `type_use` | 73,808, 147, 1,990 | 135,565, 284, 2,100 | 137 |
| `macro_call` | 1,003, 3.5, 3,500 | 19,661, 120, 6,080 | 116 |
| `method` | 9,919, 24, 2,450 | 21,280, 105, 4,950 | 81 |
| `named_type` | 79,794, 73, 910 | 119,919, 153, 1,280 | 81 |
| `resolve_types` (step before the rows) | 188 | 250 | 62 |
| `exports_of_library` (step before the rows) | - | 61 | 61 |
| `param` | 28,003, 39, 1,390 | 46,413, 99, 2,130 | 60 |
| `type_contains` | 50,364, 63, 1,250 | 67,753, 110, 1,620 | 47 |
| `attribute` | 13,072, 18, 1,340 | 27,979, 57, 2,030 | 39 |
| `syntax_edge` | 126,272, 131, 1,030 | 155,042, 166, 1,070 | 35 |
| `type_relation` | 37,790, 40, 1,060 | 67,484, 74, 1,100 | 34 |
| `function` | 10,447, 40, 3,800 | 10,627, 74, 6,930 | 34 |
| `impl` | 3,621, 6, 1,730 | 18,100, 39, 2,160 | 33 |
| `item_of_call` | 5,149, 6, 1,080 | 31,629, 38, 1,190 | 32 |
| `outside_name` | - | 16,611, 31, 1,850 | 31 |

In the scan of the largest crate (536 to 1,279 ms) the order is the same: `put_type_users` 283 ms, `type_use` +65, `named_type` +46, `macro_call` +42.

In `dc8c8cab8` making the rows takes 2,058 ms in the first index and 887 ms in the scan of the largest crate. Less, in ms: `type_use` 284 to 153, `syntax_edge` 166 to 95, `type_contains` 110 to 48, `named_type` 153 to 95, `type_relation` 74 to 33,
`attribute` 57 to 21. `put_type_users` went from 481 to 381 ms and is the largest step above nomon; `dependency` is at 158 ms still.

- `put_type_users` goes over all of `type_use` twice, and follows the types down from each root both times: once for the items of the crate, once for names from outside. The second time makes 10,345 rows in 147 ms.
  Proposal: go down once with both maps of names.
- `dependency` takes 5.8 ms for each of 29 crates, since `outside::dependencies_of` makes a new `KnownPackages`, which reads `Cargo.lock` of the workspace again. Proposal: give it the packages that the scan has read already.
- The other tables cost more because they have more rows. Of 1,739 ms, `put_type_users`, `dependency` and the exports are 710.

**`macro_call`, bytes for each column in memory**, measured by filling a table with only that column and taking away the size of one with nulls. Bytes for each row in brackets.

| Column | `ploke`, 19,661 rows | `ash`, 6,750 | `objc2-quartz-core`, 8,566 |
|---|---|---|---|
| `made_text` | 6,502,447 (331) | 1,445,114 (214) | 7,345,293 (857) |
| `written` | 1,620,972 (82) | 157,267 (23) | 3,527,623 (412) |
| `item_ids` | 798,700 (41) | 417,292 (62) | 70,520 (8) |
| `span` | 482,689 (25) | 195,230 (29) | 7,780 (1) |
| `id`, `owner_id`, each | 373,559 (19) | 128,250 (19) | 162,754 (19) |
| `derives_on` | 350,303 (18) | 123,728 (18) | 760 (0) |
| `inner_ids` | 98,344 (5) | 22,980 (3) | 216,044 (25) |
| all others together | 882,159 (45) | 278,901 (41) | 1,167,796 (136) |
| **whole table** | **14,843,970 (755)** | **4,052,216 (600)** | **14,125,673 (1,649)** |

So `written`, `item_ids`, `inner_ids` and `derives_on` are 2.9 MB of 14.8 in `ploke`, and 3.8 of 14.1 in `objc2-quartz-core`, nearly all of it `written`: each piece is a list of four numbers, and the lists have a size of their own.
`item_ids` says again what `item_of_call` says, and `inner_ids` what `outer_id` says. The rest of the table, about a fifth, is the row itself.

**Keyword index of `ash`, repaired in `92a71a51e` (3.3 to 1.3 s).** Since `6648d8cde` the docs of files and impls are in the keyword index. `item_docs::all_docs` makes the name of each impl by itself: two small queries (132 ms for the 734 impls with docs), then `type_label`,
a query of 14 rules, for each type (1,468 times, 819 ms). `get_all_snippet_nodes` and `collect_rebuild_sources` both call it, so 1.9 of the 2.0 s more. The row of the file is not the cause: with and without it 65 and 30 ms. `ploke` has 10 such impls.
Measured with the mode `docs` of the driver.

**Collecting the texts for vectors, repaired in `24fc1d6b7`: 5.5 to 1.5 s in `ploke`, 0.8 in wren's version.** Before the repair, at `e9e872e54`, one run of a copy with timers. Of 909 queries for batches 776 have a made item, about 4,700 items in all, and each of those runs
all of `made_texts` in `item_text.rs`:

| Step | runs | s | brought by |
|---|---|---|---|
| Read the items of a batch | 909 | 1.0 | as in wren's version |
| Find the calls that made them | 776 | 1.1 | `7ac601484` (nomon) |
| Read the text of the calls | 776 | 0.2 | `7ac601484` |
| `included_texts`: go up from call to call, to see whether the item is from an `include!` file | 5,423 | 0.9 | `e57235e76` |
| `included_files`: read the lines and the package of that file | 468 | 1.4 | `e57235e76` |

The two steps for `include!` are the growth from 3.2 s in `c4226c064` to 5.6 s in `1f03a4cec`. Proposal: look the made items up once for the whole run. The keyword index asks for all 5,071 made items in one call, and that takes 0.28 s. The price is to
hold the made texts during the run. Or `list_pending` puts the made items together at the end: about 150 lookups instead of 776. An item that was deleted or changed between the lookup and its batch must not get a vector of the old text.

**A lookup that finds nothing, and the edges of an item.** At `24fc1d6b7`, `ploke`, one run of a copy that writes the time of each query, 5 to 7 questions. The copy is slower: without it these take 9.3 and 62.7 ms, so read the numbers as shares. `ploke` has 1,021 calls that are not expanded.

| Lookup that finds nothing: 12.0 ms in queries | ms | since |
|---|---|---|
| `macro_calls::gaps_at`, in `pick_gaps` | 8.8 | merged |
| `find_item_texts`, the lookup itself | 2.2 | all versions |
| `stored_crates`, and which module it is | 1.1 | merged |

`pick_gaps` starts from all 1,021 rows of `macro_gap` and reads the row of each call in `macro_call`, with all its columns, before the rules pick those of one module.

| Edges: 81.8 ms in queries | ms | since |
|---|---|---|
| `macro_calls::gaps_in`, in `pick_gaps` | 26.4 | merged |
| `package_links::candidates`: possible users, two queries | 22.9 | after `e9e872e54` |
| `neighbors` and its addresses | 11.5 | all versions |
| `users_of`, `places`, `Lines::read` and other links between packages | 12.4 | merged |
| `graph_resolve_edges` | 6.1 | all versions |
| `find_item_texts` | 2.2 | all versions |

`gaps_in` starts from all calls too, and then goes up from each to its modules and files, to see which are under the item. `candidates` reads all names without a link (`outside_gap` with `outside_name`) and compares their last part with the name of the item.
Both cost the same for an item without any gap. A table or index by owner and by name would let both start from the item; not tried.

**Keyword index of `ploke`, repaired in `e9e872e54`:** 3.8 to 2.2 s with the list of items, wren's version 2.4. The dependencies' `Cargo.lock` (above) is read once for a workspace since the same commit.

**Memory outside the tables.** The memory of the graph is measured as what a first index adds to the process. In nomon's version the tables explain it (within 0.1 MB, `ploke` apart). In merged 5.0 MB of 30.0 in `objc2-quartz-core`, 3.9 of 8.7 in `toml_edit`
and 3.2 of 4.4 in `anstream` are not in any table. That fits what lane `cache` keeps of dependencies between scans; not looked at by itself. It is the price for the scan after an edit: `anstream` 532 to 57 ms, `toml_edit` 530 to 127 ms.

**`type_user`** (14 MB at `c4226c064`, 21.5 at `1f03a4cec` in `ploke`) is the price of the fast question about related types: 42 s in nomon's version, 22 ms in wren's, 8.5 ms in merged. It is smaller than the three mirror tables of wren's version together (25 MB).

### e. What the vector index costs

A first index until search is ready, one run each, made-up vectors of length 1, merged at `c4226c064`. "Without": the driver leaves out `create_embedding_index` (`CMP_NO_INDEX=1`), and nothing else changes.

| | all, s | collect items, s | vectors, s | peak / at rest, MB | one search by meaning, ms |
|---|---|---|---|---|---|
| `ash`, nomon, with index | 794 | 171 | 608 | 1,234 / 786 | 40, reads the index |
| `ash`, nomon, without | 155 | 137 | 1.8 | 844 / 337 | - |
| `ash`, merged, with index | 375 | 2.2 | 367 | 1,210 / 676 | not measured with hits |
| `ash`, merged, without | 10.3 | 1.5 | 3.0 | 895 / 370 | 119, compares with every vector |
| `ash`, merged, without, 1,536 numbers | 13.0 | 1.5 | 6.2 | 1,030 / 471 | 162 |
| `ploke`, nomon, with index | over 1,200 | | | | |
| `ploke`, nomon, without | 263 | 249 | 2.9 | 1,021 / 461 | - |
| `ploke`, merged, without | 21.5 | 3.2 | 4.4 | 1,103 / 584 | 127 |
| `ploke`, merged, without, 1,536 numbers | 25.2 | 3.2 | 8.9 | 1,244 / 745 | 190 |

- Nomon's version cannot index `ploke` with vectors: `index_workspace` stops with a panic after 1,200 s, here at 23,456 of 28,782 items.
- A search by meaning is the middle of up to 40 questions, each another text, with 12 hits. Whether nomon's hits are the nearest ones was not checked here; [vector-index-wren.md](vector-index-wren.md) has cases where the index misses items after edits.
- Made-up vectors are all about equally far from each other, which is hard for such an index. With a model it may be made faster. Not measured.
- `ploke` in merged with the index, nomon with 1,536 numbers, and the saved file of `ash` with the index were not measured: the owner keeps HNSW, and its repair is with another lane.
- Results for `ash` in merged at `c4226c064` with the index say 468 MB for the saved file. That is too high: the driver wrote a plain copy then, and `/save db` leaves out the index. The driver saves as the app does since.
