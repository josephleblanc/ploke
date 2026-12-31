# Reading all downloaded packages before a merge

`xtask read-packages` parses and stores every package in Cargo's registry folder, each in a process of its own, and compares the result with that of an earlier run. In the night of 2026-12-30 such a run found a package on which ploke did
not come to an end and four that it refused, after all suites had passed.

## For whoever merges

**When:** before merging anything that touches

- the parser, macro expansion or discovery (`syn_parser/src/parser`, `ploke-mbe`, `syn_parser/src/discovery`),
- resolution (`syn_parser/src/resolve`), or
- stored rows (`ploke-transform`, `store_crate.rs` and what it calls in `ploke-db`).

Not for the app, search, or documents.

**How:** once on the branch that is merged into, once on the one with the change, on the same machine with nothing else running:

```
cargo build --release -p xtask && cp target/release/xtask ~/xtask-before
~/xtask-before read-packages --out ~/packages/before
# switch to the branch with the change
cargo run --release -p xtask -- read-packages --out ~/packages/after --against ~/packages/before
```

The first run can be kept for all changes that start from the same commit. It takes 2.5 to 4 minutes on a build machine with 4 threads (939 packages, 610 MB in the folder), and a comparison alone (`--compare <before> <after>`) up to half a minute.
The release build takes 8 minutes the first time, and 3 to 4 after a change in the parser. For a single package: `read-packages <name-version>`.

**Check that the two programs differ:** `cmp ~/xtask-before ~/xtask-after` has to print a difference. If the two states are in two folders, give each its own `target/`. With one `CARGO_TARGET_DIR` for both, or the second folder built into the
first one's `target/`, Cargo can take the program of the other folder as fresh: the packages of a workspace get the same hash there, and only the file times decide. On 2026-12-30 such a run compared a program with itself and said "rows are the
same in 938 of 938". A release build that ends after a second is the sign.

**Passed** means all of these:

1. No package is worse than before: none that was stored is refused, crashed, not finished or too large. The command fails otherwise.
2. A package that is refused, and was before, has the same error, or the change is about that error.
3. Every table with differences is one that the change is meant to touch, in the columns that it is meant to touch. "`function`: 0 gone, 0 new, 12 changed (cfg 12)" for a change of macros is a question to answer, not noise: two runs of one program
   have the same rows in all packages. The rows are in `<after>/differences/<table>.txt`; look at some of each kind.
4. Rows that are gone are explained one by one, or by one rule that was checked for all of them. The files of differences have at most as many lines as `LISTED` in `compare.rs` says, so read the number in the summary, and check the rule with a
   script that sees all rows. If IDs changed, every table differs, and this comparison says little: compare names, or leave the change of IDs to a merge of its own.
   Long values are cut there. Run both with `--full` to see them whole, for example to look at the places of a link that is gone.
5. No package is listed as slower or larger without a reason in the report. "Slower" is relative to the middle package, so read the sum as well: it shows a change that slows all of them. The machine itself makes up to 40% between two runs.

The report of the lane has the last lines of the output. It does not say that what was stored is *right*: that is for `compare-rustc` and the suites.

## What it says of each package

| State | Meaning |
|---|---|
| stored | with the number of rows |
| refused | with the error |
| crashed | with the panic or the signal |
| not finished | ended after `--limit` seconds (120). The slowest package took 51 on 2026-12-30 |
| too much memory | ended above `--memory` MB (3000) |

`inputs_hash` of `crate_context` is not compared: it covers the code of ploke too, so it differs after each change.

With each: time and most memory of reading and storing. `packages.jsonl` has the list, `<package>.rows.gz` all rows as text. What ploke leaves out of a package and tells (a target, a file) is in the rows too, as `(left out)`.

## Why it is built this way

| Way | Why not |
|---|---|
| The programs that lanes copied from each other (`tools/pace/rows.rs`, `tools/truth/packages.rs`) | One process reads 60 packages, so a hang takes the others with it; bytes are written as their length, so a changed hash is not seen; tables are named by hand. Their way to write rows is taken over |
| `xtask parse corpus` | Reads checkouts from a list, and stores nothing. Its way to run each target in a process with a limit is taken over |
| `compare-rustc` over all packages | Needs rustc's result for each, which means building it. It answers another question: is it right, not: did it change |
| Threads in one process | A thread that hangs cannot be ended, and a full stack ends all. Memory is not known for each |
| Both versions in one program | Two copies of all crates have to be built and kept in step (`cmp-perf` of the lanes) |
| Only a hash for each table | Small, but does not say which rows. The earlier version would have to be built again to find out |

rustc's `crater` works like the chosen way: each package apart, two toolchains, and a report of states that changed. It compares states only.

## First results

| Run | Not stored |
|---|---|
| `8c7cb5c86` | `digest-0.10.7` not finished. Refused: `ndarray-0.15.6`, `serde_core-1.0.228`, `serde_core-1.0.230` (an alias "leads through too many aliases"), `strum_macros-0.26.4` |
| with `0e672471d` | `strum_macros-0.26.4` only. No row of the 934 others differs |
| with `57b0f8d15` | `strum_macros-0.26.4`, and `ndarray-0.15.6` crashes: the stack of a worker thread is full. 115 rows of `body` in 13 packages have other gaps |

`strum_macros` has a function twice, for compilers before and since 1.34 (`rustversion`). ploke asks the compiler of the last build, and a downloaded package has none, so both stay and have one ID.
