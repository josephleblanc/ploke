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

### d. What merged adds to that

Found by comparing `36d9916a0` (lanes types, items, links, app, review, values, truth, related, derives) with nomon. Only `ploke` and `ash` lose clearly in time: they have the most derives.

| | nomon | merged | Cause |
|---|---|---|---|
| `ploke`: first index without vectors | 5.3 s | 12.3 s | 4.9 s more in parsing, about 2 s more after it |
| `ploke`: made items | 5,130 | 29,670 | The impls of built-in derives and their methods |
| `ploke`: graph in memory | 141 MB | 220 MB | `type_user` +13, `type_use` +12, `macro_call` +7, `named_type` +6, `crate_ids` +6, and others |
| `ash`: graph in memory | 81 MB | 122 MB | The same: `type_user` +11, `type_use` +5 |

**Parsing.** The name of a derive is looked up in the dependencies, as that of a macro is. Each crate of a workspace does that for itself. Counted with a line of output in a copy of both versions, for one index of `ploke`: nomon
reads a dependency 20 times (504 files), merged 123 times (2,566 files). `serde_core`, `serde` and `serde_derive` are read 16 times each. Summed over threads, all reads take 7.8 s (nomon 0.7), of which these three take 4.5 s. The first proposal of
part c, to keep what was read, for all crates of a workspace and between scans, removes this too, and is worth the most.

**`type_user`** is the price of the fast question about related types (`ploke`: 42 s in nomon's version, 22 ms in wren's, 8 ms in merged). It is smaller than the three mirror tables of wren's version together (13 against 25 MB).

## Main lines

**index until search ready, ms**

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| `semver` | 253 | 251 | 181 | 266 | +6% | +47% |
| `petgraph` | 23,649 | 25,969 | 16,628 | 23,523 | -9% | +41% |
| `syn` | 13,015 | 31,037 | 8,944 | 29,060 | -6% | +225% |
| `tokio` | 13,010 | 22,098 | 10,018 | 21,192 | -4% | +112% |
| `serde` | 119 | 3,350 | 80.4 | 3,097 | -8% | +3754% |
| `anstream` | 360 | 929 | 244 | 478 | -49% | +96% |
| `toml_edit` | 4,489 | 4,016 | 2,778 | 3,444 | -14% | +24% |
| `objc2-quartz-core` | 633 | 15,966 | 414 | 15,043 | -6% | +3535% |
| `ash` without vectors | 2,928 | 2,458 | 2,674 | 4,025 | +64% | +51% |
| `ploke` without vectors | 56,300 | 5,264 | 10,087 | 12,632 | +140% | +25% |

**edit until search is current, ms**

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| `semver` | 105 | 78.3 | 65.8 | 85.6 | +9% | +30% |
| `petgraph` | 2,700 | 4,073 | 1,690 | 4,166 | +2% | +147% |
| `syn` | 1,206 | 1,565 | 723 | 1,612 | +3% | +123% |
| `tokio` | 1,791 | 1,459 | 1,052 | 1,505 | +3% | +43% |
| `serde` | unseen | 4,742 | unseen | 4,504 | -5% | - |
| `anstream` | 173 | 611 | 99.7 | 274 | -55% | +175% |
| `toml_edit` | 619 | 892 | 290 | 551 | -38% | +90% |
| `objc2-quartz-core` | 160 | 4,113 | 79.9 | 3,846 | -6% | +4714% |
| `ash` | 15,953 | 16,033 | 4,527 | 23,938 | +49% | +429% |
| `ploke` | 9,137 | 5,285 | 3,353 | 5,747 | +9% | +71% |

**index: peak memory, MB**

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| `semver` | 44.8 | 47.6 | 45.2 | 49.4 | +4% | +9% |
| `petgraph` | 168 | 197 | 172 | 226 | +15% | +31% |
| `syn` | 171 | 250 | 166 | 266 | +6% | +60% |
| `tokio` | 155 | 210 | 149 | 224 | +7% | +50% |
| `serde` | 62.0 | 113 | 61.7 | 119 | +5% | +92% |
| `anstream` | 45.7 | 97.5 | 46.1 | 69.0 | -29% | +50% |
| `toml_edit` | 77.2 | 110 | 75.2 | 105 | -4% | +40% |
| `objc2-quartz-core` | 49.9 | 274 | 49.3 | 281 | +2% | +469% |
| `ash` | 413 | 493 | 462 | 704 | +43% | +52% |
| `ploke` | 694 | 454 | 454 | 703 | +55% | +55% |

**index: memory at rest, MB**

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| `semver` | 40.1 | 42.4 | 40.4 | 43.5 | +3% | +8% |
| `petgraph` | 125 | 139 | 130 | 148 | +6% | +14% |
| `syn` | 105 | 150 | 97.5 | 152 | +2% | +56% |
| `tokio` | 121 | 133 | 90.8 | 140 | +6% | +54% |
| `serde` | 44.5 | 68.2 | 39.8 | 69.1 | +1% | +73% |
| `anstream` | 40.8 | 50.4 | 41.4 | 48.0 | -5% | +16% |
| `toml_edit` | 63.3 | 69.8 | 62.7 | 69.0 | -1% | +10% |
| `objc2-quartz-core` | 43.0 | 117 | 42.9 | 122 | +4% | +184% |
| `ash` | 170 | 176 | 198 | 249 | +41% | +26% |
| `ploke` | 270 | 235 | 242 | 345 | +46% | +42% |

**space: graph in memory, MB**

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| `semver` | 1.0 | 0.743 | 0.955 | 0.999 | +34% | +5% |
| `petgraph` | 18.0 | 16.5 | 19.3 | 21.6 | +31% | +12% |
| `syn` | 15.0 | 17.0 | 11.0 | 18.1 | +6% | +65% |
| `tokio` | 20.3 | 8.1 | 6.3 | 8.8 | +8% | +39% |
| `serde` | 3.7 | 5.4 | 0.108 | 5.9 | +8% | +5334% |
| `anstream` | 1.2 | 0.928 | 1.2 | 1.3 | +43% | +11% |
| `toml_edit` | 5.8 | 4.1 | 5.4 | 4.8 | +18% | -11% |
| `objc2-quartz-core` | 1.6 | 17.0 | 1.3 | 17.9 | +5% | +1272% |
| `ash` | 84.9 | 81.3 | 89.2 | 122 | +50% | +37% |
| `ploke` | 168 | 141 | 155 | 220 | +56% | +42% |

**space: graph in a file, MB**

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| `semver` | 0.762 | 0.696 | 0.868 | 0.954 | +37% | +10% |
| `petgraph` | 14.3 | 15.6 | 17.8 | 20.9 | +34% | +17% |
| `syn` | 10.4 | 16.3 | 10.1 | 17.7 | +9% | +75% |
| `tokio` | 11.9 | 8.0 | 6.0 | 8.7 | +9% | +46% |
| `serde` | 2.4 | 5.0 | 0.082 | 5.5 | +11% | +6665% |
| `anstream` | 0.913 | 0.868 | 1.1 | 1.3 | +45% | +18% |
| `toml_edit` | 4.6 | 3.9 | 5.0 | 4.6 | +20% | -7% |
| `objc2-quartz-core` | 1.1 | 17.3 | 1.2 | 18.3 | +6% | +1432% |
| `ash` | 68.8 | 76.8 | 82.1 | 118 | +53% | +43% |
| `ploke` | 139 | 148 | 160 | 231 | +56% | +44% |

**space: code items**

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| `semver` | 182 | 182 | 182 | 213 | +17% | +17% |
| `petgraph` | 2,451 | 2,888 | 2,451 | 3,173 | +10% | +29% |
| `syn` | 1,734 | 3,076 | 1,734 | 3,077 | +0% | +77% |
| `tokio` | 2,019 | 2,944 | 2,019 | 3,008 | +2% | +49% |
| `serde` | 6.0 | 795 | 6.0 | 795 | +0% | +13150% |
| `anstream` | 204 | 213 | 204 | 263 | +23% | +29% |
| `toml_edit` | 921 | 933 | 921 | 996 | +7% | +8% |
| `objc2-quartz-core` | 295 | 1,781 | 295 | 1,811 | +2% | +514% |
| `ash` | 16,056 | 19,795 | 16,056 | 24,446 | +23% | +52% |
| `ploke` | 25,700 | 29,810 | 25,700 | 40,567 | +36% | +58% |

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
| `semver` | 367 to 439 | 0.74 to 1.00 | +0.15 | +0.11 | 2025 to 2275 |
| `petgraph` | 5324 to 5939 | 16.46 to 21.56 | +1.90 | +3.20 | 3092 to 3630 |
| `syn` | 7315 to 7317 | 17.01 to 18.10 | +0.00 | +1.09 | 2325 to 2474 |
| `tokio` | 4638 to 4780 | 8.15 to 8.80 | +0.25 | +0.40 | 1756 to 1841 |
| `serde` | 1204 to 1204 | 5.41 to 5.86 | +0.00 | +0.45 | 4496 to 4866 |
| `anstream` | 372 to 488 | 0.93 to 1.33 | +0.29 | +0.11 | 2494 to 2725 |
| `toml_edit` | 1597 to 1734 | 4.09 to 4.84 | +0.35 | +0.40 | 2563 to 2791 |
| `objc2-quartz-core` | 2995 to 3065 | 17.05 to 17.89 | +0.40 | +0.44 | 5692 to 5836 |
| `ash` | 39405 to 50568 | 81.31 to 122.19 | +23.03 | +17.85 | 2063 to 2416 |
| `ploke` | 76489 to 101084 | 140.86 to 219.80 | +45.29 | +33.65 | 1842 to 2174 |

| | table | rows | MB | from more rows | from larger rows |
|---|---|---|---|---|---|
| `semver` | `type_user` | 0 to 274 | +0.05 | only in one | - |
| `semver` | `type_use` | 360 to 529 | +0.04 | +0.04 | -0.00 |
| `petgraph` | `type_user` | 0 to 11452 | +2.22 | only in one | - |
| `petgraph` | `type_use` | 10586 to 13414 | +0.62 | +0.62 | -0.00 |
| `petgraph` | `type_relation` | 7021 to 8198 | +0.23 | +0.23 | +0.00 |
| `petgraph` | `type_contains` | 6070 to 6922 | +0.21 | +0.17 | +0.05 |
| `petgraph` | `named_type` | 8482 to 9788 | +0.21 | +0.20 | +0.01 |
| `petgraph` | `crate_ids` | 51 to 51 | +0.16 | +0.00 | +0.16 |
| `syn` | `type_user` | 0 to 6692 | +1.28 | only in one | - |
| `syn` | `type_impl` | 1649 to 0 | -0.25 | only in one | - |
| `syn` | `crate_ids` | 54 to 54 | -0.11 | +0.00 | -0.11 |
| `syn` | `method` | 1974 to 1975 | +0.09 | +0.00 | +0.09 |
| `syn` | `type_contains` | 3890 to 3892 | +0.03 | +0.00 | +0.03 |
| `syn` | `function` | 432 to 432 | +0.02 | +0.00 | +0.02 |
| `tokio` | `type_user` | 0 to 923 | +0.18 | only in one | - |
| `tokio` | `type_use` | 2401 to 2748 | +0.07 | +0.07 | -0.00 |
| `tokio` | `function` | 1532 to 1532 | +0.07 | +0.00 | +0.07 |
| `tokio` | `named_type` | 2094 to 2318 | +0.04 | +0.04 | +0.00 |
| `tokio` | `macro_call` | 640 to 718 | +0.04 | +0.07 | -0.03 |
| `tokio` | `type_contains` | 1689 to 1790 | +0.03 | +0.02 | +0.01 |
| `serde` | `type_user` | 0 to 2297 | +0.44 | only in one | - |
| `serde` | `crate_ids` | 43 to 43 | -0.05 | +0.00 | -0.05 |
| `serde` | `method` | 608 to 608 | +0.03 | +0.00 | +0.03 |
| `anstream` | `type_user` | 0 to 405 | +0.08 | only in one | - |
| `anstream` | `type_use` | 549 to 813 | +0.06 | +0.06 | -0.00 |
| `anstream` | `named_type` | 433 to 597 | +0.03 | +0.03 | +0.00 |
| `anstream` | `macro_call` | 6 to 72 | +0.03 | +0.14 | -0.11 |
| `anstream` | `syntax_edge` | 463 to 579 | +0.03 | +0.02 | +0.00 |
| `anstream` | `type_relation` | 232 to 353 | +0.02 | +0.02 | +0.00 |
| `toml_edit` | `type_user` | 0 to 1830 | +0.35 | only in one | - |
| `toml_edit` | `type_use` | 2337 to 2664 | +0.07 | +0.07 | -0.00 |
| `toml_edit` | `method` | 550 to 613 | +0.04 | +0.03 | +0.02 |
| `toml_edit` | `type_contains` | 1931 to 2018 | +0.03 | +0.02 | +0.01 |
| `toml_edit` | `named_type` | 2366 to 2565 | +0.03 | +0.03 | +0.00 |
| `toml_edit` | `macro_call` | 14 to 88 | +0.03 | +0.04 | -0.01 |
| `objc2-quartz-core` | `type_user` | 0 to 2736 | +0.52 | only in one | - |
| `objc2-quartz-core` | `macro_call` | 8433 to 8473 | +0.21 | +0.05 | +0.16 |
| `objc2-quartz-core` | `type_impl` | 781 to 0 | -0.12 | only in one | - |
| `objc2-quartz-core` | `method` | 1209 to 1239 | +0.07 | +0.01 | +0.06 |
| `objc2-quartz-core` | `type_use` | 4797 to 4965 | +0.03 | +0.04 | -0.00 |
| `objc2-quartz-core` | `crate_ids` | 43 to 43 | -0.03 | +0.00 | -0.03 |
| `ash` | `type_user` | 0 to 56058 | +10.70 | only in one | - |
| `ash` | `type_use` | 58037 to 83024 | +5.33 | +5.33 | +0.00 |
| `ash` | `macro_call` | 238 to 6750 | +2.65 | +16.14 | -13.49 |
| `ash` | `named_type` | 44037 to 59191 | +2.57 | +2.47 | +0.10 |
| `ash` | `type_relation` | 37326 to 48874 | +2.28 | +2.27 | +0.00 |
| `ash` | `syntax_edge` | 64383 to 75546 | +2.27 | +2.24 | +0.03 |
| `ploke` | `type_user` | 0 to 69839 | +13.35 | only in one | - |
| `ploke` | `type_use` | 73808 to 130992 | +12.20 | +12.26 | -0.06 |
| `ploke` | `macro_call` | 1004 to 18853 | +7.23 | +66.40 | -59.17 |
| `ploke` | `named_type` | 79795 to 115901 | +5.94 | +5.77 | +0.18 |
| `ploke` | `crate_ids` | 983 to 1034 | +5.59 | +0.60 | +5.00 |
| `ploke` | `syntax_edge` | 126272 to 150908 | +5.03 | +4.90 | +0.13 |

## All lines

### `semver`

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| index until search ready, ms | 253 | 251 | 181 | 266 | +6% | +47% |
| - collect items, ms | 63.3 | 73.2 | 14.2 | 80.6 | +10% | +469% |
| - vectors, ms | 123 | 125 | 124 | 123 | -1% | -1% |
| - keyword index, ms | 31.5 | 25.0 | 13.7 | 26.3 | +5% | +91% |
| index, CPU ms | 314 | 305 | 207 | 323 | +6% | +56% |
| index: peak memory, MB | 44.8 | 47.6 | 45.2 | 49.4 | +4% | +9% |
| index: memory at rest, MB | 40.1 | 42.4 | 40.4 | 43.5 | +3% | +8% |
| edit until search is current, ms | 105 | 78.3 | 65.8 | 85.6 | +9% | +30% |
| - edit: scan, ms | 51.9 | 29.0 | 29.9 | 35.8 | +23% | +20% |
| question: lookup, ms | 0.882 | 0.773 | 0.870 | 0.765 | -1% | -12% |
| question: edges, ms | 9.8 | 9.0 | 8.7 | 9.0 | -0% | +3% |
| question: neighbours, small file, ms | 5.6 | 5.0 | 4.3 | 5.0 | -1% | +15% |
| question: neighbours, large file, ms | 10.2 | 9.1 | 8.0 | 13.9 | +52% | +73% |
| question: related types of 12 hits, ms | 204 | 212 | 7.8 | 5.4 | -97% | -31% |
| question: keyword search, ms | 0.056 | 0.053 | 0.053 | 0.053 | -0% | -1% |
| saved file, MB | 2.0 | 2.0 | 2.1 | 2.2 | +13% | +4% |
| step: parse, ms | 9.3 | 9.3 | 9.0 | 11.7 | +25% | +30% |
| step: link, ms | 3.2 | 2.8 | 3.3 | 3.1 | +10% | -7% |
| step: store, ms | 20.3 | 11.8 | 13.8 | 15.8 | +34% | +15% |
| space: code items | 182 | 182 | 182 | 213 | +17% | +17% |
| space: rows | 3,846 | 2,718 | 4,266 | 3,839 | +41% | -10% |
| space: graph in memory, MB | 1.0 | 0.743 | 0.955 | 0.999 | +34% | +5% |
| space: keyword index, MB | 0.483 | 0.489 | 0.487 | 0.489 | +0% | +0% |
| space: graph in a file, MB | 0.762 | 0.696 | 0.868 | 0.954 | +37% | +10% |
| space: peak live memory, parse to store, MB | 2.2 | 2.6 | 2.5 | 3.4 | +31% | +36% |
| space: all with vectors in memory, MB | 2.5 | 2.3 | 2.5 | 2.5 | +11% | +2% |
| space: all with vectors in a file, MB | 2.0 | 2.0 | 2.1 | 2.2 | +13% | +4% |
| space: items with a vector | 168 | 168 | 168 | 168 | +0% | +0% |
| peak live memory in parse, MB | 2.4 | 2.2 | 2.6 | 2.8 | +29% | +7% |
| live memory after parse, MB | 0.747 | 0.660 | 0.755 | 0.874 | +32% | +16% |
| peak live memory in link, MB | 1.6 | 1.6 | 1.7 | 2.1 | +36% | +24% |
| live memory after link, MB | 0.723 | 0.616 | 0.638 | 0.812 | +32% | +27% |
| peak live memory in store, MB | 2.2 | 2.3 | 2.4 | 3.6 | +59% | +50% |
| live memory after store, MB | 1.4 | 1.1 | 1.3 | 1.4 | +24% | +6% |
| after 0 edits: memory at rest, MB | 39.9 | 42.2 | 40.4 | 43.1 | +2% | +7% |
| after 0 edits: saved file, MB | 2.0 | 2.0 | 2.1 | 2.2 | +13% | +4% |
| after 20 edits: memory at rest, MB | 52.2 | 50.2 | 45.2 | 49.7 | -1% | +10% |
| after 20 edits: the edit until search is current, ms | 131 | 89.3 | 65.5 | 109 | +22% | +66% |
| after 20 edits: saved file, MB | 5.0 | 4.9 | 2.9 | 5.2 | +5% | +79% |
| after 200 edits: memory at rest, MB | 144 | 114 | 54.5 | 107 | -6% | +96% |
| after 200 edits: the edit until search is current, ms | 1,018 | 427 | 66.5 | 420 | -2% | +532% |
| after 200 edits: saved file, MB | 66.5 | 68.6 | 10.2 | 61.8 | -10% | +506% |

Tables that differ most: rows, kB in memory, bytes for each row

| | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 1301, 210, 161 | - | 1061, 172, 162 | - |
| `crate_ids` | - | 39, 58, 1476 | - | 41, 72, 1744 |
| `type_use_by_root` | - | - | 360, 70, 195 | - |
| `type_user` | - | - | - | 274, 52, 190 |
| `type_use` | 360, 72, 201 | 360, 77, 214 | 360, 70, 195 | 529, 113, 214 |
| `type_contains_by_child` | - | - | 197, 34, 173 | - |
| `type_relation_by_target` | - | - | 178, 31, 173 | - |
| `param` | 63, 12, 194 | 139, 27, 193 | 63, 12, 194 | 188, 36, 191 |

Items with a vector, start: 168, 156 distinct texts, largest group 5, in groups over 64: 0

Made text, nomon: 0 calls, 0 bytes, 0 distinct with 0 bytes (saves 0%), largest group 0; 0 items, 0 bytes, 0 distinct with 0 bytes (saves 0%), largest group 0;  bytes belong to items,  to calls that made none; rows of texts in memory 0 bytes, with each text once 0

Items with a vector, nomon: 168, 156 distinct texts, largest group 5, in groups over 64: 0

Items with a vector, wren: 168, 156 distinct texts, largest group 5, in groups over 64: 0

Made text, merged: 41 calls, 4889 bytes, 37 distinct with 4378 bytes (saves 10%), largest group 2; 72 items, 7002 bytes, 44 distinct with 4899 bytes (saves 30%), largest group 8; 4889 bytes belong to items, 0 to calls that made none; rows of texts in memory 11114 bytes, with each text once 14745

Items with a vector, merged: 168, 156 distinct texts, largest group 5, in groups over 64: 0

### `petgraph`

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| index until search ready, ms | 23,649 | 25,969 | 16,628 | 23,523 | -9% | +41% |
| - collect items, ms | 7,002 | 3,357 | 166 | 3,331 | -1% | +1910% |
| - vectors, ms | 15,797 | 21,740 | 15,792 | 19,294 | -11% | +22% |
| - keyword index, ms | 411 | 403 | 201 | 362 | -10% | +80% |
| index, CPU ms | 24,770 | 26,594 | 17,004 | 24,102 | -9% | +42% |
| index: peak memory, MB | 168 | 197 | 172 | 226 | +15% | +31% |
| index: memory at rest, MB | 125 | 139 | 130 | 148 | +6% | +14% |
| edit until search is current, ms | 2,700 | 4,073 | 1,690 | 4,166 | +2% | +147% |
| - edit: scan, ms | 828 | 589 | 581 | 720 | +22% | +24% |
| question: lookup, ms | 2.3 | 1.8 | 2.3 | 1.8 | -2% | -24% |
| question: edges, ms | 84.6 | 39.2 | 46.3 | 39.6 | +1% | -14% |
| question: neighbours, small file, ms | 29.5 | 4.9 | 18.1 | 5.1 | +5% | -72% |
| question: neighbours, large file, ms | 201 | 47.7 | 62.6 | 49.3 | +3% | -21% |
| question: related types of 12 hits, ms | 4,887 | 6,156 | 32.1 | 9.7 | -100% | -70% |
| question: keyword search, ms | 0.872 | 0.932 | 0.834 | 0.888 | -5% | +6% |
| saved file, MB | 54.9 | 66.3 | 58.6 | 71.6 | +8% | +22% |
| step: parse, ms | 102 | 136 | 98.7 | 135 | -0% | +37% |
| step: link, ms | 80.1 | 77.4 | 90.3 | 91.5 | +18% | +1% |
| step: store, ms | 227 | 239 | 273 | 359 | +50% | +31% |
| space: code items | 2,451 | 2,888 | 2,451 | 3,173 | +10% | +29% |
| space: rows | 82,469 | 70,367 | 99,909 | 94,323 | +34% | -6% |
| space: graph in memory, MB | 18.0 | 16.5 | 19.3 | 21.6 | +31% | +12% |
| space: keyword index, MB | 5.8 | 6.2 | 5.8 | 6.2 | -0% | +7% |
| space: graph in a file, MB | 14.3 | 15.6 | 17.8 | 20.9 | +34% | +17% |
| space: peak live memory, parse to store, MB | 37.0 | 45.7 | 42.2 | 73.5 | +61% | +74% |
| space: all with vectors in memory, MB | 48.8 | 48.1 | 39.9 | 46.9 | -2% | +18% |
| space: all with vectors in a file, MB | 55.0 | 66.4 | 58.5 | 71.6 | +8% | +22% |
| space: items with a vector | 2,338 | 2,775 | 2,338 | 2,775 | +0% | +19% |
| peak live memory in parse, MB | 19.0 | 19.9 | 18.4 | 20.1 | +1% | +10% |
| live memory after parse, MB | 11.7 | 13.7 | 13.5 | 16.8 | +23% | +25% |
| peak live memory in link, MB | 25.9 | 32.5 | 31.3 | 40.4 | +24% | +29% |
| live memory after link, MB | 11.0 | 11.5 | 10.7 | 13.0 | +14% | +21% |
| peak live memory in store, MB | 37.2 | 45.9 | 42.4 | 73.7 | +61% | +74% |
| live memory after store, MB | 21.0 | 19.8 | 22.3 | 24.9 | +26% | +12% |

Tables that differ most: rows, kB in memory, bytes for each row

| | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 27603, 4441, 161 | - | 24811, 3993, 161 | - |
| `type_user` | - | - | - | 11452, 2223, 194 |
| `type_use_by_root` | - | - | 9317, 1855, 199 | - |
| `crate_ids` | - | 51, 1398, 27416 | - | 51, 1556, 30505 |
| `type_use` | 9206, 1897, 206 | 10586, 2339, 221 | 9317, 1855, 199 | 13414, 2961, 221 |
| `type_relation_by_target` | - | - | 5669, 950, 168 | - |
| `type_contains_by_child` | - | - | 5282, 910, 172 | - |
| `type_argument` | - | 4098, 755, 184 | - | 4643, 856, 184 |

Items with a vector, start: 2338, 2052 distinct texts, largest group 15, in groups over 64: 0

Made text, nomon: 925 calls, 367495 bytes, 925 distinct with 367495 bytes (saves 0%), largest group 1; 539 items, 96192 bytes, 403 distinct with 85290 bytes (saves 11%), largest group 12; 65325 bytes belong to items, 289464 to calls that made none; rows of texts in memory 492490 bytes, with each text once 614898

Items with a vector, nomon: 2775, 2349 distinct texts, largest group 15, in groups over 64: 0

Items with a vector, wren: 2338, 2052 distinct texts, largest group 15, in groups over 64: 0

Made text, merged: 1255 calls, 428988 bytes, 1242 distinct with 425919 bytes (saves 1%), largest group 3; 1154 items, 178348 bytes, 727 distinct with 144235 bytes (saves 19%), largest group 120; 126818 bytes belong to items, 289464 to calls that made none; rows of texts in memory 596965 bytes, with each text once 759292

Items with a vector, merged: 2775, 2349 distinct texts, largest group 15, in groups over 64: 0

### `syn`

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| index until search ready, ms | 13,015 | 31,037 | 8,944 | 29,060 | -6% | +225% |
| - collect items, ms | 4,158 | 3,931 | 117 | 4,041 | +3% | +3350% |
| - vectors, ms | 8,082 | 25,597 | 8,174 | 23,613 | -8% | +189% |
| - keyword index, ms | 310 | 595 | 147 | 586 | -1% | +300% |
| index, CPU ms | 13,940 | 31,982 | 9,400 | 29,868 | -7% | +218% |
| index: peak memory, MB | 171 | 250 | 166 | 266 | +6% | +60% |
| index: memory at rest, MB | 105 | 150 | 97.5 | 152 | +2% | +56% |
| edit until search is current, ms | 1,206 | 1,565 | 723 | 1,612 | +3% | +123% |
| - edit: scan, ms | 813 | 911 | 521 | 949 | +4% | +82% |
| question: lookup, ms | 1.1 | 0.777 | 1.0 | 0.880 | +13% | -13% |
| question: edges, ms | 43.7 | 8.4 | 34.6 | 9.0 | +8% | -74% |
| question: neighbours, small file, ms | 24.8 | 4.7 | 15.6 | 4.7 | -1% | -70% |
| question: neighbours, large file, ms | 133 | 18.8 | 29.7 | 19.8 | +6% | -33% |
| question: related types of 12 hits, ms | 1,720 | 4,447 | 15.3 | 8.1 | -100% | -47% |
| question: keyword search, ms | 0.578 | 0.776 | 0.554 | 0.817 | +5% | +47% |
| saved file, MB | 35.5 | 72.4 | 35.3 | 73.9 | +2% | +109% |
| step: parse, ms | 183 | 405 | 177 | 425 | +5% | +141% |
| step: link, ms | 91.2 | 106 | 91.7 | 107 | +1% | +17% |
| step: store, ms | 191 | 261 | 170 | 298 | +14% | +75% |
| space: code items | 1,734 | 3,076 | 1,734 | 3,077 | +0% | +77% |
| space: rows | 59,823 | 67,175 | 54,208 | 72,254 | +8% | +33% |
| space: graph in memory, MB | 15.0 | 17.0 | 11.0 | 18.1 | +6% | +65% |
| space: keyword index, MB | 4.4 | 6.4 | 4.4 | 6.4 | +0% | +44% |
| space: graph in a file, MB | 10.4 | 16.3 | 10.1 | 17.7 | +9% | +75% |
| space: peak live memory, parse to store, MB | 35.0 | 52.6 | 30.9 | 68.4 | +30% | +121% |
| space: all with vectors in memory, MB | 28.2 | 52.1 | 28.7 | 51.8 | -1% | +80% |
| space: all with vectors in a file, MB | 35.5 | 72.4 | 35.3 | 73.9 | +2% | +110% |
| space: items with a vector | 1,653 | 2,995 | 1,653 | 2,995 | +0% | +81% |
| peak live memory in parse, MB | 32.0 | 37.8 | 36.5 | 39.7 | +5% | +9% |
| live memory after parse, MB | 14.0 | 19.1 | 14.6 | 21.0 | +10% | +43% |
| peak live memory in link, MB | 28.1 | 43.0 | 30.6 | 46.6 | +8% | +52% |
| live memory after link, MB | 16.2 | 20.7 | 13.8 | 21.7 | +5% | +57% |
| peak live memory in store, MB | 35.2 | 52.8 | 31.1 | 68.6 | +30% | +121% |
| live memory after store, MB | 22.5 | 25.8 | 18.4 | 26.9 | +4% | +46% |

Tables that differ most: rows, kB in memory, bytes for each row

| | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 22136, 3561, 161 | - | 13852, 2229, 161 | - |
| `macro_call` | - | 2057, 1818, 884 | - | 2059, 1829, 888 |
| `crate_ids` | - | 54, 1370, 25374 | - | 54, 1262, 23373 |
| `type_user` | - | - | - | 6692, 1280, 191 |
| `type_use` | 4902, 990, 202 | 9969, 2133, 214 | 4918, 959, 195 | 9988, 2138, 214 |
| `type_use_by_root` | - | - | 4918, 959, 195 | - |
| `type_relation` | 2076, 411, 198 | 6125, 1206, 197 | 2083, 412, 198 | 6132, 1207, 197 |
| `syntax_edge` | 6240, 1248, 200 | 9767, 1960, 201 | 6252, 1250, 200 | 9781, 1962, 201 |

Items with a vector, start: 1653, 1531 distinct texts, largest group 22, in groups over 64: 0

Made text, nomon: 1782 calls, 1270027 bytes, 1782 distinct with 1270027 bytes (saves 0%), largest group 1; 2331 items, 614524 bytes, 2120 distinct with 597417 bytes (saves 3%), largest group 103; 404576 bytes belong to items, 726037 to calls that made none; rows of texts in memory 1509569 bytes, with each text once 1744881

Items with a vector, nomon: 2995, 2662 distinct texts, largest group 103, in groups over 64: 103

Items with a vector, wren: 1653, 1531 distinct texts, largest group 22, in groups over 64: 0

Made text, merged: 1783 calls, 1270186 bytes, 1783 distinct with 1270186 bytes (saves 0%), largest group 1; 2333 items, 614777 bytes, 2122 distinct with 597670 bytes (saves 3%), largest group 103; 404735 bytes belong to items, 726037 to calls that made none; rows of texts in memory 1509769 bytes, with each text once 1745761

Items with a vector, merged: 2995, 2662 distinct texts, largest group 103, in groups over 64: 103

### `tokio`

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| step: parse, ms | 281 | 278 | 266 | 265 | -5% | -0% |
| step: link, ms | 292 | 229 | 287 | 202 | -12% | -30% |
| step: store, ms | 212 | 116 | 93.3 | 116 | -1% | +24% |
| space: code items | 2,019 | 2,944 | 2,019 | 3,008 | +2% | +49% |
| space: rows | 71,809 | 29,904 | 28,447 | 32,477 | +9% | +14% |
| space: graph in memory, MB | 20.3 | 8.1 | 6.3 | 8.8 | +8% | +39% |
| space: keyword index, MB | 4.9 | 7.3 | 4.9 | 7.3 | +0% | +47% |
| space: graph in a file, MB | 11.9 | 8.0 | 6.0 | 8.7 | +9% | +46% |
| space: peak live memory, parse to store, MB | 63.2 | 65.9 | 66.3 | 70.3 | +7% | +6% |
| space: all with vectors in memory, MB | 37.4 | 47.6 | 30.9 | 47.2 | -1% | +53% |
| space: all with vectors in a file, MB | 40.7 | 55.8 | 34.7 | 56.5 | +1% | +63% |
| space: items with a vector | 1,811 | 2,719 | 1,811 | 2,719 | +0% | +50% |
| peak live memory in parse, MB | 39.8 | 40.0 | 40.0 | 42.6 | +7% | +7% |
| live memory after parse, MB | 39.2 | 38.6 | 39.4 | 41.2 | +7% | +5% |
| peak live memory in link, MB | 63.2 | 65.9 | 66.3 | 70.3 | +7% | +6% |
| live memory after link, MB | 17.1 | 14.1 | 11.4 | 16.7 | +18% | +47% |
| peak live memory in store, MB | 37.3 | 26.1 | 19.0 | 30.7 | +18% | +62% |
| live memory after store, MB | 22.8 | 11.5 | 8.8 | 12.2 | +6% | +39% |
| index until search ready, ms | 13,010 | 22,098 | 10,018 | 21,192 | -4% | +112% |
| - collect items, ms | 2,038 | 1,755 | 117 | 1,788 | +2% | +1425% |
| - vectors, ms | 9,900 | 19,322 | 9,175 | 18,407 | -5% | +101% |
| - keyword index, ms | 321 | 431 | 144 | 374 | -13% | +159% |
| index, CPU ms | 14,300 | 22,990 | 10,786 | 22,086 | -4% | +105% |
| index: peak memory, MB | 155 | 210 | 149 | 224 | +7% | +50% |
| index: memory at rest, MB | 121 | 133 | 90.8 | 140 | +6% | +54% |
| edit until search is current, ms | 1,791 | 1,459 | 1,052 | 1,505 | +3% | +43% |
| - edit: scan, ms | 1,145 | 650 | 654 | 665 | +2% | +2% |
| question: lookup, ms | 1.3 | 0.968 | 1.3 | 1.0 | +3% | -21% |
| question: edges, ms | 29.1 | 9.2 | 26.4 | 9.6 | +4% | -64% |
| question: neighbours, small file, ms | 14.7 | 4.6 | 12.3 | 5.2 | +13% | -57% |
| question: neighbours, large file, ms | 38.4 | 7.5 | 14.6 | 7.6 | +1% | -48% |
| question: related types of 12 hits, ms | 2,062 | 890 | 7.1 | 5.2 | -99% | -28% |
| question: keyword search, ms | 0.676 | 1.3 | 0.726 | 1.1 | -13% | +52% |
| saved file, MB | 40.7 | 55.8 | 34.7 | 56.7 | +2% | +63% |

Tables that differ most: rows, kB in memory, bytes for each row

| | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 27036, 4350, 161 | - | 7240, 1166, 161 | - |
| `syntax_edge` | 4928, 978, 198 | 8946, 1774, 198 | 4900, 973, 199 | 9029, 1791, 198 |
| `macro_call` | - | 640, 545, 852 | - | 718, 582, 810 |
| `crate_ids` | - | 54, 497, 9202 | - | 54, 517, 9573 |
| `type_use_by_root` | - | - | 1563, 306, 196 | - |
| `type_use` | 1563, 317, 203 | 2401, 516, 215 | 1563, 306, 196 | 2748, 591, 215 |
| `attribute` | 1509, 277, 183 | 2907, 543, 187 | 1514, 279, 184 | 2985, 557, 187 |
| `type_contains_by_child` | - | - | 1436, 247, 172 | - |

Items with a vector, start: 1811, 1695 distinct texts, largest group 10, in groups over 64: 0

Made text, nomon: 533 calls, 346510 bytes, 529 distinct with 344835 bytes (saves 0%), largest group 2; 826 items, 471908 bytes, 626 distinct with 381692 bytes (saves 19%), largest group 5; 335303 bytes belong to items, 10979 to calls that made none; rows of texts in memory 417892 bytes, with each text once 486674

Items with a vector, nomon: 2719, 2448 distinct texts, largest group 10, in groups over 64: 0

Items with a vector, wren: 1811, 1695 distinct texts, largest group 10, in groups over 64: 0

Made text, merged: 611 calls, 358137 bytes, 606 distinct with 356304 bytes (saves 1%), largest group 2; 968 items, 487814 bytes, 708 distinct with 393117 bytes (saves 19%), largest group 30; 346501 bytes belong to items, 11408 to calls that made none; rows of texts in memory 440623 bytes, with each text once 518959

Items with a vector, merged: 2719, 2448 distinct texts, largest group 10, in groups over 64: 0

### `serde`

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| index until search ready, ms | 119 | 3,350 | 80.4 | 3,097 | -8% | +3754% |
| - collect items, ms | 4.5 | 621 | 3.9 | 594 | -4% | +14948% |
| - vectors, ms | 0.966 | 2,246 | 1.0 | 2,037 | -9% | +194870% |
| - keyword index, ms | 7.3 | 106 | 2.8 | 104 | -2% | +3629% |
| index, CPU ms | 218 | 3,614 | 165 | 3,304 | -9% | +1904% |
| index: peak memory, MB | 62.0 | 113 | 61.7 | 119 | +5% | +92% |
| index: memory at rest, MB | 44.5 | 68.2 | 39.8 | 69.1 | +1% | +73% |
| edit until search is current, ms | unseen | 4,742 | unseen | 4,504 | -5% | - |
| question: lookup, ms | 0.555 | 2.9 | 0.576 | 2.7 | -6% | +366% |
| question: edges, ms | 0.545 | 20.4 | 0.573 | 17.7 | -13% | +2997% |
| question: related types of 12 hits, ms | 25.0 | 1,637 | 3.1 | 5.4 | -100% | +74% |
| question: keyword search, ms | 0.009 | 0.194 | 0.017 | 0.190 | -2% | +1031% |
| saved file, MB | 2.4 | 14.4 | 0.098 | 15.1 | +5% | +15283% |
| - edit: scan, ms | - | 429 | - | 402 | -6% | - |
| question: neighbours, small file, ms | - | 11.5 | - | 11.1 | -3% | - |
| question: neighbours, large file, ms | - | 11.5 | - | 11.1 | -3% | - |
| space: code items | 6.0 | 795 | 6.0 | 795 | +0% | +13150% |
| space: rows | 16,223 | 24,115 | 33.0 | 26,318 | +9% | +79652% |
| space: graph in memory, MB | 3.7 | 5.4 | 0.108 | 5.9 | +8% | +5334% |
| space: keyword index, MB | 0.042 | 1.5 | 0.041 | 1.5 | +2% | +3598% |
| space: graph in a file, MB | 2.4 | 5.0 | 0.082 | 5.5 | +11% | +6665% |
| space: peak live memory, parse to store, MB | 16.6 | 34.1 | 17.1 | 36.2 | +6% | +112% |
| space: all with vectors in memory, MB | 3.8 | 13.4 | 0.220 | 11.9 | -11% | +5333% |
| space: all with vectors in a file, MB | 2.4 | 14.4 | 0.098 | 15.1 | +5% | +15300% |
| space: items with a vector | 4.0 | 790 | 4.0 | 790 | +0% | +19650% |
| peak live memory in parse, MB | 16.2 | 34.1 | 16.8 | 36.2 | +6% | +116% |
| live memory after parse, MB | 5.1 | 7.3 | 6.6 | 8.0 | +10% | +21% |
| peak live memory in link, MB | 8.2 | 15.4 | 11.2 | 17.3 | +12% | +54% |
| live memory after link, MB | 2.9 | 3.9 | 2.6 | 4.6 | +19% | +77% |
| peak live memory in store, MB | 6.9 | 14.8 | 2.9 | 19.4 | +31% | +565% |
| live memory after store, MB | 3.8 | 6.0 | 0.279 | 6.4 | +8% | +2192% |

Tables that differ most: rows, kB in memory, bytes for each row

| | start | nomon | wren | merged |
|---|---|---|---|---|
| `type_use` | - | 4090, 902, 220 | - | 4090, 901, 220 |
| `named_type` | 5139, 845, 164 | 3565, 564, 158 | - | 3565, 566, 159 |
| `crate_ids` | - | 43, 500, 11622 | - | 43, 453, 10536 |
| `type_contains` | 2657, 484, 182 | 2236, 435, 194 | - | 2236, 450, 201 |
| `type_user` | - | - | - | 2297, 444, 193 |
| `type_argument` | - | 2186, 405, 185 | - | 2186, 405, 185 |
| `type_relation` | - | 1508, 302, 200 | - | 1508, 301, 200 |
| `syntax_edge` | 5, 1, 119 | 1419, 291, 205 | 5, 1, 228 | 1419, 291, 205 |

Items with a vector, start: 4, 4 distinct texts, largest group 1, in groups over 64: 0

Made text, nomon: 474 calls, 95215 bytes, 64 distinct with 19566 bytes (saves 79%), largest group 8; 286 items, 66465 bytes, 83 distinct with 14109 bytes (saves 79%), largest group 8; 66164 bytes belong to items, 28400 to calls that made none; rows of texts in memory 158095 bytes, with each text once 92650

Items with a vector, nomon: 790, 497 distinct texts, largest group 33, in groups over 64: 0

Items with a vector, wren: 4, 4 distinct texts, largest group 1, in groups over 64: 0

Made text, merged: 474 calls, 100087 bytes, 64 distinct with 20196 bytes (saves 80%), largest group 8; 286 items, 71337 bytes, 83 distinct with 14739 bytes (saves 79%), largest group 8; 71036 bytes belong to items, 28400 to calls that made none; rows of texts in memory 163795 bytes, with each text once 93304

Items with a vector, merged: 790, 497 distinct texts, largest group 33, in groups over 64: 0

### `anstream`

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| index until search ready, ms | 360 | 929 | 244 | 478 | -49% | +96% |
| - collect items, ms | 81.5 | 124 | 16.8 | 107 | -14% | +536% |
| - vectors, ms | 202 | 205 | 177 | 167 | -19% | -6% |
| - keyword index, ms | 35.3 | 29.4 | 14.0 | 26.0 | -12% | +86% |
| index, CPU ms | 430 | 1,673 | 269 | 695 | -58% | +159% |
| index: peak memory, MB | 45.7 | 97.5 | 46.1 | 69.0 | -29% | +50% |
| index: memory at rest, MB | 40.8 | 50.4 | 41.4 | 48.0 | -5% | +16% |
| edit until search is current, ms | 173 | 611 | 99.7 | 274 | -55% | +175% |
| - edit: scan, ms | 68.9 | 520 | 37.0 | 181 | -65% | +391% |
| question: lookup, ms | 1.0 | 0.782 | 1.0 | 0.779 | -0% | -24% |
| question: edges, ms | 10.7 | 8.7 | 9.4 | 8.5 | -3% | -9% |
| question: neighbours, small file, ms | 5.8 | 4.8 | 4.6 | 4.8 | -1% | +3% |
| question: neighbours, large file, ms | 11.2 | 8.6 | 8.6 | 8.6 | +0% | -0% |
| question: related types of 12 hits, ms | 314 | 304 | 8.6 | 5.1 | -98% | -41% |
| question: keyword search, ms | 0.040 | 0.041 | 0.038 | 0.042 | +2% | +11% |
| saved file, MB | 2.4 | 2.4 | 2.5 | 2.8 | +17% | +11% |
| space: code items | 204 | 213 | 204 | 263 | +23% | +29% |
| space: rows | 5,100 | 3,601 | 5,788 | 5,380 | +49% | -7% |
| space: graph in memory, MB | 1.2 | 0.928 | 1.2 | 1.3 | +43% | +11% |
| space: keyword index, MB | 0.455 | 0.485 | 0.449 | 0.490 | +1% | +9% |
| space: graph in a file, MB | 0.913 | 0.868 | 1.1 | 1.3 | +45% | +18% |
| space: peak live memory, parse to store, MB | 2.5 | 42.0 | 2.6 | 19.6 | -53% | +639% |
| space: all with vectors in memory, MB | 2.8 | 2.6 | 2.8 | 3.1 | +15% | +8% |
| space: all with vectors in a file, MB | 2.4 | 2.4 | 2.5 | 2.8 | +17% | +12% |
| space: items with a vector | 192 | 201 | 192 | 201 | +0% | +5% |
| peak live memory in parse, MB | 2.5 | 38.2 | 2.5 | 19.6 | -49% | +682% |
| live memory after parse, MB | 0.837 | 0.868 | 0.978 | 1.3 | +45% | +28% |
| peak live memory in link, MB | 2.0 | 2.1 | 2.4 | 3.0 | +43% | +24% |
| live memory after link, MB | 0.731 | 0.685 | 0.743 | 0.888 | +30% | +19% |
| peak live memory in store, MB | 2.5 | 2.6 | 2.7 | 4.6 | +74% | +70% |
| live memory after store, MB | 1.5 | 1.2 | 1.5 | 1.7 | +36% | +12% |
| step: parse, ms | 7.4 | 481 | 8.1 | - | - | - |
| step: link, ms | 3.2 | 3.3 | 3.8 | - | - | - |
| step: store, ms | 20.6 | 15.5 | 18.7 | - | - | - |

Tables that differ most: rows, kB in memory, bytes for each row

| | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 1839, 295, 161 | - | 1491, 240, 161 | - |
| `type_use_by_root` | - | - | 549, 107, 195 | - |
| `crate_ids` | - | 46, 82, 1787 | - | 46, 105, 2275 |
| `type_user` | - | - | - | 405, 77, 191 |
| `type_use` | 546, 110, 202 | 549, 118, 215 | 549, 107, 195 | 813, 175, 215 |
| `type_contains_by_child` | - | - | 303, 52, 173 | - |
| `type_relation_by_target` | - | - | 241, 41, 169 | - |
| `macro_call` | - | 6, 12, 2061 | - | 72, 38, 532 |

Items with a vector, start: 192, 160 distinct texts, largest group 8, in groups over 64: 0

Made text, nomon: 6 calls, 10697 bytes, 6 distinct with 10697 bytes (saves 0%), largest group 1; 9 items, 6840 bytes, 9 distinct with 6840 bytes (saves 0%), largest group 1;  bytes belong to items,  to calls that made none; rows of texts in memory 11493 bytes, with each text once 12265

Items with a vector, nomon: 201, 169 distinct texts, largest group 8, in groups over 64: 0

Items with a vector, wren: 192, 160 distinct texts, largest group 8, in groups over 64: 0

Made text, merged: 72 calls, 19036 bytes, 72 distinct with 19036 bytes (saves 0%), largest group 1; 125 items, 18432 bytes, 79 distinct with 15398 bytes (saves 16%), largest group 16; 15149 bytes belong to items, 3881 to calls that made none; rows of texts in memory 28714 bytes, with each text once 38714

Items with a vector, merged: 201, 169 distinct texts, largest group 8, in groups over 64: 0

### `toml_edit`

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| index until search ready, ms | 4,489 | 4,016 | 2,778 | 3,444 | -14% | +24% |
| - collect items, ms | 1,213 | 602 | 56.2 | 596 | -1% | +961% |
| - vectors, ms | 3,010 | 2,739 | 2,557 | 2,477 | -10% | -3% |
| - keyword index, ms | 133 | 101 | 51.0 | 98.1 | -3% | +92% |
| index, CPU ms | 4,822 | 4,797 | 2,884 | 3,775 | -21% | +31% |
| index: peak memory, MB | 77.2 | 110 | 75.2 | 105 | -4% | +40% |
| index: memory at rest, MB | 63.3 | 69.8 | 62.7 | 69.0 | -1% | +10% |
| edit until search is current, ms | 619 | 892 | 290 | 551 | -38% | +90% |
| - edit: scan, ms | 281 | 602 | 139 | 291 | -52% | +109% |
| question: lookup, ms | 1.3 | 1.1 | 1.3 | 0.904 | -19% | -31% |
| question: edges, ms | 46.3 | 15.2 | 22.5 | 14.6 | -4% | -35% |
| question: neighbours, small file, ms | 34.4 | 10.7 | 12.6 | 9.4 | -11% | -25% |
| question: neighbours, large file, ms | 59.5 | 19.5 | 19.9 | 20.1 | +3% | +1% |
| question: related types of 12 hits, ms | 1,217 | 1,137 | 18.0 | 6.8 | -99% | -62% |
| question: keyword search, ms | 0.208 | 0.202 | 0.192 | 0.181 | -11% | -6% |
| saved file, MB | 15.9 | 15.4 | 16.3 | 16.2 | +5% | -1% |
| space: code items | 921 | 933 | 921 | 996 | +7% | +8% |
| space: rows | 27,410 | 17,830 | 28,269 | 21,239 | +19% | -25% |
| space: graph in memory, MB | 5.8 | 4.1 | 5.4 | 4.8 | +18% | -11% |
| space: keyword index, MB | 1.6 | 1.7 | 1.6 | 1.7 | +0% | +9% |
| space: graph in a file, MB | 4.6 | 3.9 | 5.0 | 4.6 | +20% | -7% |
| space: peak live memory, parse to store, MB | 12.1 | 48.3 | 11.9 | 23.9 | -51% | +101% |
| space: all with vectors in memory, MB | 14.7 | 14.5 | 14.7 | 14.2 | -2% | -3% |
| space: all with vectors in a file, MB | 15.9 | 15.4 | 16.3 | 16.2 | +5% | -1% |
| space: items with a vector | 890 | 902 | 890 | 902 | +0% | +1% |
| peak live memory in parse, MB | 7.0 | 44.2 | 7.9 | 23.9 | -46% | +202% |
| live memory after parse, MB | 4.0 | 4.3 | 5.1 | 5.1 | +19% | -0% |
| peak live memory in link, MB | 9.3 | 10.7 | 11.9 | 13.0 | +21% | +10% |
| live memory after link, MB | 3.5 | 3.3 | 3.6 | 4.2 | +28% | +17% |
| peak live memory in store, MB | 12.3 | 11.7 | 12.0 | 17.5 | +50% | +46% |
| live memory after store, MB | 6.7 | 5.1 | 6.4 | 5.8 | +15% | -8% |
| step: parse, ms | 31.9 | 587 | 32.0 | - | - | - |
| step: link, ms | 15.1 | 16.5 | 15.9 | - | - | - |
| step: store, ms | 72.4 | 56.1 | 64.4 | - | - | - |

Tables that differ most: rows, kB in memory, bytes for each row

| | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 9588, 1543, 161 | - | 6977, 1123, 161 | - |
| `type_use_by_root` | - | - | 2270, 444, 196 | - |
| `crate_ids` | - | 46, 366, 7965 | - | 46, 375, 8156 |
| `type_user` | - | - | - | 1830, 351, 192 |
| `type_contains_by_child` | - | - | 1867, 322, 172 | - |
| `type_relation_by_target` | - | - | 1430, 240, 168 | - |
| `param` | 175, 33, 189 | 1022, 193, 188 | 175, 33, 189 | 1115, 210, 188 |
| `type_argument` | - | 830, 154, 186 | - | 845, 157, 185 |

Items with a vector, start: 890, 813 distinct texts, largest group 5, in groups over 64: 0

Made text, nomon: 14 calls, 3641 bytes, 14 distinct with 3641 bytes (saves 0%), largest group 1; 12 items, 2771 bytes, 12 distinct with 2771 bytes (saves 0%), largest group 1;  bytes belong to items,  to calls that made none; rows of texts in memory 5307 bytes, with each text once 6927

Items with a vector, nomon: 902, 825 distinct texts, largest group 5, in groups over 64: 0

Items with a vector, wren: 890, 813 distinct texts, largest group 5, in groups over 64: 0

Made text, merged: 88 calls, 13365 bytes, 88 distinct with 13365 bytes (saves 0%), largest group 1; 149 items, 16828 bytes, 93 distinct with 12996 bytes (saves 23%), largest group 17; 12475 bytes belong to items, 890 to calls that made none; rows of texts in memory 25969 bytes, with each text once 36481

Items with a vector, merged: 902, 825 distinct texts, largest group 5, in groups over 64: 0

### `objc2-quartz-core`

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| index until search ready, ms | 633 | 15,966 | 414 | 15,043 | -6% | +3535% |
| - collect items, ms | 187 | 2,302 | 20.3 | 2,186 | -5% | +10681% |
| - vectors, ms | 340 | 9,799 | 332 | 8,848 | -10% | +2562% |
| - keyword index, ms | 51.5 | 570 | 16.5 | 526 | -8% | +3089% |
| index, CPU ms | 732 | 19,912 | 450 | 18,482 | -7% | +4006% |
| index: peak memory, MB | 49.9 | 274 | 49.3 | 281 | +2% | +469% |
| index: memory at rest, MB | 43.0 | 117 | 42.9 | 122 | +4% | +184% |
| edit until search is current, ms | 160 | 4,113 | 79.9 | 3,846 | -6% | +4714% |
| - edit: scan, ms | 76.4 | 3,364 | 44.7 | 3,225 | -4% | +7109% |
| question: lookup, ms | 1.0 | 0.862 | 1.1 | 0.728 | -16% | -36% |
| question: edges, ms | 14.8 | 9.9 | 13.7 | 9.0 | -10% | -35% |
| question: neighbours, small file, ms | 7.6 | 5.1 | 6.5 | 4.9 | -4% | -25% |
| question: related types of 12 hits, ms | 195 | 2,021 | 5.2 | 5.4 | -100% | +4% |
| question: keyword search, ms | 0.039 | 0.144 | 0.043 | 0.130 | -10% | +203% |
| saved file, MB | 3.6 | 46.7 | 3.7 | 48.9 | +5% | +1237% |
| space: code items | 295 | 1,781 | 295 | 1,811 | +2% | +514% |
| space: rows | 5,559 | 39,672 | 5,771 | 42,513 | +7% | +637% |
| space: graph in memory, MB | 1.6 | 17.0 | 1.3 | 17.9 | +5% | +1272% |
| space: keyword index, MB | 0.417 | 3.0 | 0.413 | 3.1 | +2% | +643% |
| space: graph in a file, MB | 1.1 | 17.3 | 1.2 | 18.3 | +6% | +1432% |
| space: peak live memory, parse to store, MB | 4.0 | 70.0 | 3.9 | 74.4 | +6% | +1809% |
| space: all with vectors in memory, MB | 4.0 | 35.8 | 3.6 | 41.3 | +15% | +1033% |
| space: all with vectors in a file, MB | 3.6 | 46.7 | 3.7 | 48.9 | +5% | +1238% |
| space: items with a vector | 264 | 1,750 | 264 | 1,750 | +0% | +563% |
| peak live memory in parse, MB | 2.6 | 70.0 | 3.0 | 74.4 | +6% | +2376% |
| live memory after parse, MB | 1.3 | 17.2 | 1.0 | 18.3 | +7% | +1658% |
| peak live memory in link, MB | 3.3 | 47.6 | 3.1 | 50.6 | +6% | +1512% |
| live memory after link, MB | 1.6 | 15.4 | 1.3 | 16.3 | +6% | +1143% |
| peak live memory in store, MB | 4.2 | 49.4 | 4.1 | 54.3 | +10% | +1236% |
| live memory after store, MB | 2.4 | 18.3 | 2.1 | 19.2 | +5% | +831% |
| step: parse, ms | 9.9 | 2,918 | 11.2 | - | - | - |
| step: link, ms | 10.2 | 46.6 | 10.5 | - | - | - |
| step: store, ms | 24.1 | 154 | 17.9 | - | - | - |

Tables that differ most: rows, kB in memory, bytes for each row

| | start | nomon | wren | merged |
|---|---|---|---|---|
| `macro_call` | - | 8433, 9633, 1142 | - | 8473, 9843, 1162 |
| `type_use` | 513, 102, 199 | 4797, 1028, 214 | 513, 99, 193 | 4965, 1063, 214 |
| `crate_ids` | - | 43, 856, 19900 | - | 43, 822, 19119 |
| `named_type` | 398, 67, 168 | 4025, 648, 161 | 389, 66, 169 | 4127, 667, 162 |
| `method` | 44, 16, 360 | 1209, 542, 448 | 44, 18, 418 | 1239, 613, 495 |
| `type_user` | - | - | - | 2736, 523, 191 |
| `syntax_edge` | 1655, 328, 198 | 3932, 799, 203 | 1655, 329, 199 | 4002, 814, 203 |
| `type_relation` | 88, 17, 194 | 2421, 477, 197 | 81, 17, 210 | 2495, 491, 197 |

Items with a vector, start: 264, 223 distinct texts, largest group 29, in groups over 64: 0

Made text, nomon: 6693 calls, 7266069 bytes, 5675 distinct with 6744854 bytes (saves 7%), largest group 18; 2041 items, 801298 bytes, 1332 distinct with 656087 bytes (saves 18%), largest group 45; 628217 bytes belong to items, 6567348 to calls that made none; rows of texts in memory 8168308 bytes, with each text once 8406538

Items with a vector, nomon: 1750, 1000 distinct texts, largest group 45, in groups over 64: 0

Items with a vector, wren: 264, 223 distinct texts, largest group 29, in groups over 64: 0

Made text, merged: 6733 calls, 7321965 bytes, 5715 distinct with 6792668 bytes (saves 7%), largest group 18; 2111 items, 821612 bytes, 1378 distinct with 672640 bytes (saves 18%), largest group 45; 642887 bytes belong to items, 6607540 to calls that made none; rows of texts in memory 8229748 bytes, with each text once 8464788

Items with a vector, merged: 1750, 1000 distinct texts, largest group 45, in groups over 64: 0

### `ash`

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| step: parse, ms | 1,478 | 616 | 535 | 949 | +54% | +77% |
| step: link, ms | 257 | 313 | 286 | 484 | +55% | +70% |
| step: store, ms | 1,151 | 1,389 | 1,495 | 2,937 | +111% | +97% |
| peak live memory in parse, MB | 156 | 136 | 136 | 145 | +7% | +7% |
| live memory after parse, MB | 46.1 | 53.0 | 52.6 | 88.8 | +67% | +69% |
| peak live memory in link, MB | 127 | 157 | 151 | 255 | +62% | +69% |
| live memory after link, MB | 46.9 | 50.2 | 47.3 | 82.7 | +65% | +75% |
| peak live memory in store, MB | 177 | 226 | 197 | 427 | +89% | +117% |
| live memory after store, MB | 95.6 | 92.9 | 99.8 | 136 | +47% | +36% |
| space: code items | 16,056 | 19,795 | 16,056 | 24,446 | +23% | +52% |
| space: rows | 402,264 | 361,582 | 465,965 | 545,781 | +51% | +17% |
| space: graph in memory, MB | 84.9 | 81.3 | 89.2 | 122 | +50% | +37% |
| space: keyword index, MB | 28.3 | 31.3 | 28.3 | 31.3 | -0% | +11% |
| space: graph in a file, MB | 68.8 | 76.8 | 82.1 | 118 | +53% | +43% |
| space: peak live memory, parse to store, MB | 177 | 226 | 197 | 427 | +89% | +117% |
| index without vectors, ms | 2,928 | 2,458 | 2,674 | 4,025 | +64% | +51% |
| - keyword index, ms | 9,862 | 12,839 | 1,211 | 18,152 | +41% | +1399% |
| index: peak memory, MB | 413 | 493 | 462 | 704 | +43% | +52% |
| index: memory at rest, MB | 170 | 176 | 198 | 249 | +41% | +26% |
| edit until search is current, ms | 15,953 | 16,033 | 4,527 | 23,938 | +49% | +429% |
| - edit: scan, ms | 5,262 | 3,471 | 3,333 | 5,653 | +63% | +70% |
| question: lookup, ms | 1.5 | 0.830 | 1.7 | 0.914 | +10% | -47% |
| question: edges, ms | 408 | 9.3 | 315 | 11.3 | +21% | -96% |
| question: neighbours, small file, ms | 255 | 5.2 | 123 | 6.3 | +23% | -95% |
| question: neighbours, large file, ms | 1,666 | 285 | 360 | 437 | +53% | +21% |
| question: related types of 12 hits, ms | 26,170 | 39,064 | 66.4 | 22.8 | -100% | -66% |
| question: keyword search, ms | 2.9 | 2.6 | 2.8 | 2.9 | +13% | +4% |
| saved file without vectors, MB | 68.8 | 76.8 | 82.1 | 118 | +53% | +43% |

Tables that differ most: rows, kB in memory, bytes for each row

| | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 136698, 22001, 161 | - | 108795, 17510, 161 | - |
| `type_user` | - | - | - | 56058, 10705, 191 |
| `type_use_by_root` | - | - | 47226, 9159, 194 | - |
| `crate_ids` | - | 51, 6852, 134345 | - | 51, 9119, 178803 |
| `type_use` | 47226, 9487, 201 | 58037, 12371, 213 | 47226, 9159, 194 | 83024, 17699, 213 |
| `type_relation_by_target` | - | - | 26542, 4452, 168 | - |
| `param` | 26, 4, 161 | 16227, 3117, 192 | 26, 5, 182 | 23144, 4414, 191 |
| `type_relation` | 29040, 5719, 197 | 37326, 7352, 197 | 26542, 5228, 197 | 48874, 9627, 197 |

Made text, nomon: 238 calls, 523950 bytes, 238 distinct with 523950 bytes (saves 0%), largest group 1; 5646 items, 838755 bytes, 2034 distinct with 513792 bytes (saves 39%), largest group 752;  bytes belong to items,  to calls that made none; rows of texts in memory 556282 bytes, with each text once 586492

Made text, merged: 6750 calls, 1431376 bytes, 6428 distinct with 1393844 bytes (saves 3%), largest group 117; 16809 items, 2071368 bytes, 8231 distinct with 1384207 bytes (saves 33%), largest group 1829; 1415905 bytes belong to items, 0 to calls that made none; rows of texts in memory 2336460 bytes, with each text once 3153575

### `ploke`

| | start | nomon | wren | merged | merged to nomon | merged to wren |
|---|---|---|---|---|---|---|
| index without vectors, ms | 56,300 | 5,264 | 10,087 | 12,632 | +140% | +25% |
| - keyword index, ms | 5,957 | 5,202 | 2,847 | 5,486 | +5% | +93% |
| index: peak memory, MB | 694 | 454 | 454 | 703 | +55% | +55% |
| index: memory at rest, MB | 270 | 235 | 242 | 345 | +46% | +42% |
| edit until search is current, ms | 9,137 | 5,285 | 3,353 | 5,747 | +9% | +71% |
| - edit: scan, ms | 3,263 | 13.8 | 340 | 16.5 | +19% | -95% |
| edit in the largest crate until search is current, ms | 11,990 | 7,716 | 6,560 | 10,715 | +39% | +63% |
| - edit in the largest crate: scan, ms | 5,854 | 2,796 | 3,735 | 5,003 | +79% | +34% |
| question: lookup, ms | 4.0 | 1.5 | 4.1 | 1.5 | +4% | -63% |
| question: edges, ms | 709 | 11.7 | 660 | 13.6 | +16% | -98% |
| question: neighbours, small file, ms | 342 | 5.3 | 283 | 5.8 | +10% | -98% |
| question: neighbours, large file, ms | 379 | 30.8 | 306 | 35.6 | +16% | -88% |
| question: related types of 12 hits, ms | 34,004 | 42,212 | 21.8 | 8.8 | -100% | -60% |
| question: keyword search, ms | 3.7 | 3.8 | 3.5 | 3.7 | -2% | +7% |
| saved file without vectors, MB | 139 | 148 | 160 | 231 | +56% | +44% |
| space: code items | 25,700 | 29,810 | 25,700 | 40,567 | +36% | +58% |
| space: rows | 733,637 | 608,053 | 835,354 | 985,619 | +62% | +18% |
| space: graph in memory, MB | 168 | 141 | 155 | 220 | +56% | +42% |
| space: keyword index, MB | 80.1 | 92.7 | 80.1 | 93.4 | +1% | +17% |
| space: graph in a file, MB | 139 | 148 | 160 | 231 | +56% | +44% |
| space: peak live memory, parse to store, MB | 349 | 268 | 276 | 472 | +76% | +71% |

Tables that differ most: rows, kB in memory, bytes for each row

| | start | nomon | wren | merged |
|---|---|---|---|---|
| `id_crate` | 235551, 37913, 161 | - | 210266, 33841, 161 | - |
| `crate_ids` | - | 983, 11543, 11743 | - | 1034, 17137, 16574 |
| `type_use` | 63772, 12900, 202 | 73808, 15827, 214 | 63805, 12461, 195 | 130992, 28031, 214 |
| `type_user` | - | - | - | 69839, 13348, 191 |
| `type_use_by_root` | - | - | 63805, 12461, 195 | - |
| `macro_call` | - | 1004, 3735, 3720 | - | 18853, 10965, 582 |
| `type_contains_by_child` | - | - | 41919, 7228, 172 | - |
| `named_type` | 75419, 12544, 166 | 79795, 12742, 160 | 69306, 11526, 166 | 115901, 18682, 161 |

Made text, nomon: 939 calls, 3457705 bytes, 934 distinct with 3457035 bytes (saves 0%), largest group 6; 5109 items, 4040820 bytes, 3251 distinct with 3704198 bytes (saves 8%), largest group 76; 3094188 bytes belong to items, 297468 to calls that made none; rows of texts in memory 3584660 bytes, with each text once 3707332

Made text, merged: 14832 calls, 5955778 bytes, 13653 distinct with 5806857 bytes (saves 3%), largest group 15; 29649 items, 7004428 bytes, 16044 distinct with 5778338 bytes (saves 18%), largest group 3743; 5110442 bytes belong to items, 778297 to calls that made none; rows of texts in memory 7943639 bytes, with each text once 9615583
