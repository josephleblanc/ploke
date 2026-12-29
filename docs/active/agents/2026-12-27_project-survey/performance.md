# Performance: how it is measured, and where ploke stands

`cargo xtask measure <base> [<head>]` builds `crates/ploke-tui/examples/ingest_cost.rs` at both commits (or the working tree) and runs it on three published crates and on generated crates of 25, 100 and 400
files. Each run is a process of its own. It takes about 4 minutes, plus the builds. It uses the app's own functions for indexing and rescanning; embeddings are left out.

- **Allocations and bytes allocated** differ by less than 0.3% between equal runs for parsing, linking, storing and rescans, so they show a cost that times hide. Hardware instruction counts are not available on this machine.
- **Times** are the least of three runs, base and head by turns. A change is shown only if the ranges do not overlap and it is over 10%.
- **Growth** compares 100 with 400 files: 0 means a cost that does not depend on the size of the crate, 1 in proportion.
- **Rescan share:** the cost of a rescan after one comment, against a full index.

Check of the tool: with `2b7c5b301` as base and its parent, which had the temporary database of 2026-12-28, as head, storing `syn` goes from 158 to 1,938 ms and allocates 16 times as much. All six inputs show it.

## Against rust-analyzer 1.101.0, 2026-12-29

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

See the log in [RUN.md](RUN.md) for the times of the last full run.
