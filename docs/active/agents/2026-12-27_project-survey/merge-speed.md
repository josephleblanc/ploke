# Time and memory: start, nomon, wren, merged

Lane `speed` of [MERGE.md](MERGE.md). The tables below the text are made by [`tools/speed`](tools/speed/table.pl); do not edit them here,
edit `tools/speed/text.md` and run step 4.

**State:** start `69c448be0`, nomon `796c51eca` and wren `789265879` are filled. The first run of merged is not in yet.


## Run it again for a new commit of merged

From the root of this worktree. Steps 2 and 3 go to the build machine. On a new machine the build takes about 8 minutes (measured for the first
version built), later about 2.5.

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

- 1 to 6 runs for each time; other agents used the same host, and single runs differed by up to 2 times (`tokio`, first round, left out and measured again). Differences below about 15% say nothing.
- `ash` with vectors was measured once in the morning's comparison: start 978 s, nomon at `eb1cc37e7` 532 s, at `233496a5d` 763 s, wren 446 s. Not repeated for `796c51eca`.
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

## Main lines

**index until search ready, ms**

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| `semver` | 253 | 257 | 181 | - | - | - |
| `petgraph` | 23,649 | 26,263 | 17,101 | - | - | - |
| `syn` | 13,015 | 31,170 | 9,001 | - | - | - |
| `tokio` | 13,010 | 22,510 | 10,104 | - | - | - |
| `serde` | 119 | 3,477 | 81.9 | - | - | - |
| `anstream` | 360 | 994 | 245 | - | - | - |
| `toml_edit` | 4,489 | 4,109 | 2,883 | - | - | - |
| `objc2-quartz-core` | 633 | 16,510 | 439 | - | - | - |
| `ash` without vectors | 2,928 | 2,399 | 2,469 | - | - | - |
| `ploke` without vectors | 56,300 | 5,986 | 10,087 | - | - | - |

**edit until search is current, ms**

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| `semver` | 105 | 79.5 | 65.4 | - | - | - |
| `petgraph` | 2,700 | 4,258 | 1,697 | - | - | - |
| `syn` | 1,206 | 1,544 | 742 | - | - | - |
| `tokio` | 1,791 | 1,455 | 1,066 | - | - | - |
| `serde` | unseen | 4,967 | unseen | - | - | - |
| `anstream` | 173 | 643 | 102 | - | - | - |
| `toml_edit` | 619 | 942 | 303 | - | - | - |
| `objc2-quartz-core` | 160 | 4,126 | 86.0 | - | - | - |
| `ash` | 15,953 | 15,996 | 4,025 | - | - | - |
| `ploke` | 9,137 | 5,628 | 3,353 | - | - | - |

**index: peak memory, MB**

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| `semver` | 44.8 | 47.7 | 44.9 | - | - | - |
| `petgraph` | 168 | 198 | 171 | - | - | - |
| `syn` | 171 | 251 | 166 | - | - | - |
| `tokio` | 155 | 210 | 148 | - | - | - |
| `serde` | 62.0 | 113 | 61.7 | - | - | - |
| `anstream` | 45.7 | 99.8 | 46.1 | - | - | - |
| `toml_edit` | 77.2 | 109 | 76.1 | - | - | - |
| `objc2-quartz-core` | 49.9 | 275 | 49.0 | - | - | - |
| `ash` | 413 | 492 | 459 | - | - | - |
| `ploke` | 694 | 445 | 454 | - | - | - |

**index: memory at rest, MB**

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| `semver` | 40.1 | 42.4 | 40.2 | - | - | - |
| `petgraph` | 125 | 139 | 129 | - | - | - |
| `syn` | 105 | 150 | 96.3 | - | - | - |
| `tokio` | 121 | 132 | 89.1 | - | - | - |
| `serde` | 44.5 | 68.3 | 39.8 | - | - | - |
| `anstream` | 40.8 | 52.8 | 41.4 | - | - | - |
| `toml_edit` | 63.3 | 67.5 | 62.9 | - | - | - |
| `objc2-quartz-core` | 43.0 | 117 | 42.6 | - | - | - |
| `ash` | 170 | 177 | 198 | - | - | - |
| `ploke` | 270 | 227 | 243 | - | - | - |

**space: graph in memory, MB**

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| `semver` | 1.0 | 0.743 | 0.955 | - | - | - |
| `petgraph` | 18.0 | 16.5 | 19.3 | - | - | - |
| `syn` | 15.0 | 17.0 | 11.0 | - | - | - |
| `tokio` | 20.3 | 8.1 | 6.3 | - | - | - |
| `serde` | 3.7 | 5.4 | 0.108 | - | - | - |
| `anstream` | 1.2 | 0.928 | 1.2 | - | - | - |
| `toml_edit` | 5.8 | 4.1 | 5.4 | - | - | - |
| `objc2-quartz-core` | 1.6 | 17.0 | 1.3 | - | - | - |
| `ash` | 84.9 | 81.3 | 89.2 | - | - | - |
| `ploke` | 168 | 141 | 155 | - | - | - |

**space: graph in a file, MB**

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| `semver` | 0.762 | 0.696 | 0.868 | - | - | - |
| `petgraph` | 14.3 | 15.6 | 17.8 | - | - | - |
| `syn` | 10.4 | 16.3 | 10.1 | - | - | - |
| `tokio` | 11.9 | 8.0 | 6.0 | - | - | - |
| `serde` | 2.4 | 5.0 | 0.082 | - | - | - |
| `anstream` | 0.913 | 0.868 | 1.1 | - | - | - |
| `toml_edit` | 4.6 | 3.9 | 5.0 | - | - | - |
| `objc2-quartz-core` | 1.1 | 17.3 | 1.2 | - | - | - |
| `ash` | 68.8 | 76.8 | 82.1 | - | - | - |
| `ploke` | 139 | 148 | 160 | - | - | - |

**space: code items**

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| `semver` | 182 | 182 | 182 | - | - | - |
| `petgraph` | 2,451 | 2,888 | 2,451 | - | - | - |
| `syn` | 1,734 | 3,076 | 1,734 | - | - | - |
| `tokio` | 2,019 | 2,944 | 2,019 | - | - | - |
| `serde` | 6.0 | 795 | 6.0 | - | - | - |
| `anstream` | 204 | 213 | 204 | - | - | - |
| `toml_edit` | 921 | 933 | 921 | - | - | - |
| `objc2-quartz-core` | 295 | 1,781 | 295 | - | - | - |
| `ash` | 16,056 | 19,795 | 16,056 | - | - | - |
| `ploke` | 25,700 | 29,810 | 25,700 | - | - | - |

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

## All lines

### `semver`

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| index until search ready, ms | 253 | 257 | 181 | - | - | - |
| - collect items, ms | 63.3 | 75.8 | 14.3 | - | - | - |
| - vectors, ms | 123 | 128 | 123 | - | - | - |
| - keyword index, ms | 31.5 | 25.5 | 13.6 | - | - | - |
| index, CPU ms | 314 | 312 | 206 | - | - | - |
| index: peak memory, MB | 44.8 | 47.7 | 44.9 | - | - | - |
| index: memory at rest, MB | 40.1 | 42.4 | 40.2 | - | - | - |
| edit until search is current, ms | 105 | 79.5 | 65.4 | - | - | - |
| - edit: scan, ms | 51.9 | 29.7 | 29.9 | - | - | - |
| question: lookup, ms | 0.882 | 0.779 | 0.873 | - | - | - |
| question: edges, ms | 9.8 | 9.1 | 8.7 | - | - | - |
| question: neighbours, small file, ms | 5.6 | 5.1 | 4.3 | - | - | - |
| question: neighbours, large file, ms | 10.2 | 9.2 | 8.1 | - | - | - |
| question: related types of 12 hits, ms | 204 | 216 | 7.8 | - | - | - |
| question: keyword search, ms | 0.056 | 0.054 | 0.049 | - | - | - |
| saved file, MB | 2.0 | 2.0 | 2.1 | - | - | - |
| step: parse, ms | 9.3 | 9.4 | 9.1 | - | - | - |
| step: link, ms | 3.2 | 2.9 | 3.3 | - | - | - |
| step: store, ms | 20.3 | 12.1 | 13.8 | - | - | - |
| space: code items | 182 | 182 | 182 | - | - | - |
| space: rows | 3,846 | 2,718 | 4,266 | - | - | - |
| space: graph in memory, MB | 1.0 | 0.743 | 0.955 | - | - | - |
| space: keyword index, MB | 0.483 | 0.489 | 0.487 | - | - | - |
| space: graph in a file, MB | 0.762 | 0.696 | 0.868 | - | - | - |
| space: peak live memory, parse to store, MB | 2.2 | 2.6 | 2.5 | - | - | - |
| space: all with vectors in memory, MB | 2.5 | 2.3 | 2.5 | - | - | - |
| space: all with vectors in a file, MB | 2.0 | 2.0 | 2.1 | - | - | - |
| space: items with a vector | 168 | 168 | 168 | - | - | - |
| peak live memory in parse, MB | 2.4 | 2.2 | 2.6 | - | - | - |
| live memory after parse, MB | 0.747 | 0.660 | 0.755 | - | - | - |
| peak live memory in link, MB | 1.6 | 1.6 | 1.7 | - | - | - |
| live memory after link, MB | 0.723 | 0.616 | 0.638 | - | - | - |
| peak live memory in store, MB | 2.2 | 2.3 | 2.4 | - | - | - |
| live memory after store, MB | 1.4 | 1.1 | 1.3 | - | - | - |
| after 0 edits: memory at rest, MB | 39.9 | 42.2 | 40.4 | - | - | - |
| after 0 edits: saved file, MB | 2.0 | 2.0 | 2.1 | - | - | - |
| after 20 edits: memory at rest, MB | 52.2 | 50.2 | 45.2 | - | - | - |
| after 20 edits: the edit until search is current, ms | 131 | 89.3 | 65.5 | - | - | - |
| after 20 edits: saved file, MB | 5.0 | 4.9 | 2.9 | - | - | - |
| after 200 edits: memory at rest, MB | 144 | 114 | 54.5 | - | - | - |
| after 200 edits: the edit until search is current, ms | 1,018 | 427 | 66.5 | - | - | - |
| after 200 edits: saved file, MB | 66.5 | 68.6 | 10.2 | - | - | - |

Tables that differ most: rows, kB in memory, bytes for each row

| | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 1301, 210, 161 | - | 1061, 172, 162 | - |
| `type_use_by_root` | - | - | 360, 70, 195 | - |
| `crate_ids` | - | 39, 58, 1476 | - | - |
| `type_contains_by_child` | - | - | 197, 34, 173 | - |
| `type_relation_by_target` | - | - | 178, 31, 173 | - |
| `param` | 63, 12, 194 | 139, 27, 193 | 63, 12, 194 | - |
| `type_argument` | - | 50, 10, 194 | - | - |
| `type_impl` | - | 44, 8, 178 | - | - |

Items with a vector, start: 168, 156 distinct texts, largest group 5, in groups over 64: 0

Made text, nomon: 0 calls, 0 bytes, 0 distinct with 0 bytes (saves 0%), largest group 0; 0 items, 0 bytes, 0 distinct with 0 bytes (saves 0%), largest group 0;  bytes belong to items,  to calls that made none; rows of texts in memory 0 bytes, with each text once 0

Items with a vector, nomon: 168, 156 distinct texts, largest group 5, in groups over 64: 0

Items with a vector, wren: 168, 156 distinct texts, largest group 5, in groups over 64: 0

### `petgraph`

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| index until search ready, ms | 23,649 | 26,263 | 17,101 | - | - | - |
| - collect items, ms | 7,002 | 3,381 | 171 | - | - | - |
| - vectors, ms | 15,797 | 21,965 | 16,221 | - | - | - |
| - keyword index, ms | 411 | 425 | 214 | - | - | - |
| index, CPU ms | 24,770 | 26,927 | 17,507 | - | - | - |
| index: peak memory, MB | 168 | 198 | 171 | - | - | - |
| index: memory at rest, MB | 125 | 139 | 129 | - | - | - |
| edit until search is current, ms | 2,700 | 4,258 | 1,697 | - | - | - |
| - edit: scan, ms | 828 | 627 | 590 | - | - | - |
| question: lookup, ms | 2.3 | 1.8 | 2.4 | - | - | - |
| question: edges, ms | 84.6 | 39.4 | 47.4 | - | - | - |
| question: neighbours, small file, ms | 29.5 | 4.9 | 18.7 | - | - | - |
| question: neighbours, large file, ms | 201 | 48.3 | 63.7 | - | - | - |
| question: related types of 12 hits, ms | 4,887 | 6,182 | 33.5 | - | - | - |
| question: keyword search, ms | 0.872 | 0.976 | 0.833 | - | - | - |
| saved file, MB | 54.9 | 66.3 | 58.5 | - | - | - |
| step: parse, ms | 102 | 137 | 92.9 | - | - | - |
| step: link, ms | 80.1 | 77.7 | 89.3 | - | - | - |
| step: store, ms | 227 | 241 | 271 | - | - | - |
| space: code items | 2,451 | 2,888 | 2,451 | - | - | - |
| space: rows | 82,469 | 70,367 | 99,909 | - | - | - |
| space: graph in memory, MB | 18.0 | 16.5 | 19.3 | - | - | - |
| space: keyword index, MB | 5.8 | 6.2 | 5.8 | - | - | - |
| space: graph in a file, MB | 14.3 | 15.6 | 17.8 | - | - | - |
| space: peak live memory, parse to store, MB | 37.0 | 45.7 | 42.2 | - | - | - |
| space: all with vectors in memory, MB | 48.8 | 48.1 | 39.9 | - | - | - |
| space: all with vectors in a file, MB | 55.0 | 66.4 | 58.5 | - | - | - |
| space: items with a vector | 2,338 | 2,775 | 2,338 | - | - | - |
| peak live memory in parse, MB | 19.0 | 19.9 | 18.4 | - | - | - |
| live memory after parse, MB | 11.7 | 13.7 | 13.5 | - | - | - |
| peak live memory in link, MB | 25.9 | 32.5 | 31.3 | - | - | - |
| live memory after link, MB | 11.0 | 11.5 | 10.7 | - | - | - |
| peak live memory in store, MB | 37.2 | 45.9 | 42.4 | - | - | - |
| live memory after store, MB | 21.0 | 19.8 | 22.3 | - | - | - |

Tables that differ most: rows, kB in memory, bytes for each row

| | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 27603, 4441, 161 | - | 24811, 3993, 161 | - |
| `type_use_by_root` | - | - | 9317, 1855, 199 | - |
| `crate_ids` | - | 51, 1398, 27416 | - | - |
| `type_relation_by_target` | - | - | 5669, 950, 168 | - |
| `type_contains_by_child` | - | - | 5282, 910, 172 | - |
| `type_argument` | - | 4098, 755, 184 | - | - |
| `macro_call` | - | 990, 631, 637 | - | - |
| `type_use` | 9206, 1897, 206 | 10586, 2339, 221 | 9317, 1855, 199 | - |

Items with a vector, start: 2338, 2052 distinct texts, largest group 15, in groups over 64: 0

Made text, nomon: 925 calls, 367495 bytes, 925 distinct with 367495 bytes (saves 0%), largest group 1; 539 items, 96192 bytes, 403 distinct with 85290 bytes (saves 11%), largest group 12; 65325 bytes belong to items, 289464 to calls that made none; rows of texts in memory 492490 bytes, with each text once 614898

Items with a vector, nomon: 2775, 2349 distinct texts, largest group 15, in groups over 64: 0

Items with a vector, wren: 2338, 2052 distinct texts, largest group 15, in groups over 64: 0

### `syn`

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| index until search ready, ms | 13,015 | 31,170 | 9,001 | - | - | - |
| - collect items, ms | 4,158 | 3,978 | 120 | - | - | - |
| - vectors, ms | 8,082 | 25,766 | 8,245 | - | - | - |
| - keyword index, ms | 310 | 600 | 158 | - | - | - |
| index, CPU ms | 13,940 | 32,052 | 9,446 | - | - | - |
| index: peak memory, MB | 171 | 251 | 166 | - | - | - |
| index: memory at rest, MB | 105 | 150 | 96.3 | - | - | - |
| edit until search is current, ms | 1,206 | 1,544 | 742 | - | - | - |
| - edit: scan, ms | 813 | 921 | 522 | - | - | - |
| question: lookup, ms | 1.1 | 0.760 | 1.0 | - | - | - |
| question: edges, ms | 43.7 | 8.6 | 35.4 | - | - | - |
| question: neighbours, small file, ms | 24.8 | 4.6 | 16.0 | - | - | - |
| question: neighbours, large file, ms | 133 | 18.5 | 30.7 | - | - | - |
| question: related types of 12 hits, ms | 1,720 | 4,653 | 15.6 | - | - | - |
| question: keyword search, ms | 0.578 | 0.769 | 0.604 | - | - | - |
| saved file, MB | 35.5 | 72.5 | 35.3 | - | - | - |
| step: parse, ms | 183 | 401 | 180 | - | - | - |
| step: link, ms | 91.2 | 109 | 96.8 | - | - | - |
| step: store, ms | 191 | 262 | 182 | - | - | - |
| space: code items | 1,734 | 3,076 | 1,734 | - | - | - |
| space: rows | 59,823 | 67,175 | 54,208 | - | - | - |
| space: graph in memory, MB | 15.0 | 17.0 | 11.0 | - | - | - |
| space: keyword index, MB | 4.4 | 6.4 | 4.4 | - | - | - |
| space: graph in a file, MB | 10.4 | 16.3 | 10.1 | - | - | - |
| space: peak live memory, parse to store, MB | 35.0 | 52.6 | 30.9 | - | - | - |
| space: all with vectors in memory, MB | 28.2 | 52.1 | 28.7 | - | - | - |
| space: all with vectors in a file, MB | 35.5 | 72.4 | 35.3 | - | - | - |
| space: items with a vector | 1,653 | 2,995 | 1,653 | - | - | - |
| peak live memory in parse, MB | 32.0 | 37.8 | 36.5 | - | - | - |
| live memory after parse, MB | 14.0 | 19.1 | 14.6 | - | - | - |
| peak live memory in link, MB | 28.1 | 43.0 | 30.6 | - | - | - |
| live memory after link, MB | 16.2 | 20.7 | 13.8 | - | - | - |
| peak live memory in store, MB | 35.2 | 52.8 | 31.1 | - | - | - |
| live memory after store, MB | 22.5 | 25.8 | 18.4 | - | - | - |

Tables that differ most: rows, kB in memory, bytes for each row

| | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 22136, 3561, 161 | - | 13852, 2229, 161 | - |
| `macro_call` | - | 2057, 1818, 884 | - | - |
| `crate_ids` | - | 54, 1370, 25374 | - | - |
| `type_use` | 4902, 990, 202 | 9969, 2133, 214 | 4918, 959, 195 | - |
| `type_use_by_root` | - | - | 4918, 959, 195 | - |
| `type_relation` | 2076, 411, 198 | 6125, 1206, 197 | 2083, 412, 198 | - |
| `syntax_edge` | 6240, 1248, 200 | 9767, 1960, 201 | 6252, 1250, 200 | - |
| `param` | 255, 48, 188 | 2965, 559, 189 | 255, 48, 190 | - |

Items with a vector, start: 1653, 1531 distinct texts, largest group 22, in groups over 64: 0

Made text, nomon: 1782 calls, 1270027 bytes, 1782 distinct with 1270027 bytes (saves 0%), largest group 1; 2331 items, 614524 bytes, 2120 distinct with 597417 bytes (saves 3%), largest group 103; 404576 bytes belong to items, 726037 to calls that made none; rows of texts in memory 1509569 bytes, with each text once 1744881

Items with a vector, nomon: 2995, 2662 distinct texts, largest group 103, in groups over 64: 103

Items with a vector, wren: 1653, 1531 distinct texts, largest group 22, in groups over 64: 0

### `tokio`

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| step: parse, ms | 281 | 305 | 298 | - | - | - |
| step: link, ms | 292 | 239 | 298 | - | - | - |
| step: store, ms | 212 | 136 | 102 | - | - | - |
| space: code items | 2,019 | 2,944 | 2,019 | - | - | - |
| space: rows | 71,809 | 29,904 | 28,447 | - | - | - |
| space: graph in memory, MB | 20.3 | 8.1 | 6.3 | - | - | - |
| space: keyword index, MB | 4.9 | 7.3 | 4.9 | - | - | - |
| space: graph in a file, MB | 11.9 | 8.0 | 6.0 | - | - | - |
| space: peak live memory, parse to store, MB | 63.2 | 65.9 | 66.3 | - | - | - |
| space: all with vectors in memory, MB | 37.4 | 47.6 | 30.9 | - | - | - |
| space: all with vectors in a file, MB | 40.7 | 55.8 | 34.7 | - | - | - |
| space: items with a vector | 1,811 | 2,719 | 1,811 | - | - | - |
| peak live memory in parse, MB | 39.8 | 40.0 | 40.0 | - | - | - |
| live memory after parse, MB | 39.2 | 38.6 | 39.4 | - | - | - |
| peak live memory in link, MB | 63.2 | 65.9 | 66.3 | - | - | - |
| live memory after link, MB | 17.1 | 14.1 | 11.4 | - | - | - |
| peak live memory in store, MB | 37.3 | 26.1 | 19.0 | - | - | - |
| live memory after store, MB | 22.8 | 11.5 | 8.8 | - | - | - |
| index until search ready, ms | 13,010 | 22,510 | 10,104 | - | - | - |
| - collect items, ms | 2,038 | 1,766 | 116 | - | - | - |
| - vectors, ms | 9,900 | 19,715 | 9,222 | - | - | - |
| - keyword index, ms | 321 | 435 | 148 | - | - | - |
| index, CPU ms | 14,300 | 23,396 | 10,880 | - | - | - |
| index: peak memory, MB | 155 | 210 | 148 | - | - | - |
| index: memory at rest, MB | 121 | 132 | 89.1 | - | - | - |
| edit until search is current, ms | 1,791 | 1,455 | 1,066 | - | - | - |
| - edit: scan, ms | 1,145 | 653 | 664 | - | - | - |
| question: lookup, ms | 1.3 | 0.892 | 1.3 | - | - | - |
| question: edges, ms | 29.1 | 8.7 | 26.1 | - | - | - |
| question: neighbours, small file, ms | 14.7 | 4.6 | 12.0 | - | - | - |
| question: neighbours, large file, ms | 38.4 | 7.3 | 14.8 | - | - | - |
| question: related types of 12 hits, ms | 2,062 | 887 | 7.1 | - | - | - |
| question: keyword search, ms | 0.676 | 1.2 | 0.724 | - | - | - |
| saved file, MB | 40.7 | 55.8 | 34.7 | - | - | - |

Tables that differ most: rows, kB in memory, bytes for each row

| | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 27036, 4350, 161 | - | 7240, 1166, 161 | - |
| `syntax_edge` | 4928, 978, 198 | 8946, 1774, 198 | 4900, 973, 199 | - |
| `macro_call` | - | 640, 545, 852 | - | - |
| `crate_ids` | - | 54, 497, 9202 | - | - |
| `type_use_by_root` | - | - | 1563, 306, 196 | - |
| `attribute` | 1509, 277, 183 | 2907, 543, 187 | 1514, 279, 184 | - |
| `type_contains_by_child` | - | - | 1436, 247, 172 | - |
| `const` | 14, 5, 330 | 482, 242, 503 | 14, 5, 330 | - |

Items with a vector, start: 1811, 1695 distinct texts, largest group 10, in groups over 64: 0

Made text, nomon: 533 calls, 346510 bytes, 529 distinct with 344835 bytes (saves 0%), largest group 2; 826 items, 471908 bytes, 626 distinct with 381692 bytes (saves 19%), largest group 5; 335303 bytes belong to items, 10979 to calls that made none; rows of texts in memory 417892 bytes, with each text once 486674

Items with a vector, nomon: 2719, 2448 distinct texts, largest group 10, in groups over 64: 0

Items with a vector, wren: 1811, 1695 distinct texts, largest group 10, in groups over 64: 0

### `serde`

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| index until search ready, ms | 119 | 3,477 | 81.9 | - | - | - |
| - collect items, ms | 4.5 | 642 | 4.0 | - | - | - |
| - vectors, ms | 0.966 | 2,332 | 1.0 | - | - | - |
| - keyword index, ms | 7.3 | 110 | 2.8 | - | - | - |
| index, CPU ms | 218 | 3,751 | 166 | - | - | - |
| index: peak memory, MB | 62.0 | 113 | 61.7 | - | - | - |
| index: memory at rest, MB | 44.5 | 68.3 | 39.8 | - | - | - |
| edit until search is current, ms | unseen | 4,967 | unseen | - | - | - |
| question: lookup, ms | 0.555 | 3.0 | 0.582 | - | - | - |
| question: edges, ms | 0.545 | 20.5 | 0.579 | - | - | - |
| question: related types of 12 hits, ms | 25.0 | 1,644 | 3.1 | - | - | - |
| question: keyword search, ms | 0.009 | 0.210 | 0.017 | - | - | - |
| saved file, MB | 2.4 | 14.4 | 0.098 | - | - | - |
| - edit: scan, ms | - | 442 | - | - | - | - |
| question: neighbours, small file, ms | - | 11.9 | - | - | - | - |
| question: neighbours, large file, ms | - | 12.0 | - | - | - | - |
| space: code items | 6.0 | 795 | 6.0 | - | - | - |
| space: rows | 16,223 | 24,115 | 33.0 | - | - | - |
| space: graph in memory, MB | 3.7 | 5.4 | 0.108 | - | - | - |
| space: keyword index, MB | 0.042 | 1.5 | 0.041 | - | - | - |
| space: graph in a file, MB | 2.4 | 5.0 | 0.082 | - | - | - |
| space: peak live memory, parse to store, MB | 16.6 | 34.1 | 17.1 | - | - | - |
| space: all with vectors in memory, MB | 3.8 | 13.4 | 0.220 | - | - | - |
| space: all with vectors in a file, MB | 2.4 | 14.4 | 0.098 | - | - | - |
| space: items with a vector | 4.0 | 790 | 4.0 | - | - | - |
| peak live memory in parse, MB | 16.2 | 34.1 | 16.8 | - | - | - |
| live memory after parse, MB | 5.1 | 7.3 | 6.6 | - | - | - |
| peak live memory in link, MB | 8.2 | 15.4 | 11.2 | - | - | - |
| live memory after link, MB | 2.9 | 3.9 | 2.6 | - | - | - |
| peak live memory in store, MB | 6.9 | 14.8 | 2.9 | - | - | - |
| live memory after store, MB | 3.8 | 6.0 | 0.279 | - | - | - |

Tables that differ most: rows, kB in memory, bytes for each row

| | start | nomon | wren | merged |
|---|---|---|---|---|
| `type_use` | - | 4090, 902, 220 | - | - |
| `named_type` | 5139, 845, 164 | 3565, 564, 158 | - | - |
| `crate_ids` | - | 43, 500, 11622 | - | - |
| `type_contains` | 2657, 484, 182 | 2236, 435, 194 | - | - |
| `type_argument` | - | 2186, 405, 185 | - | - |
| `type_relation` | - | 1508, 302, 200 | - | - |
| `syntax_edge` | 5, 1, 119 | 1419, 291, 205 | 5, 1, 228 | - |
| `param` | - | 1330, 251, 189 | - | - |

Items with a vector, start: 4, 4 distinct texts, largest group 1, in groups over 64: 0

Made text, nomon: 474 calls, 95215 bytes, 64 distinct with 19566 bytes (saves 79%), largest group 8; 286 items, 66465 bytes, 83 distinct with 14109 bytes (saves 79%), largest group 8; 66164 bytes belong to items, 28400 to calls that made none; rows of texts in memory 158095 bytes, with each text once 92650

Items with a vector, nomon: 790, 497 distinct texts, largest group 33, in groups over 64: 0

Items with a vector, wren: 4, 4 distinct texts, largest group 1, in groups over 64: 0

### `anstream`

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| index until search ready, ms | 360 | 994 | 245 | - | - | - |
| - collect items, ms | 81.5 | 124 | 17.0 | - | - | - |
| - vectors, ms | 202 | 206 | 178 | - | - | - |
| - keyword index, ms | 35.3 | 29.9 | 14.2 | - | - | - |
| index, CPU ms | 430 | 1,751 | 270 | - | - | - |
| index: peak memory, MB | 45.7 | 99.8 | 46.1 | - | - | - |
| index: memory at rest, MB | 40.8 | 52.8 | 41.4 | - | - | - |
| edit until search is current, ms | 173 | 643 | 102 | - | - | - |
| - edit: scan, ms | 68.9 | 542 | 38.3 | - | - | - |
| question: lookup, ms | 1.0 | 0.820 | 1.0 | - | - | - |
| question: edges, ms | 10.7 | 9.3 | 9.4 | - | - | - |
| question: neighbours, small file, ms | 5.8 | 5.1 | 4.6 | - | - | - |
| question: neighbours, large file, ms | 11.2 | 9.1 | 8.8 | - | - | - |
| question: related types of 12 hits, ms | 314 | 307 | 8.9 | - | - | - |
| question: keyword search, ms | 0.040 | 0.043 | 0.043 | - | - | - |
| saved file, MB | 2.4 | 2.4 | 2.5 | - | - | - |
| space: code items | 204 | 213 | 204 | - | - | - |
| space: rows | 5,100 | 3,601 | 5,788 | - | - | - |
| space: graph in memory, MB | 1.2 | 0.928 | 1.2 | - | - | - |
| space: keyword index, MB | 0.455 | 0.485 | 0.449 | - | - | - |
| space: graph in a file, MB | 0.913 | 0.868 | 1.1 | - | - | - |
| space: peak live memory, parse to store, MB | 2.5 | 42.0 | 2.6 | - | - | - |
| space: all with vectors in memory, MB | 2.8 | 2.6 | 2.8 | - | - | - |
| space: all with vectors in a file, MB | 2.4 | 2.4 | 2.5 | - | - | - |
| space: items with a vector | 192 | 201 | 192 | - | - | - |
| peak live memory in parse, MB | 2.5 | 38.2 | 2.5 | - | - | - |
| live memory after parse, MB | 0.837 | 0.868 | 0.978 | - | - | - |
| peak live memory in link, MB | 2.0 | 2.1 | 2.4 | - | - | - |
| live memory after link, MB | 0.731 | 0.685 | 0.743 | - | - | - |
| peak live memory in store, MB | 2.5 | 2.6 | 2.7 | - | - | - |
| live memory after store, MB | 1.5 | 1.2 | 1.5 | - | - | - |
| step: parse, ms | 7.4 | 481 | 8.1 | - | - | - |
| step: link, ms | 3.2 | 3.3 | 3.8 | - | - | - |
| step: store, ms | 20.6 | 15.5 | 18.7 | - | - | - |

Tables that differ most: rows, kB in memory, bytes for each row

| | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 1839, 295, 161 | - | 1491, 240, 161 | - |
| `type_use_by_root` | - | - | 549, 107, 195 | - |
| `crate_ids` | - | 46, 82, 1787 | - | - |
| `type_contains_by_child` | - | - | 303, 52, 173 | - |
| `type_relation_by_target` | - | - | 241, 41, 169 | - |
| `type_argument` | - | 126, 24, 187 | - | - |
| `param` | 41, 9, 209 | 153, 29, 191 | 41, 9, 209 | - |
| `trait_ref_type` | - | 126, 20, 162 | - | - |

Items with a vector, start: 192, 160 distinct texts, largest group 8, in groups over 64: 0

Made text, nomon: 6 calls, 10697 bytes, 6 distinct with 10697 bytes (saves 0%), largest group 1; 9 items, 6840 bytes, 9 distinct with 6840 bytes (saves 0%), largest group 1;  bytes belong to items,  to calls that made none; rows of texts in memory 11493 bytes, with each text once 12265

Items with a vector, nomon: 201, 169 distinct texts, largest group 8, in groups over 64: 0

Items with a vector, wren: 192, 160 distinct texts, largest group 8, in groups over 64: 0

### `toml_edit`

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| index until search ready, ms | 4,489 | 4,109 | 2,883 | - | - | - |
| - collect items, ms | 1,213 | 611 | 57.1 | - | - | - |
| - vectors, ms | 3,010 | 2,799 | 2,654 | - | - | - |
| - keyword index, ms | 133 | 108 | 54.7 | - | - | - |
| index, CPU ms | 4,822 | 4,902 | 2,993 | - | - | - |
| index: peak memory, MB | 77.2 | 109 | 76.1 | - | - | - |
| index: memory at rest, MB | 63.3 | 67.5 | 62.9 | - | - | - |
| edit until search is current, ms | 619 | 942 | 303 | - | - | - |
| - edit: scan, ms | 281 | 636 | 146 | - | - | - |
| question: lookup, ms | 1.3 | 1.1 | 1.5 | - | - | - |
| question: edges, ms | 46.3 | 16.1 | 23.6 | - | - | - |
| question: neighbours, small file, ms | 34.4 | 11.4 | 12.9 | - | - | - |
| question: neighbours, large file, ms | 59.5 | 20.8 | 21.1 | - | - | - |
| question: related types of 12 hits, ms | 1,217 | 1,225 | 19.0 | - | - | - |
| question: keyword search, ms | 0.208 | 0.209 | 0.200 | - | - | - |
| saved file, MB | 15.9 | 15.4 | 16.3 | - | - | - |
| space: code items | 921 | 933 | 921 | - | - | - |
| space: rows | 27,410 | 17,830 | 28,269 | - | - | - |
| space: graph in memory, MB | 5.8 | 4.1 | 5.4 | - | - | - |
| space: keyword index, MB | 1.6 | 1.7 | 1.6 | - | - | - |
| space: graph in a file, MB | 4.6 | 3.9 | 5.0 | - | - | - |
| space: peak live memory, parse to store, MB | 12.1 | 48.3 | 11.9 | - | - | - |
| space: all with vectors in memory, MB | 14.7 | 14.5 | 14.7 | - | - | - |
| space: all with vectors in a file, MB | 15.9 | 15.4 | 16.3 | - | - | - |
| space: items with a vector | 890 | 902 | 890 | - | - | - |
| peak live memory in parse, MB | 7.0 | 44.2 | 7.9 | - | - | - |
| live memory after parse, MB | 4.0 | 4.3 | 5.1 | - | - | - |
| peak live memory in link, MB | 9.3 | 10.7 | 11.9 | - | - | - |
| live memory after link, MB | 3.5 | 3.3 | 3.6 | - | - | - |
| peak live memory in store, MB | 12.3 | 11.7 | 12.0 | - | - | - |
| live memory after store, MB | 6.7 | 5.1 | 6.4 | - | - | - |
| step: parse, ms | 31.9 | 587 | 32.0 | - | - | - |
| step: link, ms | 15.1 | 16.5 | 15.9 | - | - | - |
| step: store, ms | 72.4 | 56.1 | 64.4 | - | - | - |

Tables that differ most: rows, kB in memory, bytes for each row

| | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 9588, 1543, 161 | - | 6977, 1123, 161 | - |
| `type_use_by_root` | - | - | 2270, 444, 196 | - |
| `crate_ids` | - | 46, 366, 7965 | - | - |
| `type_contains_by_child` | - | - | 1867, 322, 172 | - |
| `type_relation_by_target` | - | - | 1430, 240, 168 | - |
| `param` | 175, 33, 189 | 1022, 193, 188 | 175, 33, 189 | - |
| `type_argument` | - | 830, 154, 186 | - | - |
| `type_use` | 2267, 459, 203 | 2337, 504, 216 | 2270, 444, 196 | - |

Items with a vector, start: 890, 813 distinct texts, largest group 5, in groups over 64: 0

Made text, nomon: 14 calls, 3641 bytes, 14 distinct with 3641 bytes (saves 0%), largest group 1; 12 items, 2771 bytes, 12 distinct with 2771 bytes (saves 0%), largest group 1;  bytes belong to items,  to calls that made none; rows of texts in memory 5307 bytes, with each text once 6927

Items with a vector, nomon: 902, 825 distinct texts, largest group 5, in groups over 64: 0

Items with a vector, wren: 890, 813 distinct texts, largest group 5, in groups over 64: 0

### `objc2-quartz-core`

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| index until search ready, ms | 633 | 16,510 | 439 | - | - | - |
| - collect items, ms | 187 | 2,355 | 20.8 | - | - | - |
| - vectors, ms | 340 | 10,283 | 353 | - | - | - |
| - keyword index, ms | 51.5 | 590 | 17.3 | - | - | - |
| index, CPU ms | 732 | 20,371 | 478 | - | - | - |
| index: peak memory, MB | 49.9 | 275 | 49.0 | - | - | - |
| index: memory at rest, MB | 43.0 | 117 | 42.6 | - | - | - |
| edit until search is current, ms | 160 | 4,126 | 86.0 | - | - | - |
| - edit: scan, ms | 76.4 | 3,396 | 49.2 | - | - | - |
| question: lookup, ms | 1.0 | 0.881 | 1.1 | - | - | - |
| question: edges, ms | 14.8 | 10.2 | 14.4 | - | - | - |
| question: neighbours, small file, ms | 7.6 | 5.1 | 6.5 | - | - | - |
| question: related types of 12 hits, ms | 195 | 2,066 | 5.3 | - | - | - |
| question: keyword search, ms | 0.039 | 0.148 | 0.045 | - | - | - |
| saved file, MB | 3.6 | 46.7 | 3.7 | - | - | - |
| space: code items | 295 | 1,781 | 295 | - | - | - |
| space: rows | 5,559 | 39,672 | 5,771 | - | - | - |
| space: graph in memory, MB | 1.6 | 17.0 | 1.3 | - | - | - |
| space: keyword index, MB | 0.417 | 3.0 | 0.413 | - | - | - |
| space: graph in a file, MB | 1.1 | 17.3 | 1.2 | - | - | - |
| space: peak live memory, parse to store, MB | 4.0 | 70.0 | 3.9 | - | - | - |
| space: all with vectors in memory, MB | 4.0 | 35.8 | 3.6 | - | - | - |
| space: all with vectors in a file, MB | 3.6 | 46.7 | 3.7 | - | - | - |
| space: items with a vector | 264 | 1,750 | 264 | - | - | - |
| peak live memory in parse, MB | 2.6 | 70.0 | 3.0 | - | - | - |
| live memory after parse, MB | 1.3 | 17.2 | 1.0 | - | - | - |
| peak live memory in link, MB | 3.3 | 47.6 | 3.1 | - | - | - |
| live memory after link, MB | 1.6 | 15.4 | 1.3 | - | - | - |
| peak live memory in store, MB | 4.2 | 49.4 | 4.1 | - | - | - |
| live memory after store, MB | 2.4 | 18.3 | 2.1 | - | - | - |
| step: parse, ms | 9.9 | 2,918 | 11.2 | - | - | - |
| step: link, ms | 10.2 | 46.6 | 10.5 | - | - | - |
| step: store, ms | 24.1 | 154 | 17.9 | - | - | - |

Tables that differ most: rows, kB in memory, bytes for each row

| | start | nomon | wren | merged |
|---|---|---|---|---|
| `macro_call` | - | 8433, 9633, 1142 | - | - |
| `type_use` | 513, 102, 199 | 4797, 1028, 214 | 513, 99, 193 | - |
| `crate_ids` | - | 43, 856, 19900 | - | - |
| `named_type` | 398, 67, 168 | 4025, 648, 161 | 389, 66, 169 | - |
| `method` | 44, 16, 360 | 1209, 542, 448 | 44, 18, 418 | - |
| `syntax_edge` | 1655, 328, 198 | 3932, 799, 203 | 1655, 329, 199 | - |
| `type_relation` | 88, 17, 194 | 2421, 477, 197 | 81, 17, 210 | - |
| `type_contains` | 55, 11, 194 | 2285, 445, 195 | 55, 11, 196 | - |

Items with a vector, start: 264, 223 distinct texts, largest group 29, in groups over 64: 0

Made text, nomon: 6693 calls, 7266069 bytes, 5675 distinct with 6744854 bytes (saves 7%), largest group 18; 2041 items, 801298 bytes, 1332 distinct with 656087 bytes (saves 18%), largest group 45; 628217 bytes belong to items, 6567348 to calls that made none; rows of texts in memory 8168308 bytes, with each text once 8406538

Items with a vector, nomon: 1750, 1000 distinct texts, largest group 45, in groups over 64: 0

Items with a vector, wren: 264, 223 distinct texts, largest group 29, in groups over 64: 0

### `ash`

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| step: parse, ms | 1,478 | 616 | 535 | - | - | - |
| step: link, ms | 257 | 313 | 286 | - | - | - |
| step: store, ms | 1,151 | 1,389 | 1,495 | - | - | - |
| peak live memory in parse, MB | 156 | 136 | 136 | - | - | - |
| live memory after parse, MB | 46.1 | 53.0 | 52.6 | - | - | - |
| peak live memory in link, MB | 127 | 157 | 151 | - | - | - |
| live memory after link, MB | 46.9 | 50.2 | 47.3 | - | - | - |
| peak live memory in store, MB | 177 | 226 | 197 | - | - | - |
| live memory after store, MB | 95.6 | 92.9 | 99.8 | - | - | - |
| space: code items | 16,056 | 19,795 | 16,056 | - | - | - |
| space: rows | 402,264 | 361,582 | 465,965 | - | - | - |
| space: graph in memory, MB | 84.9 | 81.3 | 89.2 | - | - | - |
| space: keyword index, MB | 28.3 | 31.3 | 28.3 | - | - | - |
| space: graph in a file, MB | 68.8 | 76.8 | 82.1 | - | - | - |
| space: peak live memory, parse to store, MB | 177 | 226 | 197 | - | - | - |
| index without vectors, ms | 2,928 | 2,399 | 2,469 | - | - | - |
| - keyword index, ms | 9,862 | 12,965 | 1,159 | - | - | - |
| index: peak memory, MB | 413 | 492 | 459 | - | - | - |
| index: memory at rest, MB | 170 | 177 | 198 | - | - | - |
| edit until search is current, ms | 15,953 | 15,996 | 4,025 | - | - | - |
| - edit: scan, ms | 5,262 | 3,542 | 2,987 | - | - | - |
| question: lookup, ms | 1.5 | 0.819 | 1.4 | - | - | - |
| question: edges, ms | 408 | 9.0 | 288 | - | - | - |
| question: neighbours, small file, ms | 255 | 4.9 | 126 | - | - | - |
| question: neighbours, large file, ms | 1,666 | 277 | 368 | - | - | - |
| question: related types of 12 hits, ms | 26,170 | 38,153 | 65.5 | - | - | - |
| question: keyword search, ms | 2.9 | 2.4 | 2.9 | - | - | - |
| saved file without vectors, MB | 68.8 | 76.8 | 82.1 | - | - | - |

Tables that differ most: rows, kB in memory, bytes for each row

| | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 136698, 22001, 161 | - | 108795, 17510, 161 | - |
| `type_use_by_root` | - | - | 47226, 9159, 194 | - |
| `crate_ids` | - | 51, 6852, 134345 | - | - |
| `type_relation_by_target` | - | - | 26542, 4452, 168 | - |
| `type_use` | 47226, 9487, 201 | 58037, 12371, 213 | 47226, 9159, 194 | - |
| `param` | 26, 4, 161 | 16227, 3117, 192 | 26, 5, 182 | - |
| `type_contains_by_child` | - | - | 12885, 2200, 171 | - |
| `type_relation` | 29040, 5719, 197 | 37326, 7352, 197 | 26542, 5228, 197 | - |

Made text, nomon: 238 calls, 523950 bytes, 238 distinct with 523950 bytes (saves 0%), largest group 1; 5646 items, 838755 bytes, 2034 distinct with 513792 bytes (saves 39%), largest group 752;  bytes belong to items,  to calls that made none; rows of texts in memory 556282 bytes, with each text once 586492

### `ploke`

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| index without vectors, ms | 56,300 | 5,986 | 10,087 | - | - | - |
| - keyword index, ms | 5,957 | 5,533 | 2,893 | - | - | - |
| index: peak memory, MB | 694 | 445 | 454 | - | - | - |
| index: memory at rest, MB | 270 | 227 | 243 | - | - | - |
| edit until search is current, ms | 9,137 | 5,628 | 3,353 | - | - | - |
| - edit: scan, ms | 3,263 | 15.2 | 359 | - | - | - |
| edit in the largest crate until search is current, ms | 11,990 | 8,497 | 6,560 | - | - | - |
| - edit in the largest crate: scan, ms | 5,854 | 3,021 | 3,740 | - | - | - |
| question: lookup, ms | 4.0 | 1.5 | 4.0 | - | - | - |
| question: edges, ms | 709 | 12.9 | 660 | - | - | - |
| question: neighbours, small file, ms | 342 | 5.8 | 283 | - | - | - |
| question: neighbours, large file, ms | 379 | 30.9 | 306 | - | - | - |
| question: related types of 12 hits, ms | 34,004 | 44,802 | 21.3 | - | - | - |
| question: keyword search, ms | 3.7 | 4.1 | 4.0 | - | - | - |
| saved file without vectors, MB | 139 | 148 | 160 | - | - | - |
| space: code items | 25,700 | 29,810 | 25,700 | - | - | - |
| space: rows | 733,637 | 608,053 | 835,354 | - | - | - |
| space: graph in memory, MB | 168 | 141 | 155 | - | - | - |
| space: keyword index, MB | 80.1 | 92.7 | 80.1 | - | - | - |
| space: graph in a file, MB | 139 | 148 | 160 | - | - | - |
| space: peak live memory, parse to store, MB | 349 | 268 | 276 | - | - | - |

Tables that differ most: rows, kB in memory, bytes for each row

| | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 235551, 37913, 161 | - | 210266, 33841, 161 | - |
| `type_use_by_root` | - | - | 63805, 12461, 195 | - |
| `crate_ids` | - | 983, 11543, 11743 | - | - |
| `type_contains_by_child` | - | - | 41919, 7228, 172 | - |
| `type_relation_by_target` | - | - | 30249, 5076, 168 | - |
| `type_argument` | - | 24421, 4478, 183 | - | - |
| `macro_call` | - | 1004, 3735, 3720 | - | - |
| `type_use` | 63772, 12900, 202 | 73808, 15827, 214 | 63805, 12461, 195 | - |

Made text, nomon: 939 calls, 3457705 bytes, 934 distinct with 3457035 bytes (saves 0%), largest group 6; 5109 items, 4040820 bytes, 3251 distinct with 3704198 bytes (saves 8%), largest group 76; 3094188 bytes belong to items, 297468 to calls that made none; rows of texts in memory 3584660 bytes, with each text once 3707332
