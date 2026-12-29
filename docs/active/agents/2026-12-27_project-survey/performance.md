# Performance: how it is measured, and where ploke stands

`cargo xtask measure <base> [<head>]` builds `crates/ploke-tui/examples/ingest_cost.rs` at both commits (or the working tree) and runs it on three published crates and on generated crates of 25, 100 and 400
files. Each run is a process of its own. It takes about 4 minutes, plus the builds. All versions are built in one source folder of their own with a build folder of their own: Cargo tells by file times what is up to date, and two source folders that share a build folder can get each other's code. It uses the app's own functions for indexing and rescanning; embeddings are left out.

- **Allocations and bytes allocated** differ by less than 0.3% between equal runs for parsing, linking, storing and rescans, so they show a cost that times hide. Hardware instruction counts are not available on this machine.
- **Times** are the least of three runs, base and head by turns. Nothing is printed if the ranges overlap. A change below 10% gets a `?`, since three runs do not overlap by chance once in ten times. Run nothing else on the machine meanwhile.
- **Peak** is the memory above the start of the step; **resting** is all memory after it, the database included. **Rows** are counted in the database that the step wrote to, without history, so items lost by the app show.
- **Growth** compares 100 with 400 files, by number of allocations and by bytes: 0 means that this does not depend on the size of the crate, 1 in proportion. `lookup` and `neighbors` ask for a function in a module of its own, so their answer has the same size in every package.
- **Rescan share:** the cost of a rescan after one comment, against a full index.

Check of the tool: with `2b7c5b301` as base and its parent, which had the temporary database of 2026-12-28, as head, storing `syn` goes from 160 to 1,940 ms and allocates 16 times as much. All six inputs show it. Run again on 2026-12-29 with separate builds.

Check with two equal versions (2026-12-29, while other builds ran): no count of allocations, bytes or rows differs by 1%. Of 66 times six are shown, five with `?` and parsing 400 files with +15%. Three peaks of parsing are shown, `semver` with +10%: the peak depends on which files are parsed at the same moment.

Not measured: files read, queries run and databases opened.

## Against rust-analyzer 1.101.0, 2026-12-29 (before macros)

Release build, least of three runs for ploke. rust-analyzer: `analysis-stats --no-sysroot --no-test --skip-lowering --skip-inference --skip-mir-stats --skip-data-layout --skip-const-eval
--disable-build-scripts --disable-proc-macros`, which reads the files, expands `macro_rules!` and resolves names. It uses one thread here. It also reads tests, examples and benches, as ploke does.

| Crate | ploke parse + link, 1 thread | 4 threads | rust-analyzer | ploke, most heap (parse / link) | rust-analyzer, its own figure |
|---|---:|---:|---:|---:|---:|
| semver 1.0.27 | 22 ms | 10 ms | 11 ms | 2 / 1 MB | 4 MB |
| syn 2.0.100 | 469 ms | 235 ms | 187 ms | 36 / 27 MB | 39 MB |
| tokio 1.52.3 | 1,069 ms | 464 ms | 281 ms | 38 / 60 MB | 55 MB |

Not the same work: ploke also hashes every item and links types, and does not expand macros yet. The memory figures are made in different ways and compare only roughly. With the standard library and its later steps rust-analyzer takes
732 MB (`semver`) and 835 MB (`syn`).

**Goal:** the time of rust-analyzer on one thread for the same crate, with macros expanded, and less memory.

## Test suites

Full run at `cf09db178`, 2026-12-29, debug build, 4 cores, up to two suites at a time, so the times are rough. Builds took 9 minutes from nothing, the tests 3.5 minutes.

| Suite | Tests | Time |
|---|---:|---:|
| syn_parser lib, mod | 606 | 3.4 s |
| ploke-transform | 39 | 4.6 s |
| ploke-db lib | 109 | 56 s |
| ploke-db mod | 105 | 11 s |
| ploke-rag | 52 | 16 s |
| ploke-tui lib | 316 | 107 s |
| ploke-tui integration | 145 | 14 s |
| xtask | 183 | 1.4 s |
| ploke-eval lib | 1526 | 67 s |

## The whole run of 2026-12-29

`cargo xtask measure 69c448be0 d65f6cfb1`, the older one with the field that the program reads. Time in ms, memory and rows as a change.

| Input | index | rescan after a comment | neighbors | lookup | keyword index | at rest | peak of index | rows |
|---|---|---|---|---|---|---|---|---|
| semver | 24 -> 16 | 44 -> 23 | 4.4 -> 4.2 | 0.9 -> 0.7 | 27 -> 21 | -20% | +16% | -29% |
| syn | 386 -> 660 | 644 -> 775 (overlap) | 20 -> 4.4 | 2.1 -> 0.9 | 258 -> 484 | -7% | +50% | +12% |
| tokio | 610 -> 490 | 948 -> 571 | 13 -> 4.4 | 1.4 -> 1.0 | 243 -> 338 | -68% | +4% | -58% |
| 30 crates | 4,783 -> 313 | 357 -> 21 | 43 -> 4.2 | 1.7 -> 0.8 | 431 -> 390 | -15% | -63% | -27% |
| 400 files | 167 -> 136 | 382 -> 210 | 24 -> 4.2 | 2.5 -> 0.9 | 245 -> 223 | -20% | +8% | -27% |

Growth with the number of files, by allocations: `neighbors` 0.90 -> 0.00, `lookup` 0.85 -> 0.18, `parse` 1.37 -> 1.00.

**Fewer rows, no item less.** Counted by table: `id_crate`, one row for each ID, is gone (1,301 in `semver`, 22,136 in `syn`, 27,036 in `tokio`; now a list for each crate in `crate_ids`), and so are the types of files that linking leaves
out (F122; `named_type` in `tokio` 15,505 -> 2,094). No table of items is smaller.
