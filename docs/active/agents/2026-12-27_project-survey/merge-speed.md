# Time and memory: start, nomon, wren, merged

Lane `speed` of [MERGE.md](MERGE.md). The tables below the text are made by [`tools/speed`](tools/speed/table.pl); do not edit them here,
edit `tools/speed/text.md` and run step 4.

**State:** start `69c448be0`, nomon `796c51eca`, wren `789265879`, merged `e9e872e54` for all packages. `ploke` and `ash` were measured without the vector index, since the way of searching is still being decided;
the other packages with it. The last column compares merged with the better of nomon and wren in that line. Merged holds more code items than both, so read it together with "code items".
`ploke` and `ash` were measured again at `24fc1d6b7`, in a table of their own. The two main changes for `ploke`: a first index with vectors went from 19.3 to 14.3 s, and the edges of an item from 41 to 63 ms.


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

## `ploke` and `ash` at a later commit

The columns are commits of merged. `nomon-again` was measured in turns with `24fc1d6b7`, the columns before it in turns with each other. The last two compare with the better of `nomon` and `wren`.

### `ash`

|  | start | nomon | wren | e9e872e54 | nomon-again | 24fc1d6b7 | e9e872e54 to the better | 24fc1d6b7 to the better |
|---|---|---|---|---|---|---|---|---|
| space: code items | 16,056 | 19,795 | 16,056 | 24,446 | - | 24,446 | +52% | +52% |
| space: rows | 402,264 | 361,582 | 465,965 | 515,118 | - | 515,118 | +42% | +42% |
| space: graph in memory, MB | 84.9 | 81.3 | 89.2 | 117 | - | 117 | +44% | +44% |
| space: keyword index, MB | 28.3 | 31.3 | 28.3 | 23.8 | - | 23.8 | -16% | -16% |
| space: graph in a file, MB | 68.8 | 76.8 | 82.1 | 113 | - | 113 | +48% | +48% |
| space: peak live memory, parse to store, MB | 177 | 226 | 197 | 324 | - | 324 | +65% | +65% |
| index without vectors, ms | 3,107 | 2,376 | 2,193 | 2,792 | 2,279 | 2,763 | +27% | +26% |
| - keyword index, ms | 10,076 | 11,917 | 943 | 994 | 11,877 | 1,044 | +5% | +11% |
| index: peak memory, MB | 415 | 495 | 462 | 618 | 495 | 599 | +34% | +30% |
| index: memory at rest, MB | 172 | 179 | 201 | 287 | 174 | 265 | +60% | +47% |
| edit until search is current, ms | 14,659 | 15,012 | 3,657 | 4,851 | 15,441 | 4,913 | +33% | +34% |
| - edit: scan, ms | 4,887 | 3,247 | 2,689 | 3,864 | 3,171 | 3,905 | +44% | +45% |
| question: lookup, ms | 1.4 | 0.810 | 1.4 | 1.2 | 0.850 | 1.2 | +47% | +47% |
| question: lookup that finds nothing, ms | 1.3 | 0.685 | 1.3 | 2.9 | 0.657 | 3.2 | +320% | +370% |
| question: edges, ms | 408 | 8.9 | 260 | 15.2 | 9.1 | 21.5 | +72% | +143% |
| question: neighbours, small file, ms | 250 | 4.9 | 105 | 5.3 | 5.3 | 5.5 | +9% | +12% |
| question: neighbours, large file, ms | 1,736 | 264 | 309 | 212 | 283 | 213 | -20% | -19% |
| question: related types of 12 hits, ms | 25,379 | 35,423 | 57.3 | 31.3 | 35,775 | 31.2 | -45% | -45% |
| question: keyword search, ms | 2.7 | 2.5 | 2.7 | 1.9 | 2.7 | 1.9 | -26% | -24% |
| holds: code items | 16,056 | 19,795 | 16,056 | 24,446 | 19,795 | 24,446 | +52% | +52% |
| holds: rows of all tables | 402,264 | 361,582 | 465,965 | 515,118 | 361,582 | 515,118 | +42% | +42% |
| saved file without vectors, MB | 68.8 | 76.8 | 82.1 | 113 | 76.8 | 113 | +48% | +48% |
| question: (part) all gaps, ms | - | - | - | 0.268 | - | 0.272 | - | - |




### `ash, no vector index`

|  | start | nomon | wren | e9e872e54 | nomon-again | 24fc1d6b7 | e9e872e54 to the better | 24fc1d6b7 to the better |
|---|---|---|---|---|---|---|---|---|
| index until search ready, ms | - | 155,003 | 4,876 | 7,431 | - | 7,220 | +52% | +48% |
| - collect items, ms | - | 136,924 | 529 | 1,349 | - | 900 | +155% | +70% |
| - vectors, ms | - | 1,843 | 1,167 | 2,139 | - | 1,951 | +83% | +67% |
| - keyword index, ms | - | 13,577 | 926 | 1,160 | - | 1,356 | +25% | +46% |
| index, CPU ms | - | 158,211 | 6,310 | 9,351 | - | 8,690 | +48% | +38% |
| index: peak memory, MB | - | 844 | 586 | 761 | - | 768 | +30% | +31% |
| index: memory at rest, MB | - | 337 | 290 | 379 | - | 384 | +30% | +32% |
| edit until search is current, ms | - | 18,670 | 4,005 | 5,040 | - | 5,749 | +26% | +44% |
| - edit: scan, ms | - | 3,839 | 2,711 | 3,725 | - | 4,164 | +37% | +54% |
| question: lookup, ms | - | 0.894 | 1.4 | 1.1 | - | 1.2 | +23% | +33% |
| question: lookup that finds nothing, ms | - | - | 1.3 | 2.8 | - | 3.1 | +121% | +147% |
| question: edges, ms | - | 9.9 | 250 | 15.1 | - | 23.3 | +52% | +135% |
| question: neighbours, small file, ms | - | 5.4 | 108 | 5.2 | - | 5.9 | -5% | +7% |
| question: neighbours, large file, ms | - | 288 | 307 | 205 | - | 233 | -29% | -19% |
| question: related types of 12 hits, ms | - | 41,008 | 57.3 | 29.0 | - | 35.5 | -49% | -38% |
| question: keyword search, ms | - | 2.9 | 2.4 | 1.8 | - | 1.9 | -25% | -21% |
| holds: code items | - | 19,795 | 16,056 | 24,446 | - | 24,446 | +52% | +52% |
| holds: rows of all tables | - | 381,257 | 481,901 | 534,793 | - | 534,793 | +40% | +40% |
| saved file, MB | - | 118 | 116 | 155 | - | 155 | +34% | +34% |
| question: search by meaning, ms | - | - | - | 97.3 | - | 112 | - | - |
| question: (part) all gaps, ms | - | - | - | 0.269 | - | 0.234 | - | - |

### `ploke`

|  | start | nomon | wren | e9e872e54 | nomon-again | 24fc1d6b7 | e9e872e54 to the better | 24fc1d6b7 to the better |
|---|---|---|---|---|---|---|---|---|
| space: code items | 25,700 | 29,810 | 25,700 | 45,704 | - | 45,704 | +78% | +78% |
| space: rows | 733,637 | 608,053 | 835,354 | 1,148,279 | - | 1,148,279 | +89% | +89% |
| space: graph in memory, MB | 168 | 141 | 155 | 281 | - | 281 | +100% | +100% |
| space: keyword index, MB | 80.1 | 92.7 | 80.1 | 57.3 | - | 57.3 | -28% | -28% |
| space: graph in a file, MB | 139 | 148 | 160 | 272 | - | 272 | +84% | +84% |
| space: peak live memory, parse to store, MB | 349 | 268 | 276 | 506 | - | 506 | +88% | +88% |
| index without vectors, ms | 49,585 | 5,078 | 9,003 | 8,319 | 5,017 | 7,910 | +64% | +56% |
| - keyword index, ms | 5,154 | 4,936 | 2,540 | 1,896 | 4,624 | 1,668 | -25% | -34% |
| index: peak memory, MB | 721 | 456 | 451 | 769 | 459 | 771 | +71% | +71% |
| index: memory at rest, MB | 275 | 244 | 243 | 467 | 251 | 464 | +92% | +91% |
| edit until search is current, ms | 8,107 | 5,219 | 2,893 | 1,987 | 4,761 | 1,765 | -31% | -39% |
| - edit: scan, ms | 2,822 | 16.0 | 304 | 87.5 | 13.0 | 81.5 | +446% | +409% |
| edit in the largest crate until search is current, ms | 10,510 | 8,063 | 6,008 | 5,895 | 7,369 | 5,564 | -2% | -7% |
| - edit in the largest crate: scan, ms | 5,156 | 2,940 | 3,417 | 4,029 | 2,583 | 3,885 | +37% | +32% |
| question: lookup, ms | 3.6 | 1.6 | 4.0 | 1.9 | 1.4 | 1.7 | +19% | +6% |
| question: lookup that finds nothing, ms | 3.3 | 1.3 | 3.7 | 9.6 | 1.2 | 9.3 | +616% | +592% |
| question: edges, ms | 614 | 12.6 | 592 | 40.6 | 11.4 | 62.7 | +222% | +397% |
| question: neighbours, small file, ms | 298 | 5.4 | 272 | 5.4 | 4.8 | 5.0 | +0% | -8% |
| question: neighbours, large file, ms | 325 | 30.7 | 277 | 27.8 | 27.0 | 26.2 | -10% | -15% |
| question: related types of 12 hits, ms | 27,617 | 39,910 | 21.6 | 15.3 | 38,317 | 14.4 | -29% | -34% |
| question: keyword search, ms | 3.2 | 3.7 | 4.1 | 1.5 | 3.2 | 1.4 | -60% | -62% |
| holds: code items | 25,700 | 29,810 | 25,700 | 45,704 | 29,810 | 45,704 | +78% | +78% |
| holds: rows of all tables | 733,637 | 608,053 | 835,354 | 1,148,279 | 608,053 | 1,148,279 | +89% | +89% |
| saved file without vectors, MB | 139 | 148 | 160 | 272 | 148 | 272 | +84% | +84% |
| question: (part) all gaps, ms | - | - | - | 37.2 | - | 35.0 | - | - |




### `ploke, no vector index`

|  | start | nomon | wren | e9e872e54 | nomon-again | 24fc1d6b7 | e9e872e54 to the better | 24fc1d6b7 to the better |
|---|---|---|---|---|---|---|---|---|
| index until search ready, ms | - | 262,597 | 13,876 | 19,345 | - | 14,275 | +39% | +3% |
| - collect items, ms | - | 248,674 | 826 | 5,482 | - | 1,544 | +564% | +87% |
| - vectors, ms | - | 2,879 | 2,146 | 3,466 | - | 2,593 | +62% | +21% |
| - keyword index, ms | - | 5,232 | 2,398 | 2,177 | - | 2,081 | -9% | -13% |
| index, CPU ms | - | 271,267 | 18,149 | 27,959 | - | 21,013 | +54% | +16% |
| index: peak memory, MB | - | 1,021 | 705 | 968 | - | 976 | +37% | +38% |
| index: memory at rest, MB | - | 461 | 395 | 604 | - | 594 | +53% | +51% |
| edit until search is current, ms | - | 5,647 | 3,404 | 2,661 | - | 2,503 | -22% | -26% |
| - edit: scan, ms | - | 20.7 | 273 | 79.1 | - | 76.3 | +282% | +269% |
| edit in the largest crate until search is current, ms | - | 10,397 | 6,194 | 6,451 | - | 6,447 | +4% | +4% |
| - edit in the largest crate: scan, ms | - | 2,740 | 2,994 | 3,866 | - | 3,904 | +41% | +42% |
| question: lookup, ms | - | 1.5 | 3.5 | 1.7 | - | 1.9 | +11% | +25% |
| question: lookup that finds nothing, ms | - | - | 3.3 | 9.1 | - | 9.5 | +174% | +187% |
| question: edges, ms | - | 11.4 | 577 | 38.7 | - | 64.4 | +241% | +467% |
| question: neighbours, small file, ms | - | 5.4 | 241 | 5.0 | - | 4.9 | -6% | -8% |
| question: neighbours, large file, ms | - | 27.6 | 255 | 26.1 | - | 26.2 | -5% | -5% |
| question: related types of 12 hits, ms | - | 40,956 | 19.1 | 13.8 | - | 13.9 | -28% | -27% |
| question: keyword search, ms | - | 3.3 | 3.5 | 1.4 | - | 1.4 | -59% | -58% |
| holds: code items | - | 29,810 | 25,700 | 45,704 | - | 45,704 | +78% | +78% |
| holds: rows of all tables | - | 636,836 | 860,027 | 1,178,044 | - | 1,178,044 | +85% | +85% |
| saved file, MB | - | 208 | 212 | 335 | - | 335 | +60% | +60% |
| question: search by meaning, ms | - | - | - | 112 | - | 115 | - | - |
| question: (part) all gaps, ms | - | - | - | 34.8 | - | 35.0 | - | - |

## Main lines

**index until search ready, ms**

|  | start | nomon | wren | merged | merged to the better |
|---|---|---|---|---|---|
| `semver` | 228 | 224 | 168 | 168 | -0% |
| `petgraph` | 22,197 | 22,063 | 14,147 | 14,308 | +1% |
| `syn` | 11,845 | 27,801 | 7,686 | 18,062 | +135% |
| `tokio` | 12,015 | 21,585 | 9,872 | 16,745 | +70% |
| `serde` | 98.3 | 2,875 | 64.8 | 1,288 | +1890% |
| `anstream` | 335 | 895 | 244 | 490 | +101% |
| `toml_edit` | 3,424 | 3,587 | 2,557 | 2,431 | -5% |
| `objc2-quartz-core` | 606 | 14,016 | 379 | 6,513 | +1617% |
| `ash` without vectors | 3,107 | 2,376 | 2,193 | 2,792 | +27% |
| `ash, no vector index` | - | 155,003 | 4,876 | 7,431 | +52% |
| `ploke` without vectors | 49,585 | 5,078 | 9,003 | 8,319 | +64% |
| `ploke, no vector index` | - | 262,597 | 13,876 | 19,345 | +39% |

**edit until search is current, ms**

|  | start | nomon | wren | merged | merged to the better |
|---|---|---|---|---|---|
| `semver` | 96.9 | 70.0 | 60.0 | 73.8 | +23% |
| `petgraph` | 2,270 | 3,353 | 1,495 | 2,233 | +49% |
| `syn` | 1,025 | 1,477 | 643 | 1,122 | +74% |
| `tokio` | 1,784 | 1,450 | 1,005 | 985 | -2% |
| `serde` | unseen | 4,193 | unseen | 1,027 | -76% |
| `anstream` | 167 | 640 | 100 | 125 | +25% |
| `toml_edit` | 450 | 785 | 256 | 259 | +1% |
| `objc2-quartz-core` | 141 | 3,502 | 68.8 | 1,544 | +2145% |
| `ash` | 14,659 | 15,012 | 3,657 | 4,851 | +33% |
| `ash, no vector index` | - | 18,670 | 4,005 | 5,040 | +26% |
| `ploke` | 8,107 | 5,219 | 2,893 | 1,987 | -31% |
| `ploke, no vector index` | - | 5,647 | 3,404 | 2,661 | -22% |

**index: peak memory, MB**

|  | start | nomon | wren | merged | merged to the better |
|---|---|---|---|---|---|
| `semver` | 44.9 | 47.5 | 45.4 | 54.7 | +20% |
| `petgraph` | 165 | 200 | 165 | 199 | +20% |
| `syn` | 171 | 253 | 165 | 250 | +51% |
| `tokio` | 168 | 214 | 149 | 193 | +29% |
| `serde` | 62.2 | 112 | 62.2 | 113 | +82% |
| `anstream` | 45.5 | 97.7 | 45.9 | 71.0 | +55% |
| `toml_edit` | 77.5 | 110 | 76.2 | 106 | +39% |
| `objc2-quartz-core` | 49.8 | 273 | 49.7 | 255 | +413% |
| `ash` | 415 | 495 | 462 | 618 | +34% |
| `ash, no vector index` | - | 844 | 586 | 761 | +30% |
| `ploke` | 721 | 456 | 451 | 769 | +71% |
| `ploke, no vector index` | - | 1,021 | 705 | 968 | +37% |

**index: memory at rest, MB**

|  | start | nomon | wren | merged | merged to the better |
|---|---|---|---|---|---|
| `semver` | 40.1 | 42.1 | 40.5 | 47.7 | +18% |
| `petgraph` | 124 | 138 | 125 | 141 | +12% |
| `syn` | 104 | 148 | 97.8 | 145 | +48% |
| `tokio` | 134 | 132 | 89.0 | 128 | +44% |
| `serde` | 44.6 | 67.6 | 40.0 | 71.8 | +80% |
| `anstream` | 40.4 | 48.7 | 41.4 | 58.5 | +41% |
| `toml_edit` | 64.4 | 69.7 | 63.0 | 80.1 | +27% |
| `objc2-quartz-core` | 43.1 | 118 | 43.1 | 129 | +200% |
| `ash` | 172 | 179 | 201 | 287 | +60% |
| `ash, no vector index` | - | 337 | 290 | 379 | +30% |
| `ploke` | 275 | 244 | 243 | 467 | +92% |
| `ploke, no vector index` | - | 461 | 395 | 604 | +53% |

**space: graph in memory, MB**

|  | start | nomon | wren | merged | merged to the better |
|---|---|---|---|---|---|
| `semver` | 1.0 | 0.743 | 0.955 | 1.3 | +79% |
| `petgraph` | 18.0 | 16.5 | 19.3 | 22.6 | +37% |
| `syn` | 15.0 | 17.0 | 11.0 | 22.3 | +104% |
| `tokio` | 20.3 | 8.1 | 6.3 | 10.8 | +69% |
| `serde` | 3.7 | 5.4 | 0.108 | 8.0 | +7293% |
| `anstream` | 1.2 | 0.928 | 1.2 | 4.4 | +376% |
| `toml_edit` | 5.8 | 4.1 | 5.4 | 8.7 | +113% |
| `objc2-quartz-core` | 1.6 | 17.0 | 1.3 | 30.0 | +2205% |
| `ash` | 84.9 | 81.3 | 89.2 | 117 | +44% |
| `ploke` | 168 | 141 | 155 | 281 | +100% |

**space: graph in a file, MB**

|  | start | nomon | wren | merged | merged to the better |
|---|---|---|---|---|---|
| `semver` | 0.762 | 0.696 | 0.868 | 0.930 | +34% |
| `petgraph` | 14.3 | 15.6 | 17.8 | 21.6 | +39% |
| `syn` | 10.4 | 16.3 | 10.1 | 21.7 | +114% |
| `tokio` | 11.9 | 8.0 | 6.0 | 9.6 | +61% |
| `serde` | 2.4 | 5.0 | 0.082 | 6.6 | +7930% |
| `anstream` | 0.913 | 0.868 | 1.1 | 1.3 | +47% |
| `toml_edit` | 4.6 | 3.9 | 5.0 | 4.7 | +23% |
| `objc2-quartz-core` | 1.1 | 17.3 | 1.2 | 27.0 | +2158% |
| `ash` | 68.8 | 76.8 | 82.1 | 113 | +48% |
| `ploke` | 139 | 148 | 160 | 272 | +84% |

**space: code items**

|  | start | nomon | wren | merged | merged to the better |
|---|---|---|---|---|---|
| `semver` | 182 | 182 | 182 | 213 | +17% |
| `petgraph` | 2,451 | 2,888 | 2,451 | 3,173 | +29% |
| `syn` | 1,734 | 3,076 | 1,734 | 3,077 | +77% |
| `tokio` | 2,019 | 2,944 | 2,019 | 3,008 | +49% |
| `serde` | 6.0 | 795 | 6.0 | 795 | +13150% |
| `anstream` | 204 | 213 | 204 | 263 | +29% |
| `toml_edit` | 921 | 933 | 921 | 996 | +8% |
| `objc2-quartz-core` | 295 | 1,781 | 295 | 1,811 | +514% |
| `ash` | 16,056 | 19,795 | 16,056 | 24,446 | +52% |
| `ploke` | 25,700 | 29,810 | 25,700 | 45,704 | +78% |

## Why nomon needs more or less memory than wren

| | items | graph, MB | from more items | from more for each item | bytes for each item |
|---|---|---|---|---|---|
| `semver` | 367 to 367 | 0.95 to 0.74 | +0.00 | -0.21 | 2601 to 2025 |
| `petgraph` | 4733 to 5324 | 19.31 to 16.46 | +2.41 | -5.26 | 4080 to 3092 |
| `syn` | 4263 to 7315 | 10.95 to 17.01 | +7.84 | -1.79 | 2569 to 2325 |
| `tokio` | 3482 to 4638 | 6.34 to 8.15 | +2.11 | -0.30 | 1822 to 1756 |
| `serde` | 6 to 1204 | 0.11 to 5.41 | - | - | 17970 to 4496 |
| `anstream` | 363 to 372 | 1.20 to 0.93 | +0.03 | -0.30 | 3312 to 2494 |
| `toml_edit` | 1585 to 1597 | 5.45 to 4.09 | +0.04 | -1.40 | 3437 to 2563 |
| `objc2-quartz-core` | 810 to 2995 | 1.30 to 17.05 | +3.52 | +12.23 | 1609 to 5692 |
| `ash` | 33709 to 39405 | 89.17 to 81.31 | +15.07 | -22.93 | 2645 to 2063 |
| `ploke` | 69623 to 76489 | 154.68 to 140.86 | +15.25 | -29.08 | 2222 to 1842 |

| | table | rows | MB | from more rows | from larger rows |
|---|---|---|---|---|---|
| `semver` | `id_crate` | 1061 to 0 | -0.17 | only in one | - |
| `semver` | `type_use_by_root` | 360 to 0 | -0.07 | only in one | - |
| `semver` | `crate_ids` | 0 to 39 | +0.06 | only in one | - |
| `semver` | `type_contains_by_child` | 197 to 0 | -0.03 | only in one | - |
| `semver` | `type_relation_by_target` | 178 to 0 | -0.03 | only in one | - |
| `petgraph` | `id_crate` | 24811 to 0 | -3.99 | only in one | - |
| `petgraph` | `type_use_by_root` | 9317 to 0 | -1.86 | only in one | - |
| `petgraph` | `crate_ids` | 0 to 51 | +1.40 | only in one | - |
| `petgraph` | `type_relation_by_target` | 5669 to 0 | -0.95 | only in one | - |
| `petgraph` | `type_contains_by_child` | 5282 to 0 | -0.91 | only in one | - |
| `petgraph` | `type_argument` | 0 to 4098 | +0.75 | only in one | - |
| `syn` | `id_crate` | 13852 to 0 | -2.23 | only in one | - |
| `syn` | `macro_call` | 0 to 2057 | +1.82 | only in one | - |
| `syn` | `crate_ids` | 0 to 54 | +1.37 | only in one | - |
| `syn` | `type_use` | 4918 to 9969 | +1.17 | +0.98 | +0.19 |
| `syn` | `type_use_by_root` | 4918 to 0 | -0.96 | only in one | - |
| `syn` | `type_relation` | 2083 to 6125 | +0.79 | +0.80 | -0.01 |
| `tokio` | `id_crate` | 7240 to 0 | -1.17 | only in one | - |
| `tokio` | `syntax_edge` | 4900 to 8946 | +0.80 | +0.80 | -0.00 |
| `tokio` | `macro_call` | 0 to 640 | +0.55 | only in one | - |
| `tokio` | `crate_ids` | 0 to 54 | +0.50 | only in one | - |
| `tokio` | `type_use_by_root` | 1563 to 0 | -0.31 | only in one | - |
| `tokio` | `attribute` | 1514 to 2907 | +0.26 | +0.26 | +0.01 |
| `serde` | `type_use` | 0 to 4090 | +0.90 | only in one | - |
| `serde` | `named_type` | 0 to 3565 | +0.56 | only in one | - |
| `serde` | `crate_ids` | 0 to 43 | +0.50 | only in one | - |
| `serde` | `type_contains` | 0 to 2236 | +0.43 | only in one | - |
| `serde` | `type_argument` | 0 to 2186 | +0.41 | only in one | - |
| `serde` | `type_relation` | 0 to 1508 | +0.30 | only in one | - |
| `anstream` | `id_crate` | 1491 to 0 | -0.24 | only in one | - |
| `anstream` | `type_use_by_root` | 549 to 0 | -0.11 | only in one | - |
| `anstream` | `crate_ids` | 0 to 46 | +0.08 | only in one | - |
| `anstream` | `type_contains_by_child` | 303 to 0 | -0.05 | only in one | - |
| `anstream` | `type_relation_by_target` | 241 to 0 | -0.04 | only in one | - |
| `anstream` | `type_argument` | 0 to 126 | +0.02 | only in one | - |
| `toml_edit` | `id_crate` | 6977 to 0 | -1.12 | only in one | - |
| `toml_edit` | `type_use_by_root` | 2270 to 0 | -0.44 | only in one | - |
| `toml_edit` | `crate_ids` | 0 to 46 | +0.37 | only in one | - |
| `toml_edit` | `type_contains_by_child` | 1867 to 0 | -0.32 | only in one | - |
| `toml_edit` | `type_relation_by_target` | 1430 to 0 | -0.24 | only in one | - |
| `toml_edit` | `param` | 175 to 1022 | +0.16 | +0.16 | -0.00 |
| `objc2-quartz-core` | `macro_call` | 0 to 8433 | +9.63 | only in one | - |
| `objc2-quartz-core` | `type_use` | 513 to 4797 | +0.93 | +0.83 | +0.10 |
| `objc2-quartz-core` | `crate_ids` | 0 to 43 | +0.86 | only in one | - |
| `objc2-quartz-core` | `named_type` | 389 to 4025 | +0.58 | +0.62 | -0.03 |
| `objc2-quartz-core` | `method` | 44 to 1209 | +0.52 | +0.49 | +0.04 |
| `objc2-quartz-core` | `syntax_edge` | 1655 to 3932 | +0.47 | +0.45 | +0.02 |
| `ash` | `id_crate` | 108795 to 0 | -17.51 | only in one | - |
| `ash` | `type_use_by_root` | 47226 to 0 | -9.16 | only in one | - |
| `ash` | `crate_ids` | 0 to 51 | +6.85 | only in one | - |
| `ash` | `type_relation_by_target` | 26542 to 0 | -4.45 | only in one | - |
| `ash` | `type_use` | 47226 to 58037 | +3.21 | +2.10 | +1.12 |
| `ash` | `param` | 26 to 16227 | +3.11 | +2.95 | +0.17 |
| `ploke` | `id_crate` | 210266 to 0 | -33.84 | only in one | - |
| `ploke` | `type_use_by_root` | 63805 to 0 | -12.46 | only in one | - |
| `ploke` | `crate_ids` | 0 to 983 | +11.54 | only in one | - |
| `ploke` | `type_contains_by_child` | 41919 to 0 | -7.23 | only in one | - |
| `ploke` | `type_relation_by_target` | 30249 to 0 | -5.08 | only in one | - |
| `ploke` | `type_argument` | 0 to 24421 | +4.48 | only in one | - |

## Why merged needs more or less memory than nomon

| | items | graph, MB | from more items | from more for each item | bytes for each item |
|---|---|---|---|---|---|
| `semver` | 367 to 439 | 0.74 to 1.33 | +0.15 | +0.44 | 2025 to 3026 |
| `petgraph` | 5324 to 5939 | 16.46 to 22.59 | +1.90 | +4.23 | 3092 to 3804 |
| `syn` | 7315 to 7317 | 17.01 to 22.33 | +0.00 | +5.32 | 2325 to 3052 |
| `tokio` | 4638 to 4780 | 8.15 to 10.75 | +0.25 | +2.36 | 1756 to 2249 |
| `serde` | 1204 to 1204 | 5.41 to 7.97 | +0.00 | +2.56 | 4496 to 6620 |
| `anstream` | 372 to 488 | 0.93 to 4.42 | +0.29 | +3.20 | 2494 to 9055 |
| `toml_edit` | 1597 to 1734 | 4.09 to 8.73 | +0.35 | +4.29 | 2563 to 5034 |
| `objc2-quartz-core` | 2995 to 3065 | 17.05 to 30.04 | +0.40 | +12.59 | 5692 to 9801 |
| `ash` | 39405 to 50568 | 81.31 to 117.09 | +23.03 | +12.75 | 2063 to 2316 |
| `ploke` | 76489 to 111727 | 140.86 to 281.08 | +64.89 | +75.32 | 1842 to 2516 |

| | table | rows | MB | from more rows | from larger rows |
|---|---|---|---|---|---|
| `semver` | `type_user` | 0 to 281 | +0.05 | only in one | - |
| `semver` | `type_use` | 360 to 529 | +0.04 | +0.04 | -0.00 |
| `petgraph` | `type_user` | 0 to 12691 | +2.46 | only in one | - |
| `petgraph` | `type_use` | 10586 to 13414 | +0.62 | +0.62 | -0.00 |
| `petgraph` | `macro_call` | 990 to 1320 | +0.47 | +0.21 | +0.26 |
| `petgraph` | `type_relation` | 7021 to 8825 | +0.36 | +0.36 | +0.00 |
| `petgraph` | `type_contains` | 6070 to 6681 | +0.17 | +0.12 | +0.05 |
| `petgraph` | `crate_ids` | 51 to 57 | +0.15 | +0.16 | -0.01 |
| `syn` | `macro_call` | 2057 to 2204 | +2.63 | +0.13 | +2.50 |
| `syn` | `type_user` | 0 to 7962 | +1.52 | only in one | - |
| `syn` | `type_impl` | 1649 to 0 | -0.25 | only in one | - |
| `syn` | `outside_name` | 0 to 1194 | +0.24 | only in one | - |
| `syn` | `outside_gap` | 0 to 1194 | +0.22 | only in one | - |
| `syn` | `exported_name` | 0 to 445 | +0.09 | only in one | - |
| `tokio` | `macro_call` | 640 to 1382 | +0.55 | +0.63 | -0.09 |
| `tokio` | `type_user` | 0 to 1064 | +0.20 | only in one | - |
| `tokio` | `macro_gap` | 3 to 652 | +0.10 | +0.18 | -0.08 |
| `tokio` | `type_use` | 2401 to 2748 | +0.07 | +0.07 | -0.00 |
| `tokio` | `function` | 1532 to 1532 | +0.07 | +0.00 | +0.07 |
| `tokio` | `crate_ids` | 54 to 59 | +0.07 | +0.05 | +0.02 |
| `serde` | `type_user` | 0 to 4253 | +0.83 | only in one | - |
| `serde` | `outside_name` | 0 to 1115 | +0.23 | only in one | - |
| `serde` | `outside_gap` | 0 to 1115 | +0.20 | only in one | - |
| `serde` | `macro_call` | 475 to 475 | +0.07 | +0.00 | +0.07 |
| `serde` | `type_relation` | 1508 to 1837 | +0.07 | +0.07 | +0.00 |
| `serde` | `crate_ids` | 43 to 51 | +0.04 | +0.09 | -0.05 |
| `anstream` | `type_user` | 0 to 462 | +0.09 | only in one | - |
| `anstream` | `type_use` | 549 to 813 | +0.06 | +0.06 | +0.00 |
| `anstream` | `macro_call` | 6 to 72 | +0.04 | +0.14 | -0.10 |
| `anstream` | `syntax_edge` | 463 to 579 | +0.03 | +0.02 | +0.00 |
| `anstream` | `item_of_call` | 9 to 125 | +0.02 | +0.03 | -0.00 |
| `toml_edit` | `type_user` | 0 to 1972 | +0.38 | only in one | - |
| `toml_edit` | `type_use` | 2337 to 2664 | +0.07 | +0.07 | +0.00 |
| `toml_edit` | `outside_name` | 0 to 227 | +0.05 | only in one | - |
| `toml_edit` | `method` | 550 to 613 | +0.04 | +0.03 | +0.02 |
| `toml_edit` | `outside_gap` | 0 to 227 | +0.04 | only in one | - |
| `toml_edit` | `macro_call` | 14 to 88 | +0.04 | +0.04 | +0.00 |
| `objc2-quartz-core` | `macro_call` | 8433 to 8566 | +4.53 | +0.15 | +4.38 |
| `objc2-quartz-core` | `outside_name` | 0 to 7098 | +1.47 | only in one | - |
| `objc2-quartz-core` | `type_user` | 0 to 5314 | +1.02 | only in one | - |
| `objc2-quartz-core` | `outside_gap` | 0 to 2413 | +0.43 | only in one | - |
| `objc2-quartz-core` | `used_macro` | 0 to 34 | +0.22 | only in one | - |
| `objc2-quartz-core` | `crate_ids` | 43 to 48 | +0.14 | +0.10 | +0.05 |
| `ash` | `type_user` | 0 to 56061 | +10.71 | only in one | - |
| `ash` | `type_use` | 58037 to 83024 | +5.33 | +5.33 | +0.00 |
| `ash` | `macro_call` | 238 to 6750 | +3.34 | +16.14 | -12.80 |
| `ash` | `syntax_edge` | 64383 to 75546 | +2.27 | +2.24 | +0.03 |
| `ash` | `item_of_call` | 5646 to 16809 | +2.13 | +2.16 | -0.04 |
| `ash` | `impl` | 9740 to 16252 | +1.79 | +1.87 | -0.09 |
| `ploke` | `type_user` | 0 to 112179 | +21.54 | only in one | - |
| `ploke` | `type_use` | 73808 to 165333 | +19.72 | +19.63 | +0.09 |
| `ploke` | `macro_call` | 1004 to 20399 | +12.28 | +72.15 | -59.87 |
| `ploke` | `crate_ids` | 983 to 1230 | +7.72 | +2.90 | +4.82 |
| `ploke` | `syntax_edge` | 126272 to 163053 | +7.50 | +7.31 | +0.19 |
| `ploke` | `item_of_call` | 5130 to 39570 | +6.57 | +6.66 | -0.09 |

## All lines

### `semver`

|  | start | nomon | wren | merged | merged to the better |
|---|---|---|---|---|---|
| space: code items | 182 | 182 | 182 | 213 | +17% |
| space: rows | 3,846 | 2,718 | 4,266 | 3,634 | +34% |
| space: graph in memory, MB | 1.0 | 0.743 | 0.955 | 1.3 | +79% |
| space: keyword index, MB | 0.483 | 0.489 | 0.487 | 0.419 | -14% |
| space: graph in a file, MB | 0.762 | 0.696 | 0.868 | 0.930 | +34% |
| space: peak live memory, parse to store, MB | 2.2 | 2.6 | 2.5 | 3.0 | +18% |
| space: all with vectors in memory, MB | 2.5 | 2.2 | 2.5 | 2.9 | +31% |
| space: all with vectors in a file, MB | 2.0 | 2.0 | 2.1 | 1.3 | -34% |
| space: items with a vector | 168 | 168 | 168 | 168 | +0% |
| peak live memory in parse, MB | 2.4 | 2.3 | 2.6 | 2.9 | +28% |
| live memory after parse, MB | 0.747 | 0.660 | 0.755 | 0.853 | +29% |
| peak live memory in link, MB | 1.6 | 1.6 | 1.7 | 1.2 | -21% |
| live memory after link, MB | 0.723 | 0.616 | 0.638 | 1.0 | +65% |
| peak live memory in store, MB | 2.2 | 2.3 | 2.4 | 2.8 | +24% |
| live memory after store, MB | 1.4 | 1.1 | 1.3 | 1.4 | +23% |
| after 0 edits: memory at rest, MB | 40.0 | 42.3 | 40.8 | 48.3 | +18% |
| after 0 edits: saved file, MB | 2.0 | 2.0 | 2.1 | 1.3 | -34% |
| after 20 edits: memory at rest, MB | 51.9 | 49.6 | 46.9 | 53.3 | +14% |
| after 20 edits: the edit until search is current, ms | 113 | 86.3 | 56.0 | 69.7 | +25% |
| after 20 edits: saved file, MB | 5.0 | 4.9 | 2.9 | 2.1 | -27% |
| after 200 edits: memory at rest, MB | 144 | 117 | 55.2 | 61.9 | +12% |
| after 200 edits: the edit until search is current, ms | 379 | 358 | 58.5 | 70.0 | +20% |
| after 200 edits: saved file, MB | 66.6 | 68.7 | 10.2 | 9.4 | -8% |
| index until search ready, ms | 228 | 224 | 168 | 168 | -0% |
| - collect items, ms | 56.9 | 65.5 | 8.9 | 8.0 | -11% |
| - vectors, ms | 112 | 113 | 118 | 107 | -5% |
| - keyword index, ms | 27.0 | 21.5 | 12.1 | 20.0 | +66% |
| index, CPU ms | 287 | 275 | 188 | 192 | +2% |
| index: peak memory, MB | 44.9 | 47.5 | 45.4 | 54.7 | +20% |
| index: memory at rest, MB | 40.1 | 42.1 | 40.5 | 47.7 | +18% |
| edit until search is current, ms | 96.9 | 70.0 | 60.0 | 73.8 | +23% |
| - edit: scan, ms | 49.2 | 26.3 | 28.0 | 35.0 | +33% |
| question: lookup, ms | 0.779 | 0.682 | 0.781 | 0.909 | +33% |
| question: lookup that finds nothing, ms | 0.656 | 0.599 | 0.688 | 2.4 | +305% |
| question: edges, ms | 8.9 | 8.2 | 7.9 | 13.8 | +75% |
| question: neighbours, small file, ms | 5.1 | 4.6 | 4.0 | 5.1 | +27% |
| question: neighbours, large file, ms | 9.1 | 8.3 | 7.3 | 7.5 | +3% |
| question: related types of 12 hits, ms | 185 | 204 | 7.1 | 5.7 | -21% |
| question: keyword search, ms | 0.040 | 0.048 | 0.048 | 0.040 | -17% |
| question: search by meaning, ms | 3.9 | 5.5 | 4.4 | 5.2 | +17% |
| holds: code items | 182 | 182 | 182 | 213 | +17% |
| holds: rows of all tables | 4,015 | 2,887 | 4,435 | 4,295 | +49% |
| saved file, MB | 2.0 | 2.0 | 2.1 | 1.3 | -35% |
| question: (part) all gaps, ms | - | - | - | 0.197 | - |
| step: parse, ms | 8.3 | 9.3 | 8.0 | 10.9 | +36% |
| step: link, ms | 2.6 | 2.4 | 2.8 | 1.3 | -44% |
| step: store, ms | 17.6 | 10.3 | 11.7 | 14.0 | +36% |

Tables that differ most: rows, kB in memory, bytes for each row

|  | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 1301, 210, 161 | - | 1061, 172, 162 | - |
| `type_use_by_root` | - | - | 360, 70, 195 | - |
| `crate_ids` | - | 39, 58, 1476 | - | 44, 67, 1523 |
| `type_user` | - | - | - | 281, 54, 192 |
| `type_use` | 360, 72, 201 | 360, 77, 214 | 360, 70, 195 | 529, 113, 214 |
| `type_contains_by_child` | - | - | 197, 34, 173 | - |
| `type_relation_by_target` | - | - | 178, 31, 173 | - |
| `param` | 63, 12, 194 | 139, 27, 193 | 63, 12, 194 | 188, 36, 191 |

Items with a vector, start: 168, 156 distinct texts, largest group 5, in groups over 64: 0

Made text, nomon: 0 calls, 0 bytes, 0 distinct with 0 bytes (saves 0%), largest group 0; 0 items, 0 bytes, 0 distinct with 0 bytes (saves 0%), largest group 0; 0 bytes belong to items, 0 to calls that made none; rows of texts in memory 0 bytes, with each text once 0

Items with a vector, nomon: 168, 156 distinct texts, largest group 5, in groups over 64: 0

Items with a vector, wren: 168, 156 distinct texts, largest group 5, in groups over 64: 0

Made text, merged: 41 calls, 3864 bytes, 37 distinct with 3453 bytes (saves 11%), largest group 2; 72 items, 5977 bytes, 44 distinct with 3974 bytes (saves 34%), largest group 8; 3864 bytes belong to items, 0 to calls that made none; rows of texts in memory 10089 bytes, with each text once 14460

Items with a vector, merged: 168, 156 distinct texts, largest group 5, in groups over 64: 0

### `petgraph`

|  | start | nomon | wren | merged | merged to the better |
|---|---|---|---|---|---|
| space: code items | 2,451 | 2,888 | 2,451 | 3,173 | +29% |
| space: rows | 82,469 | 70,367 | 99,909 | 95,490 | +36% |
| space: graph in memory, MB | 18.0 | 16.5 | 19.3 | 22.6 | +37% |
| space: keyword index, MB | 5.8 | 6.2 | 5.8 | 4.3 | -25% |
| space: graph in a file, MB | 14.3 | 15.6 | 17.8 | 21.6 | +39% |
| space: peak live memory, parse to store, MB | 37.0 | 45.7 | 42.2 | 62.7 | +48% |
| space: all with vectors in memory, MB | 48.8 | 48.2 | 39.9 | 43.4 | +9% |
| space: all with vectors in a file, MB | 55.0 | 66.3 | 58.5 | 27.5 | -53% |
| space: items with a vector | 2,338 | 2,775 | 2,338 | 2,775 | +19% |
| peak live memory in parse, MB | 19.0 | 19.8 | 18.4 | 21.7 | +18% |
| live memory after parse, MB | 11.7 | 13.7 | 13.5 | 17.6 | +30% |
| peak live memory in link, MB | 25.9 | 32.5 | 31.3 | 21.4 | -32% |
| live memory after link, MB | 11.0 | 11.5 | 10.7 | 17.3 | +61% |
| peak live memory in store, MB | 37.2 | 45.9 | 42.4 | 62.4 | +47% |
| live memory after store, MB | 21.0 | 19.8 | 22.3 | 25.5 | +29% |
| index until search ready, ms | 22,197 | 22,063 | 14,147 | 14,308 | +1% |
| - collect items, ms | 6,436 | 2,895 | 111 | 226 | +103% |
| - vectors, ms | 14,963 | 18,428 | 13,455 | 13,494 | +0% |
| - keyword index, ms | 362 | 348 | 165 | 151 | -8% |
| index, CPU ms | 23,221 | 22,622 | 14,486 | 14,707 | +2% |
| index: peak memory, MB | 165 | 200 | 165 | 199 | +20% |
| index: memory at rest, MB | 124 | 138 | 125 | 141 | +12% |
| edit until search is current, ms | 2,270 | 3,353 | 1,495 | 2,233 | +49% |
| - edit: scan, ms | 739 | 511 | 513 | 635 | +24% |
| question: lookup, ms | 2.0 | 1.6 | 2.0 | 1.8 | +17% |
| question: lookup that finds nothing, ms | 1.7 | 1.4 | 1.8 | 4.1 | +189% |
| question: edges, ms | 69.5 | 34.5 | 41.0 | 29.1 | -16% |
| question: neighbours, small file, ms | 25.1 | 4.3 | 15.8 | 4.8 | +12% |
| question: neighbours, large file, ms | 186 | 41.5 | 54.5 | 17.3 | -58% |
| question: related types of 12 hits, ms | 4,125 | 5,131 | 26.7 | 11.0 | -59% |
| question: keyword search, ms | 0.835 | 0.863 | 0.777 | 0.640 | -18% |
| question: search by meaning, ms | 10.9 | 12.6 | 13.7 | 14.7 | +17% |
| holds: code items | 2,451 | 2,888 | 2,451 | 3,173 | +29% |
| holds: rows of all tables | 84,808 | 73,143 | 102,248 | 106,165 | +45% |
| saved file, MB | 55.0 | 66.4 | 58.5 | 27.5 | -53% |
| question: (part) all gaps, ms | - | - | - | 3.1 | - |
| step: parse, ms | 86.0 | 116 | 77.3 | 124 | +61% |
| step: link, ms | 72.5 | 69.5 | 77.9 | 27.8 | -60% |
| step: store, ms | 198 | 208 | 236 | 266 | +27% |

Tables that differ most: rows, kB in memory, bytes for each row

|  | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 27603, 4441, 161 | - | 24811, 3993, 161 | - |
| `type_user` | - | - | - | 12691, 2463, 194 |
| `type_use_by_root` | - | - | 9317, 1855, 199 | - |
| `crate_ids` | - | 51, 1398, 27416 | - | 57, 1553, 27240 |
| `type_use` | 9206, 1897, 206 | 10586, 2339, 221 | 9317, 1855, 199 | 13414, 2961, 221 |
| `macro_call` | - | 990, 631, 637 | - | 1320, 1103, 836 |
| `type_relation_by_target` | - | - | 5669, 950, 168 | - |
| `type_contains_by_child` | - | - | 5282, 910, 172 | - |

Items with a vector, start: 2338, 2052 distinct texts, largest group 15, in groups over 64: 0

Made text, nomon: 925 calls, 367495 bytes, 925 distinct with 367495 bytes (saves 0%), largest group 1; 539 items, 96192 bytes, 403 distinct with 85290 bytes (saves 11%), largest group 12; 65325 bytes belong to items, 289464 to calls that made none; rows of texts in memory 492490 bytes, with each text once 614898

Items with a vector, nomon: 2775, 2349 distinct texts, largest group 15, in groups over 64: 0

Items with a vector, wren: 2338, 2052 distinct texts, largest group 15, in groups over 64: 0

Made text, merged: 1255 calls, 420738 bytes, 1242 distinct with 417994 bytes (saves 1%), largest group 3; 1154 items, 170098 bytes, 727 distinct with 136310 bytes (saves 20%), largest group 120; 118568 bytes belong to items, 289464 to calls that made none; rows of texts in memory 590519 bytes, with each text once 751348

Items with a vector, merged: 2775, 2349 distinct texts, largest group 15, in groups over 64: 0

### `syn`

|  | start | nomon | wren | merged | merged to the better |
|---|---|---|---|---|---|
| space: code items | 1,734 | 3,076 | 1,734 | 3,077 | +77% |
| space: rows | 59,823 | 67,175 | 54,208 | 76,787 | +42% |
| space: graph in memory, MB | 15.0 | 17.0 | 11.0 | 22.3 | +104% |
| space: keyword index, MB | 4.4 | 6.4 | 4.4 | 4.2 | -6% |
| space: graph in a file, MB | 10.4 | 16.3 | 10.1 | 21.7 | +114% |
| space: peak live memory, parse to store, MB | 35.0 | 52.6 | 30.9 | 72.9 | +136% |
| space: all with vectors in memory, MB | 28.2 | 52.6 | 28.7 | 52.1 | +81% |
| space: all with vectors in a file, MB | 35.5 | 72.4 | 35.3 | 28.0 | -21% |
| space: items with a vector | 1,653 | 2,995 | 1,653 | 2,995 | +81% |
| peak live memory in parse, MB | 32.0 | 38.0 | 36.5 | 42.1 | +15% |
| live memory after parse, MB | 14.0 | 19.1 | 14.6 | 23.6 | +62% |
| peak live memory in link, MB | 28.1 | 43.0 | 30.6 | 30.9 | +1% |
| live memory after link, MB | 16.2 | 20.7 | 13.8 | 27.4 | +98% |
| peak live memory in store, MB | 35.2 | 52.8 | 31.1 | 72.5 | +133% |
| live memory after store, MB | 22.5 | 25.8 | 18.4 | 30.3 | +64% |
| index until search ready, ms | 11,845 | 27,801 | 7,686 | 18,062 | +135% |
| - collect items, ms | 3,825 | 3,628 | 70.6 | 721 | +922% |
| - vectors, ms | 7,326 | 22,852 | 7,062 | 16,381 | +132% |
| - keyword index, ms | 287 | 550 | 134 | 248 | +85% |
| index, CPU ms | 12,691 | 28,597 | 8,069 | 18,716 | +132% |
| index: peak memory, MB | 171 | 253 | 165 | 250 | +51% |
| index: memory at rest, MB | 104 | 148 | 97.8 | 145 | +48% |
| edit until search is current, ms | 1,025 | 1,477 | 643 | 1,122 | +74% |
| - edit: scan, ms | 688 | 883 | 454 | 800 | +76% |
| question: lookup, ms | 0.925 | 0.732 | 0.958 | 0.935 | +28% |
| question: lookup that finds nothing, ms | 0.776 | 0.609 | 0.831 | 2.6 | +320% |
| question: edges, ms | 36.3 | 7.9 | 29.5 | 14.3 | +81% |
| question: neighbours, small file, ms | 20.8 | 4.6 | 13.6 | 4.8 | +6% |
| question: neighbours, large file, ms | 118 | 17.7 | 25.3 | 9.0 | -49% |
| question: related types of 12 hits, ms | 1,598 | 4,425 | 13.6 | 9.6 | -29% |
| question: keyword search, ms | 0.537 | 0.737 | 0.539 | 0.464 | -14% |
| question: search by meaning, ms | 9.5 | 14.6 | 11.0 | 14.9 | +36% |
| holds: code items | 1,734 | 3,076 | 1,734 | 3,077 | +77% |
| holds: rows of all tables | 61,477 | 70,171 | 55,862 | 88,435 | +58% |
| saved file, MB | 35.5 | 72.5 | 35.3 | 28.0 | -21% |
| question: (part) all gaps, ms | - | - | - | 2.6 | - |
| step: parse, ms | 180 | 403 | 200 | 372 | +86% |
| step: link, ms | 97.4 | 110 | 96.7 | 47.8 | -51% |
| step: store, ms | 186 | 272 | 177 | 329 | +86% |

Tables that differ most: rows, kB in memory, bytes for each row

|  | start | nomon | wren | merged |
|---|---|---|---|---|
| `macro_call` | - | 2057, 1818, 884 | - | 2204, 4447, 2018 |
| `id_crate` | 22136, 3561, 161 | - | 13852, 2229, 161 | - |
| `type_user` | - | - | - | 7962, 1525, 191 |
| `crate_ids` | - | 54, 1370, 25374 | - | 59, 1353, 22938 |
| `type_use` | 4902, 990, 202 | 9969, 2133, 214 | 4918, 959, 195 | 9988, 2138, 214 |
| `type_use_by_root` | - | - | 4918, 959, 195 | - |
| `type_relation` | 2076, 411, 198 | 6125, 1206, 197 | 2083, 412, 198 | 6330, 1246, 197 |
| `syntax_edge` | 6240, 1248, 200 | 9767, 1960, 201 | 6252, 1250, 200 | 9801, 1966, 201 |

Items with a vector, start: 1653, 1531 distinct texts, largest group 22, in groups over 64: 0

Made text, nomon: 1782 calls, 1270027 bytes, 1782 distinct with 1270027 bytes (saves 0%), largest group 1; 2331 items, 614524 bytes, 2120 distinct with 597417 bytes (saves 3%), largest group 103; 404576 bytes belong to items, 726037 to calls that made none; rows of texts in memory 1509569 bytes, with each text once 1744881

Items with a vector, nomon: 2995, 2662 distinct texts, largest group 103, in groups over 64: 103

Items with a vector, wren: 1653, 1531 distinct texts, largest group 22, in groups over 64: 0

Made text, merged: 1918 calls, 1272798 bytes, 1843 distinct with 1271346 bytes (saves 0%), largest group 16; 2333 items, 614752 bytes, 2122 distinct with 597645 bytes (saves 3%), largest group 103; 404710 bytes belong to items, 728674 to calls that made none; rows of texts in memory 1530037 bytes, with each text once 1774139

Items with a vector, merged: 2995, 2662 distinct texts, largest group 103, in groups over 64: 103

### `tokio`

|  | start | nomon | wren | merged | merged to the better |
|---|---|---|---|---|---|
| space: code items | 2,019 | 2,944 | 2,019 | 3,008 | +49% |
| space: rows | 71,809 | 29,904 | 28,447 | 34,542 | +21% |
| space: graph in memory, MB | 20.3 | 8.1 | 6.3 | 10.8 | +69% |
| space: keyword index, MB | 4.9 | 7.3 | 4.9 | 5.1 | +4% |
| space: graph in a file, MB | 11.9 | 8.0 | 6.0 | 9.6 | +61% |
| space: peak live memory, parse to store, MB | 63.2 | 65.9 | 66.3 | 47.2 | -28% |
| space: all with vectors in memory, MB | 37.4 | 47.9 | 30.9 | 45.0 | +46% |
| space: all with vectors in a file, MB | 40.7 | 55.8 | 34.7 | 15.3 | -56% |
| space: items with a vector | 1,811 | 2,719 | 1,811 | 2,719 | +50% |
| peak live memory in parse, MB | 39.8 | 39.9 | 40.0 | 45.7 | +15% |
| live memory after parse, MB | 39.2 | 38.6 | 39.4 | 44.0 | +14% |
| peak live memory in link, MB | 63.2 | 65.9 | 66.3 | 46.2 | -30% |
| live memory after link, MB | 17.1 | 14.1 | 11.4 | 19.9 | +75% |
| peak live memory in store, MB | 37.3 | 26.1 | 19.0 | 27.5 | +45% |
| live memory after store, MB | 22.8 | 11.5 | 8.8 | 13.1 | +49% |
| index until search ready, ms | 12,015 | 21,585 | 9,872 | 16,745 | +70% |
| - collect items, ms | 1,834 | 1,729 | 87.1 | 270 | +210% |
| - vectors, ms | 9,218 | 18,851 | 9,074 | 15,821 | +74% |
| - keyword index, ms | 288 | 423 | 143 | 157 | +10% |
| index, CPU ms | 13,234 | 22,436 | 10,607 | 17,541 | +65% |
| index: peak memory, MB | 168 | 214 | 149 | 193 | +29% |
| index: memory at rest, MB | 134 | 132 | 89.0 | 128 | +44% |
| edit until search is current, ms | 1,784 | 1,450 | 1,005 | 985 | -2% |
| - edit: scan, ms | 1,199 | 657 | 629 | 539 | -14% |
| question: lookup, ms | 1.3 | 0.853 | 1.3 | 1.3 | +52% |
| question: lookup that finds nothing, ms | 1.2 | 0.722 | 1.1 | 6.4 | +785% |
| question: edges, ms | 27.4 | 8.3 | 26.0 | 21.8 | +162% |
| question: neighbours, small file, ms | 14.3 | 4.5 | 12.2 | 5.5 | +22% |
| question: neighbours, large file, ms | 36.1 | 7.0 | 14.5 | 8.2 | +17% |
| question: related types of 12 hits, ms | 1,805 | 878 | 6.8 | 7.1 | +5% |
| question: keyword search, ms | 0.753 | 1.1 | 0.678 | 0.704 | +4% |
| question: search by meaning, ms | 9.9 | 12.3 | 12.1 | 14.3 | +19% |
| holds: code items | 2,019 | 2,944 | 2,019 | 3,008 | +49% |
| holds: rows of all tables | 73,621 | 32,624 | 30,259 | 45,148 | +49% |
| saved file, MB | 40.7 | 55.9 | 34.7 | 15.3 | -56% |
| question: (part) all gaps, ms | - | - | - | 21.1 | - |
| step: parse, ms | 238 | 247 | 240 | 259 | +8% |
| step: link, ms | 246 | 193 | 251 | 45.4 | -76% |
| step: store, ms | 173 | 103 | 83.3 | 116 | +39% |

Tables that differ most: rows, kB in memory, bytes for each row

|  | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 27036, 4350, 161 | - | 7240, 1166, 161 | - |
| `named_type` | 15505, 2544, 164 | 2094, 329, 157 | 1868, 308, 165 | 2259, 356, 158 |
| `type_contains` | 9718, 1772, 182 | 1689, 329, 195 | 1442, 268, 186 | 1803, 364, 202 |
| `macro_call` | - | 640, 545, 852 | - | 1382, 1091, 790 |
| `syntax_edge` | 4928, 978, 198 | 8946, 1774, 198 | 4900, 973, 199 | 9029, 1791, 198 |
| `reference_type` | 3912, 676, 173 | 523, 90, 172 | 430, 75, 174 | 583, 102, 175 |
| `crate_ids` | - | 54, 497, 9202 | - | 59, 563, 9550 |
| `type_use_by_root` | - | - | 1563, 306, 196 | - |

Items with a vector, start: 1811, 1695 distinct texts, largest group 10, in groups over 64: 0

Made text, nomon: 533 calls, 346510 bytes, 529 distinct with 344835 bytes (saves 0%), largest group 2; 826 items, 471908 bytes, 626 distinct with 381692 bytes (saves 19%), largest group 5; 335303 bytes belong to items, 10979 to calls that made none; rows of texts in memory 417892 bytes, with each text once 486674

Items with a vector, nomon: 2719, 2448 distinct texts, largest group 10, in groups over 64: 0

Items with a vector, wren: 1811, 1695 distinct texts, largest group 10, in groups over 64: 0

Made text, merged: 626 calls, 356875 bytes, 618 distinct with 354939 bytes (saves 1%), largest group 2; 968 items, 485864 bytes, 708 distinct with 391192 bytes (saves 19%), largest group 30; 344551 bytes belong to items, 12096 to calls that made none; rows of texts in memory 442244 bytes, with each text once 522157

Items with a vector, merged: 2719, 2448 distinct texts, largest group 10, in groups over 64: 0

### `serde`

|  | start | nomon | wren | merged | merged to the better |
|---|---|---|---|---|---|
| space: code items | 6.0 | 795 | 6.0 | 795 | +13150% |
| space: rows | 16,223 | 24,115 | 33.0 | 30,867 | +93436% |
| space: graph in memory, MB | 3.7 | 5.4 | 0.108 | 8.0 | +7293% |
| space: keyword index, MB | 0.042 | 1.5 | 0.041 | 1.0 | +2424% |
| space: graph in a file, MB | 2.4 | 5.0 | 0.082 | 6.6 | +7930% |
| space: peak live memory, parse to store, MB | 16.6 | 34.1 | 17.1 | 29.0 | +70% |
| space: all with vectors in memory, MB | 3.8 | 14.0 | 0.220 | 14.2 | +6368% |
| space: all with vectors in a file, MB | 2.4 | 14.4 | 0.098 | 8.2 | +8283% |
| space: items with a vector | 4.0 | 790 | 4.0 | 790 | +19650% |
| peak live memory in parse, MB | 16.2 | 34.1 | 16.8 | 29.0 | +73% |
| live memory after parse, MB | 5.1 | 7.3 | 6.6 | 8.3 | +25% |
| peak live memory in link, MB | 8.2 | 15.4 | 11.2 | 9.4 | -16% |
| live memory after link, MB | 2.9 | 3.9 | 2.6 | 6.4 | +148% |
| peak live memory in store, MB | 6.9 | 14.8 | 2.9 | 18.4 | +532% |
| live memory after store, MB | 3.8 | 6.0 | 0.279 | 7.5 | +2577% |
| index until search ready, ms | 98.3 | 2,875 | 64.8 | 1,288 | +1890% |
| - collect items, ms | 2.7 | 523 | 0.812 | 65.8 | +8004% |
| - vectors, ms | 1.9 | 1,939 | 3.0 | 889 | +29575% |
| - keyword index, ms | 6.1 | 87.9 | 2.3 | 60.4 | +2541% |
| index, CPU ms | 176 | 3,084 | 131 | 1,417 | +978% |
| index: peak memory, MB | 62.2 | 112 | 62.2 | 113 | +82% |
| index: memory at rest, MB | 44.6 | 67.6 | 40.0 | 71.8 | +80% |
| edit until search is current, ms | unseen | 4,193 | unseen | 1,027 | -76% |
| question: lookup, ms | 0.447 | 2.6 | 0.487 | 2.7 | +447% |
| question: lookup that finds nothing, ms | 0.437 | 2.4 | 0.488 | 4.4 | +800% |
| question: edges, ms | 0.436 | 16.9 | 0.487 | 20.7 | +4143% |
| question: related types of 12 hits, ms | 20.3 | 1,308 | 2.5 | 5.3 | +110% |
| question: keyword search, ms | 0.015 | 0.167 | 0.015 | 0.138 | +817% |
| question: search by meaning, ms | 1.3 | 7.8 | 1.4 | 8.7 | +527% |
| holds: code items | 6.0 | 795 | 6.0 | 795 | +13150% |
| holds: rows of all tables | 16,228 | 24,906 | 38.0 | 33,735 | +88676% |
| saved file, MB | 2.4 | 14.4 | 0.098 | 8.2 | +8283% |
| - edit: scan, ms | - | 375 | - | 220 | -41% |
| question: neighbours, small file, ms | - | 10.4 | - | 8.0 | -23% |
| question: neighbours, large file, ms | - | 9.7 | - | 8.1 | -17% |
| question: (part) all gaps, ms | - | - | - | 2.2 | - |
| step: parse, ms | 56.1 | 312 | 44.3 | 230 | +421% |
| step: link, ms | 6.6 | 17.2 | 7.6 | 6.9 | -8% |
| step: store, ms | 40.6 | 77.9 | 4.5 | 98.8 | +2088% |

Tables that differ most: rows, kB in memory, bytes for each row

|  | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 6774, 1090, 161 | - | 7, 1, 155 | - |
| `type_use` | - | 4090, 902, 220 | - | 4090, 902, 221 |
| `named_type` | 5139, 845, 164 | 3565, 564, 158 | - | 3565, 566, 159 |
| `type_user` | - | - | - | 4253, 826, 194 |
| `crate_ids` | - | 43, 500, 11622 | - | 51, 544, 10664 |
| `type_contains` | 2657, 484, 182 | 2236, 435, 194 | - | 2236, 451, 202 |
| `type_argument` | - | 2186, 405, 185 | - | 2186, 406, 186 |
| `type_relation` | - | 1508, 302, 200 | - | 1837, 367, 200 |

Items with a vector, start: 4, 4 distinct texts, largest group 1, in groups over 64: 0

Made text, nomon: 474 calls, 95215 bytes, 64 distinct with 19566 bytes (saves 79%), largest group 8; 286 items, 66465 bytes, 83 distinct with 14109 bytes (saves 79%), largest group 8; 66164 bytes belong to items, 28400 to calls that made none; rows of texts in memory 158095 bytes, with each text once 92650

Items with a vector, nomon: 790, 497 distinct texts, largest group 33, in groups over 64: 0

Items with a vector, wren: 4, 4 distinct texts, largest group 1, in groups over 64: 0

Made text, merged: 474 calls, 100087 bytes, 64 distinct with 20196 bytes (saves 80%), largest group 8; 286 items, 71337 bytes, 83 distinct with 14739 bytes (saves 79%), largest group 8; 71036 bytes belong to items, 28400 to calls that made none; rows of texts in memory 163795 bytes, with each text once 93304

Items with a vector, merged: 790, 497 distinct texts, largest group 33, in groups over 64: 0

### `anstream`

|  | start | nomon | wren | merged | merged to the better |
|---|---|---|---|---|---|
| space: code items | 204 | 213 | 204 | 263 | +29% |
| space: rows | 5,100 | 3,601 | 5,788 | 5,259 | +46% |
| space: graph in memory, MB | 1.2 | 0.928 | 1.2 | 4.4 | +376% |
| space: keyword index, MB | 0.455 | 0.488 | 0.449 | 0.383 | -15% |
| space: graph in a file, MB | 0.913 | 0.868 | 1.1 | 1.3 | +47% |
| space: peak live memory, parse to store, MB | 2.5 | 46.9 | 2.6 | 14.0 | +428% |
| space: all with vectors in memory, MB | 2.8 | 2.6 | 2.8 | 6.1 | +131% |
| space: all with vectors in a file, MB | 2.4 | 2.4 | 2.5 | 1.7 | -29% |
| space: items with a vector | 192 | 201 | 192 | 201 | +5% |
| peak live memory in parse, MB | 2.5 | 38.1 | 2.5 | 14.0 | +459% |
| live memory after parse, MB | 0.837 | 0.868 | 0.978 | 1.2 | +36% |
| peak live memory in link, MB | 2.0 | 2.1 | 2.4 | 1.4 | -32% |
| live memory after link, MB | 0.731 | 0.685 | 0.743 | 1.1 | +68% |
| peak live memory in store, MB | 2.5 | 2.6 | 2.7 | 3.8 | +43% |
| live memory after store, MB | 1.5 | 1.2 | 1.5 | 1.7 | +37% |
| index until search ready, ms | 335 | 895 | 244 | 490 | +101% |
| - collect items, ms | 78.4 | 118 | 11.1 | 15.2 | +36% |
| - vectors, ms | 183 | 200 | 182 | 160 | -13% |
| - keyword index, ms | 33.4 | 29.2 | 14.0 | 24.9 | +79% |
| index, CPU ms | 405 | 1,619 | 268 | 710 | +165% |
| index: peak memory, MB | 45.5 | 97.7 | 45.9 | 71.0 | +55% |
| index: memory at rest, MB | 40.4 | 48.7 | 41.4 | 58.5 | +41% |
| edit until search is current, ms | 167 | 640 | 100 | 125 | +25% |
| - edit: scan, ms | 65.2 | 532 | 36.2 | 57.4 | +58% |
| question: lookup, ms | 1.0 | 0.838 | 1.0 | 1.2 | +44% |
| question: lookup that finds nothing, ms | 0.909 | 0.726 | 0.931 | 3.0 | +319% |
| question: edges, ms | 10.3 | 9.5 | 9.2 | 16.3 | +77% |
| question: neighbours, small file, ms | 5.8 | 5.3 | 4.5 | 5.7 | +26% |
| question: neighbours, large file, ms | 11.3 | 9.5 | 8.5 | 8.1 | -5% |
| question: related types of 12 hits, ms | 321 | 309 | 8.7 | 6.9 | -21% |
| question: keyword search, ms | 0.047 | 0.050 | 0.047 | 0.040 | -14% |
| question: search by meaning, ms | 4.7 | 6.5 | 5.3 | 6.7 | +26% |
| holds: code items | 204 | 213 | 204 | 263 | +29% |
| holds: rows of all tables | 5,293 | 3,803 | 5,981 | 6,032 | +59% |
| saved file, MB | 2.4 | 2.4 | 2.5 | 1.7 | -29% |
| question: (part) all gaps, ms | - | - | - | 0.242 | - |
| step: parse, ms | 9.2 | 518 | 9.5 | 229 | +2323% |
| step: link, ms | 3.1 | 2.8 | 3.2 | 1.6 | -41% |
| step: store, ms | 20.8 | 13.0 | 14.8 | 20.3 | +56% |

Tables that differ most: rows, kB in memory, bytes for each row

|  | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 1839, 295, 161 | - | 1491, 240, 161 | - |
| `type_use_by_root` | - | - | 549, 107, 195 | - |
| `crate_ids` | - | 46, 82, 1787 | - | 52, 101, 1948 |
| `type_user` | - | - | - | 462, 89, 192 |
| `type_use` | 546, 110, 202 | 549, 118, 215 | 549, 107, 195 | 813, 175, 216 |
| `type_contains_by_child` | - | - | 303, 52, 173 | - |
| `macro_call` | - | 6, 12, 2061 | - | 72, 51, 709 |
| `type_relation_by_target` | - | - | 241, 41, 169 | - |

Items with a vector, start: 192, 160 distinct texts, largest group 8, in groups over 64: 0

Made text, nomon: 6 calls, 10697 bytes, 6 distinct with 10697 bytes (saves 0%), largest group 1; 9 items, 6840 bytes, 9 distinct with 6840 bytes (saves 0%), largest group 1; 6840 bytes belong to items, 3851 to calls that made none; rows of texts in memory 11493 bytes, with each text once 12265

Items with a vector, nomon: 201, 169 distinct texts, largest group 8, in groups over 64: 0

Items with a vector, wren: 192, 160 distinct texts, largest group 8, in groups over 64: 0

Made text, merged: 72 calls, 17386 bytes, 72 distinct with 17386 bytes (saves 0%), largest group 1; 125 items, 16782 bytes, 79 distinct with 13748 bytes (saves 18%), largest group 16; 13499 bytes belong to items, 3881 to calls that made none; rows of texts in memory 28248 bytes, with each text once 37064

Items with a vector, merged: 201, 169 distinct texts, largest group 8, in groups over 64: 0

### `toml_edit`

|  | start | nomon | wren | merged | merged to the better |
|---|---|---|---|---|---|
| space: code items | 921 | 933 | 921 | 996 | +8% |
| space: rows | 27,410 | 17,830 | 28,269 | 21,601 | +21% |
| space: graph in memory, MB | 5.8 | 4.1 | 5.4 | 8.7 | +113% |
| space: keyword index, MB | 1.6 | 1.7 | 1.6 | 1.4 | -13% |
| space: graph in a file, MB | 4.6 | 3.9 | 5.0 | 4.7 | +23% |
| space: peak live memory, parse to store, MB | 12.1 | 49.3 | 11.9 | 20.5 | +73% |
| space: all with vectors in memory, MB | 14.7 | 14.5 | 14.7 | 19.1 | +32% |
| space: all with vectors in a file, MB | 15.9 | 15.4 | 16.3 | 6.6 | -57% |
| space: items with a vector | 890 | 902 | 890 | 902 | +1% |
| peak live memory in parse, MB | 7.0 | 49.6 | 7.9 | 20.9 | +164% |
| live memory after parse, MB | 4.0 | 4.3 | 5.1 | 5.0 | +18% |
| peak live memory in link, MB | 9.3 | 10.7 | 11.9 | 6.0 | -44% |
| live memory after link, MB | 3.5 | 3.3 | 3.6 | 5.1 | +55% |
| peak live memory in store, MB | 12.3 | 11.7 | 12.0 | 14.5 | +24% |
| live memory after store, MB | 6.7 | 5.1 | 6.4 | 6.0 | +18% |
| index until search ready, ms | 3,424 | 3,587 | 2,557 | 2,431 | -5% |
| - collect items, ms | 890 | 530 | 35.5 | 37.3 | +5% |
| - vectors, ms | 2,326 | 2,462 | 2,370 | 1,986 | -16% |
| - keyword index, ms | 104 | 90.2 | 44.4 | 49.7 | +12% |
| index, CPU ms | 3,676 | 4,293 | 2,653 | 2,814 | +6% |
| index: peak memory, MB | 77.5 | 110 | 76.2 | 106 | +39% |
| index: memory at rest, MB | 64.4 | 69.7 | 63.0 | 80.1 | +27% |
| edit until search is current, ms | 450 | 785 | 256 | 259 | +1% |
| - edit: scan, ms | 213 | 530 | 117 | 127 | +8% |
| question: lookup, ms | 1.0 | 0.813 | 1.1 | 1.0 | +29% |
| question: lookup that finds nothing, ms | 0.961 | 0.758 | 0.995 | 2.6 | +243% |
| question: edges, ms | 35.3 | 12.6 | 19.8 | 17.4 | +38% |
| question: neighbours, small file, ms | 27.4 | 8.6 | 11.3 | 6.4 | -25% |
| question: neighbours, large file, ms | 47.7 | 16.0 | 18.2 | 10.4 | -35% |
| question: related types of 12 hits, ms | 957 | 1,044 | 15.7 | 6.9 | -56% |
| question: keyword search, ms | 0.161 | 0.167 | 0.169 | 0.137 | -18% |
| question: search by meaning, ms | 5.8 | 7.4 | 7.2 | 7.1 | -1% |
| holds: code items | 921 | 933 | 921 | 996 | +8% |
| holds: rows of all tables | 28,301 | 18,733 | 29,160 | 25,133 | +34% |
| saved file, MB | 15.9 | 15.4 | 16.3 | 6.6 | -57% |
| question: (part) all gaps, ms | - | - | - | 0.197 | - |
| step: parse, ms | 28.6 | 484 | 31.0 | 319 | +929% |
| step: link, ms | 13.5 | 15.9 | 15.1 | 8.0 | -47% |
| step: store, ms | 67.3 | 52.1 | 63.9 | 65.5 | +26% |

Tables that differ most: rows, kB in memory, bytes for each row

|  | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 9588, 1543, 161 | - | 6977, 1123, 161 | - |
| `type_use_by_root` | - | - | 2270, 444, 196 | - |
| `crate_ids` | - | 46, 366, 7965 | - | 53, 383, 7219 |
| `type_user` | - | - | - | 1972, 379, 192 |
| `type_contains_by_child` | - | - | 1867, 322, 172 | - |
| `named_type` | 3902, 640, 164 | 2366, 369, 156 | 2469, 403, 163 | 2468, 386, 156 |
| `type_relation_by_target` | - | - | 1430, 240, 168 | - |
| `param` | 175, 33, 189 | 1022, 193, 188 | 175, 33, 189 | 1115, 210, 189 |

Items with a vector, start: 890, 813 distinct texts, largest group 5, in groups over 64: 0

Made text, nomon: 14 calls, 3641 bytes, 14 distinct with 3641 bytes (saves 0%), largest group 1; 12 items, 2771 bytes, 12 distinct with 2771 bytes (saves 0%), largest group 1; 2771 bytes belong to items, 870 to calls that made none; rows of texts in memory 5307 bytes, with each text once 6927

Items with a vector, nomon: 902, 825 distinct texts, largest group 5, in groups over 64: 0

Items with a vector, wren: 890, 813 distinct texts, largest group 5, in groups over 64: 0

Made text, merged: 88 calls, 11515 bytes, 88 distinct with 11515 bytes (saves 0%), largest group 1; 149 items, 14978 bytes, 93 distinct with 11146 bytes (saves 26%), largest group 17; 10625 bytes belong to items, 890 to calls that made none; rows of texts in memory 24119 bytes, with each text once 35271

Items with a vector, merged: 902, 825 distinct texts, largest group 5, in groups over 64: 0

### `objc2-quartz-core`

|  | start | nomon | wren | merged | merged to the better |
|---|---|---|---|---|---|
| space: code items | 295 | 1,781 | 295 | 1,811 | +514% |
| space: rows | 5,559 | 39,672 | 5,771 | 55,122 | +855% |
| space: graph in memory, MB | 1.6 | 17.0 | 1.3 | 30.0 | +2205% |
| space: keyword index, MB | 0.417 | 3.0 | 0.413 | 2.6 | +538% |
| space: graph in a file, MB | 1.1 | 17.3 | 1.2 | 27.0 | +2158% |
| space: peak live memory, parse to store, MB | 4.0 | 70.0 | 3.9 | 69.2 | +1675% |
| space: all with vectors in memory, MB | 4.0 | 35.9 | 3.6 | 32.9 | +803% |
| space: all with vectors in a file, MB | 3.6 | 46.7 | 3.7 | 30.7 | +740% |
| space: items with a vector | 264 | 1,750 | 264 | 1,750 | +563% |
| peak live memory in parse, MB | 2.6 | 70.0 | 3.0 | 65.7 | +2088% |
| live memory after parse, MB | 1.3 | 17.2 | 1.0 | 25.7 | +2371% |
| peak live memory in link, MB | 3.3 | 47.6 | 3.1 | 28.5 | +809% |
| live memory after link, MB | 1.6 | 15.4 | 1.3 | 25.6 | +1846% |
| peak live memory in store, MB | 4.2 | 49.4 | 4.1 | 64.4 | +1485% |
| live memory after store, MB | 2.4 | 18.3 | 2.1 | 26.5 | +1183% |
| index until search ready, ms | 606 | 14,016 | 379 | 6,513 | +1617% |
| - collect items, ms | 175 | 2,075 | 11.6 | 1,353 | +11510% |
| - vectors, ms | 332 | 8,568 | 313 | 2,921 | +833% |
| - keyword index, ms | 49.2 | 495 | 13.8 | 594 | +4218% |
| index, CPU ms | 694 | 17,482 | 410 | 8,444 | +1960% |
| index: peak memory, MB | 49.8 | 273 | 49.7 | 255 | +413% |
| index: memory at rest, MB | 43.1 | 118 | 43.1 | 129 | +200% |
| edit until search is current, ms | 141 | 3,502 | 68.8 | 1,544 | +2145% |
| - edit: scan, ms | 68.7 | 2,897 | 39.0 | 917 | +2251% |
| question: lookup, ms | 0.926 | 0.744 | 0.924 | 0.947 | +27% |
| question: lookup that finds nothing, ms | 0.941 | 0.625 | 0.850 | 2.0 | +222% |
| question: edges, ms | 12.9 | 9.7 | 12.3 | 17.9 | +85% |
| question: neighbours, small file, ms | 6.5 | 4.5 | 5.4 | 4.8 | +8% |
| question: related types of 12 hits, ms | 169 | 1,719 | 4.5 | 5.6 | +26% |
| question: keyword search, ms | 0.041 | 0.141 | 0.037 | 0.119 | +220% |
| question: search by meaning, ms | 4.6 | 10.1 | 5.2 | 12.4 | +138% |
| holds: code items | 295 | 1,781 | 295 | 1,811 | +514% |
| holds: rows of all tables | 5,824 | 41,423 | 6,036 | 61,373 | +917% |
| saved file, MB | 3.6 | 46.7 | 3.7 | 30.7 | +737% |
| question: (part) all gaps, ms | - | - | - | 0.200 | - |
| step: parse, ms | 12.4 | 3,113 | 10.4 | 1,684 | +16039% |
| step: link, ms | 11.0 | 49.6 | 11.4 | 14.4 | +27% |
| step: store, ms | 27.3 | 158 | 19.9 | 343 | +1625% |

Tables that differ most: rows, kB in memory, bytes for each row

|  | start | nomon | wren | merged |
|---|---|---|---|---|
| `macro_call` | - | 8433, 9633, 1142 | - | 8566, 14168, 1654 |
| `outside_name` | - | - | - | 7098, 1474, 208 |
| `type_user` | - | - | - | 5314, 1017, 191 |
| `crate_ids` | - | 43, 856, 19900 | - | 48, 1000, 20838 |
| `type_use` | 513, 102, 199 | 4797, 1028, 214 | 513, 99, 193 | 4965, 1064, 214 |
| `named_type` | 398, 67, 168 | 4025, 648, 161 | 389, 66, 169 | 4208, 679, 161 |
| `method` | 44, 16, 360 | 1209, 542, 448 | 44, 18, 418 | 1239, 613, 495 |
| `type_relation` | 88, 17, 194 | 2421, 477, 197 | 81, 17, 210 | 2594, 511, 197 |

Items with a vector, start: 264, 223 distinct texts, largest group 29, in groups over 64: 0

Made text, nomon: 6693 calls, 7266069 bytes, 5675 distinct with 6744854 bytes (saves 7%), largest group 18; 2041 items, 801298 bytes, 1332 distinct with 656087 bytes (saves 18%), largest group 45; 628217 bytes belong to items, 6567348 to calls that made none; rows of texts in memory 8168308 bytes, with each text once 8406505

Items with a vector, nomon: 1750, 1000 distinct texts, largest group 45, in groups over 64: 0

Items with a vector, wren: 264, 223 distinct texts, largest group 29, in groups over 64: 0

Made text, merged: 6826 calls, 7324061 bytes, 5721 distinct with 6791811 bytes (saves 7%), largest group 31; 2111 items, 820612 bytes, 1378 distinct with 671640 bytes (saves 18%), largest group 45; 641887 bytes belong to items, 6610636 to calls that made none; rows of texts in memory 8245227 bytes, with each text once 8477857

Items with a vector, merged: 1750, 1000 distinct texts, largest group 45, in groups over 64: 0

### `ash`

|  | start | nomon | wren | merged | merged to the better |
|---|---|---|---|---|---|
| peak live memory in parse, MB | 156 | 136 | 136 | 148 | +9% |
| live memory after parse, MB | 46.1 | 53.0 | 52.6 | 83.8 | +59% |
| peak live memory in link, MB | 127 | 157 | 151 | 115 | -24% |
| live memory after link, MB | 46.9 | 50.2 | 47.3 | 101 | +114% |
| peak live memory in store, MB | 177 | 226 | 197 | 324 | +65% |
| live memory after store, MB | 95.6 | 92.9 | 99.8 | 131 | +41% |
| space: code items | 16,056 | 19,795 | 16,056 | 24,446 | +52% |
| space: rows | 402,264 | 361,582 | 465,965 | 515,118 | +42% |
| space: graph in memory, MB | 84.9 | 81.3 | 89.2 | 117 | +44% |
| space: keyword index, MB | 28.3 | 31.3 | 28.3 | 23.8 | -16% |
| space: graph in a file, MB | 68.8 | 76.8 | 82.1 | 113 | +48% |
| space: peak live memory, parse to store, MB | 177 | 226 | 197 | 324 | +65% |
| index without vectors, ms | 3,107 | 2,376 | 2,193 | 2,792 | +27% |
| - keyword index, ms | 10,076 | 11,917 | 943 | 994 | +5% |
| index: peak memory, MB | 415 | 495 | 462 | 618 | +34% |
| index: memory at rest, MB | 172 | 179 | 201 | 287 | +60% |
| edit until search is current, ms | 14,659 | 15,012 | 3,657 | 4,851 | +33% |
| - edit: scan, ms | 4,887 | 3,247 | 2,689 | 3,864 | +44% |
| question: lookup, ms | 1.4 | 0.810 | 1.4 | 1.2 | +47% |
| question: lookup that finds nothing, ms | 1.3 | 0.685 | 1.3 | 2.9 | +320% |
| question: edges, ms | 408 | 8.9 | 260 | 15.2 | +72% |
| question: neighbours, small file, ms | 250 | 4.9 | 105 | 5.3 | +9% |
| question: neighbours, large file, ms | 1,736 | 264 | 309 | 212 | -20% |
| question: related types of 12 hits, ms | 25,379 | 35,423 | 57.3 | 31.3 | -45% |
| question: keyword search, ms | 2.7 | 2.5 | 2.7 | 1.9 | -26% |
| holds: code items | 16,056 | 19,795 | 16,056 | 24,446 | +52% |
| holds: rows of all tables | 402,264 | 361,582 | 465,965 | 515,118 | +42% |
| saved file without vectors, MB | 68.8 | 76.8 | 82.1 | 113 | +48% |
| question: (part) all gaps, ms | - | - | - | 0.268 | - |
| step: parse, ms | - | 637 | - | 910 | +43% |
| step: link, ms | - | 329 | - | 152 | -54% |
| step: store, ms | - | 1,459 | - | 1,800 | +23% |

Tables that differ most: rows, kB in memory, bytes for each row

|  | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 136698, 22001, 161 | - | 108795, 17510, 161 | - |
| `type_user` | - | - | - | 56061, 10706, 191 |
| `type_use_by_root` | - | - | 47226, 9159, 194 | - |
| `type_use` | 47226, 9487, 201 | 58037, 12371, 213 | 47226, 9159, 194 | 83024, 17700, 213 |
| `crate_ids` | - | 51, 6852, 134345 | - | 58, 8264, 142484 |
| `type_relation_by_target` | - | - | 26542, 4452, 168 | - |
| `param` | 26, 4, 161 | 16227, 3117, 192 | 26, 5, 182 | 23144, 4416, 191 |
| `macro_call` | - | 238, 590, 2479 | - | 6750, 3930, 582 |

Made text, nomon: 238 calls, 523950 bytes, 238 distinct with 523950 bytes (saves 0%), largest group 1; 5646 items, 838755 bytes, 2034 distinct with 513792 bytes (saves 39%), largest group 752; 508479 bytes belong to items, 0 to calls that made none; rows of texts in memory 556282 bytes, with each text once 586492

Made text, merged: 6750 calls, 1268576 bytes, 6428 distinct with 1239094 bytes (saves 2%), largest group 117; 16809 items, 1908568 bytes, 8231 distinct with 1229457 bytes (saves 36%), largest group 1829; 1253105 bytes belong to items, 0 to calls that made none; rows of texts in memory 2174204 bytes, with each text once 2998778

### `ash, no vector index`

|  | start | nomon | wren | merged | merged to the better |
|---|---|---|---|---|---|
| index until search ready, ms | - | 155,003 | 4,876 | 7,431 | +52% |
| - collect items, ms | - | 136,924 | 529 | 1,349 | +155% |
| - vectors, ms | - | 1,843 | 1,167 | 2,139 | +83% |
| - keyword index, ms | - | 13,577 | 926 | 1,160 | +25% |
| index, CPU ms | - | 158,211 | 6,310 | 9,351 | +48% |
| index: peak memory, MB | - | 844 | 586 | 761 | +30% |
| index: memory at rest, MB | - | 337 | 290 | 379 | +30% |
| edit until search is current, ms | - | 18,670 | 4,005 | 5,040 | +26% |
| - edit: scan, ms | - | 3,839 | 2,711 | 3,725 | +37% |
| question: lookup, ms | - | 0.894 | 1.4 | 1.1 | +23% |
| question: lookup that finds nothing, ms | - | - | 1.3 | 2.8 | +121% |
| question: edges, ms | - | 9.9 | 250 | 15.1 | +52% |
| question: neighbours, small file, ms | - | 5.4 | 108 | 5.2 | -5% |
| question: neighbours, large file, ms | - | 288 | 307 | 205 | -29% |
| question: related types of 12 hits, ms | - | 41,008 | 57.3 | 29.0 | -49% |
| question: keyword search, ms | - | 2.9 | 2.4 | 1.8 | -25% |
| holds: code items | - | 19,795 | 16,056 | 24,446 | +52% |
| holds: rows of all tables | - | 381,257 | 481,901 | 534,793 | +40% |
| saved file, MB | - | 118 | 116 | 155 | +34% |
| question: search by meaning, ms | - | - | - | 97.3 | - |
| question: (part) all gaps, ms | - | - | - | 0.269 | - |

### `ploke`

|  | start | nomon | wren | merged | merged to the better |
|---|---|---|---|---|---|
| space: code items | 25,700 | 29,810 | 25,700 | 45,704 | +78% |
| space: rows | 733,637 | 608,053 | 835,354 | 1,148,279 | +89% |
| space: graph in memory, MB | 168 | 141 | 155 | 281 | +100% |
| space: keyword index, MB | 80.1 | 92.7 | 80.1 | 57.3 | -28% |
| space: graph in a file, MB | 139 | 148 | 160 | 272 | +84% |
| space: peak live memory, parse to store, MB | 349 | 268 | 276 | 506 | +88% |
| index without vectors, ms | 49,585 | 5,078 | 9,003 | 8,319 | +64% |
| - keyword index, ms | 5,154 | 4,936 | 2,540 | 1,896 | -25% |
| index: peak memory, MB | 721 | 456 | 451 | 769 | +71% |
| index: memory at rest, MB | 275 | 244 | 243 | 467 | +92% |
| edit until search is current, ms | 8,107 | 5,219 | 2,893 | 1,987 | -31% |
| - edit: scan, ms | 2,822 | 16.0 | 304 | 87.5 | +446% |
| edit in the largest crate until search is current, ms | 10,510 | 8,063 | 6,008 | 5,895 | -2% |
| - edit in the largest crate: scan, ms | 5,156 | 2,940 | 3,417 | 4,029 | +37% |
| question: lookup, ms | 3.6 | 1.6 | 4.0 | 1.9 | +19% |
| question: lookup that finds nothing, ms | 3.3 | 1.3 | 3.7 | 9.6 | +616% |
| question: edges, ms | 614 | 12.6 | 592 | 40.6 | +222% |
| question: neighbours, small file, ms | 298 | 5.4 | 272 | 5.4 | +0% |
| question: neighbours, large file, ms | 325 | 30.7 | 277 | 27.8 | -10% |
| question: related types of 12 hits, ms | 27,617 | 39,910 | 21.6 | 15.3 | -29% |
| question: keyword search, ms | 3.2 | 3.7 | 4.1 | 1.5 | -60% |
| holds: code items | 25,700 | 29,810 | 25,700 | 45,704 | +78% |
| holds: rows of all tables | 733,637 | 608,053 | 835,354 | 1,148,279 | +89% |
| saved file without vectors, MB | 139 | 148 | 160 | 272 | +84% |
| question: (part) all gaps, ms | - | - | - | 37.2 | - |

Tables that differ most: rows, kB in memory, bytes for each row

|  | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 235551, 37913, 161 | - | 210266, 33841, 161 | - |
| `type_use` | 63772, 12900, 202 | 73808, 15827, 214 | 63805, 12461, 195 | 165333, 35546, 215 |
| `type_user` | - | - | - | 112179, 21545, 192 |
| `crate_ids` | - | 983, 11543, 11743 | - | 1230, 19264, 15662 |
| `macro_call` | - | 1004, 3735, 3720 | - | 20399, 16012, 785 |
| `type_use_by_root` | - | - | 63805, 12461, 195 | - |
| `syntax_edge` | 118891, 23592, 198 | 126272, 25098, 199 | 118896, 23593, 198 | 163053, 32593, 200 |
| `item_of_call` | - | 5130, 992, 193 | - | 39570, 7557, 191 |

Made text, nomon: 939 calls, 3457705 bytes, 934 distinct with 3457035 bytes (saves 0%), largest group 6; 5109 items, 4040820 bytes, 3251 distinct with 3704198 bytes (saves 8%), largest group 76; 3094188 bytes belong to items, 297468 to calls that made none; rows of texts in memory 3584660 bytes, with each text once 3707322

Made text, merged: 19319 calls, 6915557 bytes, 17732 distinct with 6726393 bytes (saves 3%), largest group 15; 39549 items, 8893799 bytes, 21119 distinct with 7021013 bytes (saves 21%), largest group 3901; 6068841 bytes belong to items, 778297 to calls that made none; rows of texts in memory 9503979 bytes, with each text once 11681775

### `ploke, no vector index`

|  | start | nomon | wren | merged | merged to the better |
|---|---|---|---|---|---|
| index until search ready, ms | - | 262,597 | 13,876 | 19,345 | +39% |
| - collect items, ms | - | 248,674 | 826 | 5,482 | +564% |
| - vectors, ms | - | 2,879 | 2,146 | 3,466 | +62% |
| - keyword index, ms | - | 5,232 | 2,398 | 2,177 | -9% |
| index, CPU ms | - | 271,267 | 18,149 | 27,959 | +54% |
| index: peak memory, MB | - | 1,021 | 705 | 968 | +37% |
| index: memory at rest, MB | - | 461 | 395 | 604 | +53% |
| edit until search is current, ms | - | 5,647 | 3,404 | 2,661 | -22% |
| - edit: scan, ms | - | 20.7 | 273 | 79.1 | +282% |
| edit in the largest crate until search is current, ms | - | 10,397 | 6,194 | 6,451 | +4% |
| - edit in the largest crate: scan, ms | - | 2,740 | 2,994 | 3,866 | +41% |
| question: lookup, ms | - | 1.5 | 3.5 | 1.7 | +11% |
| question: lookup that finds nothing, ms | - | - | 3.3 | 9.1 | +174% |
| question: edges, ms | - | 11.4 | 577 | 38.7 | +241% |
| question: neighbours, small file, ms | - | 5.4 | 241 | 5.0 | -6% |
| question: neighbours, large file, ms | - | 27.6 | 255 | 26.1 | -5% |
| question: related types of 12 hits, ms | - | 40,956 | 19.1 | 13.8 | -28% |
| question: keyword search, ms | - | 3.3 | 3.5 | 1.4 | -59% |
| holds: code items | - | 29,810 | 25,700 | 45,704 | +78% |
| holds: rows of all tables | - | 636,836 | 860,027 | 1,178,044 | +85% |
| saved file, MB | - | 208 | 212 | 335 | +60% |
| question: search by meaning, ms | - | - | - | 112 | - |
| question: (part) all gaps, ms | - | - | - | 34.8 | - |
