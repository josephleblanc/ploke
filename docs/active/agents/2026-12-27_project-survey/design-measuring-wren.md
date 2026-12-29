# Performance tracking for ploke: proposal

I read code and git history only. Nothing was built, and nothing under `origin/nomon/*` was opened. "Proved" means I saw it in a command's output or in history. Everything else is read. All paths are under `/home/dev/ploke` unless they start with `cozo` (0.7.6, in the cargo cache).

## Summary

- One fixed measuring program, kept outside the measured commits, is compiled against each of the two commits. Both run in turns on the same machine.
- Counts are taken at the two borders ploke cannot go around: the Cozo library and the file system. So the counts also work for old commits, and new code cannot forget to count.
- Times are compared only within one run. Counts can be compared across days and machines.

## 1. Designs

### What others do

**rustc-perf**
- An outside collector runs fixed benchmark crates against different compilers. Scenarios are full, incremental unchanged and incremental after a patch.
- Instruction counts are the default metric, because they vary least.
- A change is significant if it is an outlier against that benchmark's own history.
- Fits: the outside collector, fixed inputs, the scenario "patched".
- Does not fit: instruction counts. The build machine has no hardware counters: `/sys/bus/event_source/devices` lists only `breakpoint`, `msr` and `software`, and `perf` and `valgrind` are missing (proved). There is also no history of noise to compare with.

**rust-analyzer**
- `cargo xtask metrics` builds the current commit, runs `analysis-stats` on itself and on pinned projects, and writes one JSON file with host and revision.
- Fits: one xtask command, pinned inputs, a small file of named numbers.
- Does not fit: it measures one commit. Comparing means comparing files made at different times.

### A. Measuring code inside each commit (rust-analyzer's way, and `profile-ingest` today)
Loses:
- Commits from before the tool cannot be measured, so the regression of 2026-12-28 cannot be shown.
- A change to the tool looks like a change to ploke.
- Times come from different hours on a noisy machine.

### B. Criterion benches (four crates have some)
Loses:
- They give time only, for single functions. No counts, no app rescan, no comparison of two commits.
- `[profile.bench]` in `Cargo.toml` uses thin LTO and one codegen unit. The app's release build does not, so they measure another program.
- They existed on 2026-12-28 and showed nothing.

### C. Counters written into ploke
Loses:
- `Database` derefs to `cozo::Db` (`crates/ploke-db/src/database.rs:250`), and about 180 lines call `.run_script` directly. A wrapper would miss calls without saying so.
- Old commits have no counters.

### D. Outside driver, counts at the borders (chosen)
Cost: a 20 to 30 line patch to a private copy of Cozo, and a driver that must follow changes of ploke's API.

## 2. The chosen design

### Commands

```
cargo xtask perf compare <A> [<B>]   # B defaults to ".", the files as they are now
    --counts                         # counts and growth only; also valid on a busy machine
    --only index|rescan|lookup       --input <name>
cargo xtask perf log                 # counts of saved commits, no times
cargo xtask perf reference [<input>] # rustc and rust-analyzer, saved once
cargo xtask perf tests [<crate>..] [--against <file>]
```

`--counts` is meant for every task. The full run is for merges and speed work.

### Building two commits

Everything is in `~/.cache/ploke-perf/{src,driver,cozo,build,bin,inputs}`. It must be outside the checkout: discovery looks for a workspace in all parent folders (`crates/ingest/syn_parser/src/discovery/mod.rs`, before line 248), so an input inside the checkout would find ploke's own.

1. `src` is one shared clone. A is checked out and built, then B in the **same folder**. One folder avoids the known fault that two checkouts with one `target` take each other's build as fresh (`RUN-2026-12-28.md`). As a guard, the tool reads `--message-format=json` and fails if a package whose source differs was reported fresh.
2. `driver` is its own workspace with path dependencies on `src/crates/...`. The tool writes its manifest and copies `[patch]` and `[profile]` from the commit's root manifest. It starts from the commit's `Cargo.lock` and builds with `--release --offline`. The measured checkout is not changed.
3. `cozo` is a copy of the cached source plus our patch, used through `[patch.crates-io]`. No new package. If a commit locks another Cozo version, the tool stops.
4. Finished binaries are kept in `bin` by commit and driver hash. The tool stops below 4 GB of free disk. I have not measured the size of the build.

If the driver does not compile for a commit, the result is "cannot be measured", with the compiler's error. When ploke's API changes, the old version of the one file that calls ploke is kept and chosen by ancestry.

**Commits have to reach the build machine first.** Its clone knows only `main` (proved, section 6). The tool looks a commit up and otherwise prints the `git fetch` to run. For an unpushed commit, a bundle inside the checkout works.

### Actions, and the functions called

The driver builds an `AppState` as `build_state` does in `crates/ploke-tui/tests/integration/search_after_indexing.rs:157`: real database, IO, keyword index and indexer, with `EmbeddingProcessor::new_mock()`. No network.

| Action of a user | Call |
|---|---|
| Index a crate | `index_workspace(.., needs_parse = true)`, `crates/ploke-tui/src/app_state/handlers/indexing.rs:53` |
| Edit, until the tool answers | Write the edit, then `scan_paths_for_change_for_test`, `app_state/database.rs:1326`. It only calls `scan_paths_for_change` (`:1497`), which the app reaches through `rag/editing.rs:692` and `handlers/db.rs:198` |
| The same edit, until search is current | Take the `ReIndex` event that the scan sent and call `index_target(.., false)`, `handlers/indexing.rs:228`, as `app/events.rs:253` and `dispatcher.rs:200` do |
| Look up an item | `CodeItemLookup::execute`, `tools/code_item_lookup.rs:137` |
| Edges and neighbours | `CodeItemEdges::execute`, `tools/get_code_edges.rs:148` |
| Search | `RequestCodeContextGat::execute`, `tools/request_code_context.rs:198` |

`test_harness` is a default feature of `ploke-tui`, so the `_for_test` function is in the real app too. These names and signatures exist at `859bac6bd^`, `859bac6bd`, `2b7c5b301` and today (proved by grep, not compiled).

**Parts** come from the same run, not from a second call. A small `tracing` layer listens to these spans only:

| Part | From |
|---|---|
| Check whether anything changed | start of the scan to the start of `try_run_phases_and_merge_with_target` (`syn_parser/src/lib.rs:336`) |
| Discover | `run_discovery_phase_with_target` (`discovery/mod.rs:49`) |
| Parse | `analyze_files_parallel` (`parser/visitor/mod.rs:1291`) |
| Merge and link imports | `merge_targets` (`parser/graph/parsed_graph.rs:292`) |
| Link types | `resolve_types_of_trees` (`type_resolution_v2.rs:1794`). It runs inside storing (`transform/mod.rs:166`) and has no span. One `#[instrument(skip_all)]` separates it; older commits show it as part of "store" |
| Store | the rest, until `store_crate` is done |
| Search index | `index_target` |

The driver fails if an action did not do its work: the scan must return exactly the edited files, and a lookup must find its item. It also prints rows per table and a hash of each answer. If A and B store or answer differently, that is the first line of the report.

### Counts

| Count | Source |
|---|---|
| Databases opened | `Db::new`, `cozo/src/runtime/db.rs:254` |
| Scripts run | `do_run_script` (`:879`) and the query arm of `run_multi_transaction` (`:286`) |
| Bulk imports | `import_relations` (`:468`) |
| Rows visited | `get`, `exists` and the scan iterators in `cozo/src/storage/mem.rs` (`:87`, `:148`, `:179` to `:269`, `:357` to `:488`). Counted inside the loops, so skipped old versions of a row count too |
| Rows written | the loop in `commit` (`mem.rs:158`) and `batch_put` (`:65`) |
| Files opened, and how often each | `inotify` on the input's folders, through `libc`, which is already a dependency |
| Bytes read | `rchar` in `/proc/self/io` |
| Heap: bytes and number of allocations, peak and live bytes | a counting `#[global_allocator]` in the driver |

- The counts run is separate from the timed runs, and counting is switched off while timing. Allocated bytes stand in for instruction counts.
- Each count is taken in two processes. If they differ, the report shows the range and says "varies". Expected for everything after embedding: Cozo's vector index draws random levels (`cozo/src/runtime/hnsw.rs:46`).
- I have not tried `inotify` on this machine's overlay file system. Step 1 tests it with a known number of reads. An overflow of its queue is an error.

### Memory

- Peak: `VmHWM`, reset before each action through `/proc/self/clear_refs`.
- Resting: `VmRSS` after `malloc_trim`, with the database still open, next to the exact live heap bytes.

### Time and noise

- Each round runs A, B and A again (A′), one new process each, in alternating order. The first round is dropped; ten count.
- Wall time and process CPU time are both shown. CPU time suffers less from neighbours.
- A round is repeated if `steal` in `/proc/stat` is above 2%. If the load is high at the start, times are refused and only counts are given.
- The result is the median of B/A per round. The **limit** is the largest |A′/A − 1| after dropping the worst round, and at least 3%. It replaces the history that rustc-perf has.
- "Slower" or "faster" needs a median beyond the limit, at least 9 of 10 rounds in the same direction, and the same result in a second set of rounds.
- Otherwise it says "no change seen; less than X% would not show". The limit is always printed.
- For counts that do not vary, any difference is a change.

### Inputs and growth

- **Real:** `semver-1.0.27` (3,043 lines), `hyper-1.7.0` (21,139), `petgraph-0.8.3` (41,143), `syn-2.0.100` (64,295), `tokio-1.52.3` (136,703), copied from the cargo cache and checked by hash. The edit changes one line in the body of a named function.
- **Generated**, one axis at a time from a base of 200 files:

| Axis | Values |
|---|---|
| Files in the crate | 50, 100, 200, 400 |
| Functions edited | 1, 10, 100 |
| Other crates in the database | 0, 1, 3 |
| Edits made before this one | 0, 20 |

The generated files use glob imports, traits, impls and generics, because the slow linking of F83 came from glob imports and name lookups. The last two axes matter because a rescan reads whole tables, and tables keep old rows.

Growth is the factor for the last doubling, where fixed costs weigh least. For the crate axis: up to 1.1 "does not grow", up to 2.2 "grows with the crate" (n log n stays below that), above that "worse than linear". Times get a label only if the factor is clear of the limit.

### Report

The total for one action comes first, then the parts:

```
Edit one line in petgraph            A       B     change
  until the tool answers             ..      ..    slower / no change seen (< x %)
  until search is current            ..      ..
  databases opened / scripts run     ..      ..
  rows visited / written             ..      ..
  files opened (times each)          ..      ..
  peak / resting memory              ..      ..
  grows with: edit .. crate .. other crates .. earlier edits ..
  parts: check, discover, parse, merge, link types, store, search index
```

Results go to `xtask/perf/results/<commit>.json`, tracked by git and small. They hold counts, times, driver hash, input hashes, machine, `rustc` version and profile. `perf log` shows counts only and marks where the driver changed. The folder must not be git-ignored: ignored files do not seem to come back from the build machine (`tests/backup_dbs/local` exists there and not here).

### rustc and rust-analyzer

Saved once per input and tool version, on the same machine.

| ploke | Compared with | Fair? |
|---|---|---|
| Index without search index | `cargo check` of the crate, dependencies already built | One way only. rustc also expands macros and checks types and borrows, so being slower is bad and being faster proves little |
| Edit, until the tool answers | `cargo check` after the same edit | Same limit |
| Discover to link types | `rust-analyzer analysis-stats`: load and item collection, with inference, lowering, MIR, sysroot, build scripts and proc macros off | Closest pair. Compare CPU time as well, since ploke parses on all cores |
| Resting memory | Peak of that `analysis-stats` run | Rough |
| Lookups; rust-analyzer after an edit | nothing | Not reachable from its command line |

`compare_rustc.rs` already prepares a package without its test dependencies (`without_test_packages`). rust-analyzer is not installed on the build machine (proved). It needs one `rustup component add`: **a decision for you or the owner.**

### Time per test suite

`perf tests` runs `cargo test --no-fail-fast` and reads cargo's `Running ...` lines and libtest's `finished in ...s`. Stable output, no flags. It saves seconds and the number of tests per suite. A difference is named from 20% and 1 s upwards. Compile time is not included.

## 3. What it cannot see, and how it can mislead

- **Real embedding.** The mock costs almost nothing. In use, the model call may outweigh everything here.
- **The step from the `ReIndex` event to `index_target`** is copied from the app. If `app/events.rs:253` changes, the driver does not notice.
- **The app's own logging and drawing** are off. An expensive log line does not show.
- **Joins inside Cozo's temporary storage** are not counted. They show in time and allocated bytes only.
- **Equal counts do not mean equal speed**, and more rows can be right: a commit that finds more items costs more. So read the "stores differently" line first.
- **Cold disk.** Files are in the page cache.
- **Small slowdowns.** Several of 2% each stay below the limit. Compare with an older commit now and then.
- **Generated code is regular.** Growth seen there can differ from real crates, so both are shown.
- **Times from two reports must not be compared**, and the tool never does.

## 4. How to prove that it works

**Known changes from the history**

| Compare | Must show |
|---|---|
| `859bac6bd^` with `859bac6bd` | Rescan opens one database more. Slower: 6.8 s to 13.0 s for `ploke-db` in a debug build, says the log |
| `2b7c5b301^` with `2b7c5b301` | Databases opened in a rescan: 1 to 0. Scripts run: from growing with the crate to not growing |
| `ba8cb4b65^` with `ba8cb4b65` | Linking goes from worse than linear to linear on the generated crate; `syn` much faster (32 s to 1.7 s, debug) |
| `856b1cd99^` with `856b1cd99` | Lookup by path visits far fewer rows (99 ms to 1.4 ms, release) |

**Deliberate faults**, applied to `src` and removed again

| Fault | Must show |
|---|---|
| Commit against itself, ten times | No change, each time |
| One more `Db::new` while storing | Databases +1, nothing else |
| Each file read once more | Files opened, exactly |
| A sleep of twice the limit in parsing | Time of that part only, counts equal |
| A nested loop over all items in merging | "Worse than linear", even if the small input looks the same |
| A parsed graph that is kept | Resting memory |
| The edit is not written | The driver fails |
| The source changes, the binary is not rebuilt | The build guard fails |

## 5. Steps, one commit each

| # | Content | Files |
|---|---|---|
| 1 | Cozo patch, counters, driver with "index", test of every counter against known numbers | `xtask/perf/cozo-counts.patch`, `xtask/perf/driver/**`, `xtask/src/perf/{mod,build}.rs`, `xtask/src/main.rs` |
| 2 | Rescan until the answer and until search is current; `compare --counts` for two commits; the first two known changes | `driver/src/app.rs`, `xtask/src/perf/compare.rs` |
| 3 | Generated inputs, four axes, growth; `ba8cb4b65` | `xtask/src/perf/{inputs,growth}.rs` |
| 4 | Lookups and search, hash of answers; `856b1cd99` | `driver/src/app.rs` |
| 5 | Times, A/B/A′, memory, the fault table | `xtask/src/perf/{time,report}.rs` |
| 6 | Span on type linking, the only change to ploke | `crates/ingest/syn_parser/src/resolve/type_resolution_v2.rs` |
| 7 | Saved results, `perf log`, first baseline | `xtask/perf/results/` |
| 8 | Test suites | `xtask/src/perf/tests.rs` |
| 9 | References | `xtask/src/perf/reference.rs`, `xtask/src/compare_rustc.rs` (share the package copy) |
| 10 | Documentation and the rule for tasks | `xtask/README.md`, `RUN.md` |

After step 2 the regression that started this is visible. `profile-ingest` would then be a second, weaker tool; removing it is your decision.

**Main risks**
- The driver may need small changes for older commits.
- Building the vector index for `tokio` with mock vectors may be slow. If so, that input stops before the search index, and the report says so.

## 6. Problems noticed

**The present profiler**
1. `xtask/src/profile_ingest.rs:1035` saves the commit from `git rev-parse HEAD`. On the build machine HEAD is `main` at `b76a0246f`, while the files are those of `wren/run`. So results made there name the wrong commit. *HEAD proved; the effect read.*
2. `:931` stores through `transform_parsed_graph`. The app uses `Database::store_crate` (`crates/ploke-db/src/store_crate.rs:22`), which also retracts search rows. *Read.*
3. `:160` adds the embedding stage by itself if `OPENROUTER_API_KEY` is set, so a profile run can make paid network calls unasked. *Read.*
4. `:1256` saves neither debug or release nor uncommitted changes. The `cargo xtask` alias builds debug. *Read.*

**Costs in ploke**
5. A rescan opens every source file three times: to check for changes (`app_state/database.rs:1373`, through `discovery/mod.rs:248`), again in the second discovery inside the parse, then to parse (`parser/visitor/mod.rs:855`). *Read.*
6. After every edit, keyword search is rebuilt for the whole graph: `crates/ingest/ploke-embed/src/indexer/mod.rs:687` reads the code of all items, and `bm25_service.rs:94` rebuilds the index. **This is work for the whole graph after a one-line edit, and it is still there.** *Read; its share of the time is unknown.*
7. A rescan reads every table in full, including rows of other loaded crates (`crates/ingest/ploke-transform/src/transform/replace_crate.rs:332`). The comment explains why, but the cost grows with the whole workspace. *Read.*
8. Rescans add retracted and new versions of rows, and I found nothing that removes old ones. Scans may get slower with each edit. *Read, not measured.*
9. The rescan parses and stores inside an `async fn` without `spawn_blocking` (`app_state/database.rs:1391`), so it holds a runtime thread for that time. *Read.*
10. Embeddings are retracted through `import_relations`, which updates ordinary indices only (`cozo/src/runtime/db.rs:468`), not the vector index. Old entries may stay in it. *Read; whether search returns them is not checked.*

### Critical Files for Implementation
- /home/dev/ploke/crates/ploke-tui/src/app_state/database.rs
- /home/dev/ploke/crates/ploke-tui/src/app_state/handlers/indexing.rs
- /home/dev/ploke/crates/ploke-tui/tests/integration/search_after_indexing.rs
- /home/dev/ploke/crates/ingest/ploke-transform/src/transform/replace_crate.rs
- /home/dev/ploke/xtask/src/main.rs