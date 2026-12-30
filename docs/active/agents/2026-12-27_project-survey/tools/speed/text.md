# Time and memory: start, nomon, wren, merged

Lane `speed` of [MERGE.md](MERGE.md). The tables below the text are made by [`tools/speed`](tools/speed/table.pl); do not edit them here,
edit `tools/speed/text.md` and run step 4.

@@STATE@@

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
