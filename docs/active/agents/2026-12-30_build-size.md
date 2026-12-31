# Dependencies, disk space and build time

A living list, asked for by the owner on 2026-12-30: "we have a shitload of dependencies, way more than we need almost certainly". Aim: ploke builds and tests on small cloud machines, which the self-edit loop needs. Not urgent.
It also makes the deny list smaller: the check has to read every package that is compiled in, and its build script and macros run on the machine.

## The numbers to track

"Before" is `41853abd9`, "after" is the end of `wren/m-slim`, both from an empty `target` with incremental files, on a machine with 4 cores and a disk of 20 GB.

| | Before | After |
|---|---|---|
| Packages in `Cargo.lock` | 1,109 | 1,083 |
| Packages behind `ploke-tui`, normal / with build and tests | 561 / 609 | 433 / 475 |
| Packages behind `xtask`, normal / with build and tests | 491 / 507 | 370 / 381 |
| Tests of nine crates built, one crate after the other | 610 s | 325 s |
| Then the check of the whole workspace | stopped, disk full | 124 s |
| `target` after both | over 18.2 GB | 13.3 GB |
| of it incremental files / programs / libraries (`rlib`) | 7.6 / 4.5 / 5.2 GB | 6.1 / 4.4 / 2.3 GB |
| Free on the disk at the end | 0.3 GB | 5.2 GB |
| A small edit in `syn_parser`, then the build of `xtask` | not measured, disk full | 10.4 s |
| `cargo build -p xtask` right after its tests | 560 outside units again | 1 s, nothing compiled |

The nine crates: `syn_parser`, `ploke-mbe`, `ploke-transform`, `ploke-db`, `ploke-embed`, `ploke-rag`, `ploke-llm`, `ploke-tui`, `xtask`. The packages are counted with `cargo tree --locked -p <crate> -e normal --prefix none`, by name and version.

## What was done

1. **One setting for debug information.** Our machines have `debug = 0` for tests in the home folder, and `line-tables-only` for all else, so everything was built twice. `.cargo/config.toml` now sets it for tests too. Packages of others have none: a backtrace names their functions, but not the lines.
2. **The log layers of `ploke-tui`.** Eight of them were nested, each with the type of all before it several times. 133 names of functions took 631 MB in the library and in each program. They are now a list of boxed layers. To find such a thing: a program that is much larger than its code, and `readelf -SW` shows it in `.debug_str`.
3. **Dependencies that nothing uses.** Cargo's lint `unused_dependencies` finds them in `cargo check --workspace --all-targets`. It does not look at `[dev-dependencies]`.
4. **Local models and the Google login are features**, off by default: `local_models` and `google`, for example `cargo build -p ploke-tui --features google,local_models`. Without them, ploke names the feature where one is asked for, and never takes another model or provider by itself. Their packages stay in `Cargo.lock`, since they are optional.
   18 tests of `ploke-rag` and `ploke-tui` and two of `ploke-embed` need a model and are ignored without the feature. They run with
   `cargo test -p <crate> --features local_models`.
   **To decide when we work on embeddings again:** the default model was a local one, so a normal build now has none. Keyword search works, and embedding is an error until a model is chosen with `/embedding search`.
5. **One set of features for each package.** Cargo builds a package again for each set of features that a command asks for. `resolver.feature-unification` would settle it but needs nightly. So `ploke-common`, which is below all larger crates, names the features that some of them need. After a new dependency, look whether `cargo build -p xtask` after `cargo test -p syn_parser` compiles packages twice.
6. **One test program for each crate**, see "Test programs".

## When the disk gets full

`cargo xtask clean-target` deletes from `target` what our usual commands do not use any more, with the incremental files that belong
to it, and keeps all that was built in the last three hours (`--hours`). `--dry-run` only tells. It takes 7 to 9 s, never deletes while Cargo
is at work in the folder, and builds nothing. It keeps a file of 50 MB in `target`, so that it also works when the disk is full. On 2026-12-31, after a day with several sets of features: 2.4 GB of 16.5 deleted, then the
usual commands compiled nothing and a small edit took 10 s. On a copy of the base with no space left: 10.4 GB. The list of commands is in `xtask/src/clean_target.rs`.

## What is large, and who brings it

MB in `target/debug/build`, several copies counted together.

| What | MB | Comes from | Idea |
|---|---|---|---|
| Two ways to encrypt: `openssl-sys` through `reqwest`, `ring` with `rustls` 0.21 through `cozo` | not measured again | `cozo` needs it only for its feature `requests`: to fetch a file from the web inside of a query. ploke has no such query. Without it, only `openssl` is left, and the database cannot reach the network. Waits for a word |
| Cozo's extras: `jieba-rs` (Chinese words), `chrono-tz`, SQLite | over 500 | `cozo` 0.7.6 | No feature turns off the first two, so this needs a change in `cozo`. SQLite holds the saved databases |
| Two versions of `criterion`; `httpmock` with `lalrpop` | over 135 | tests and benches | One version; a lighter server for tests |
| Our own test programs, 90 to 220 MB each | about 3,000 | unit tests, `tests/`, examples and the app itself | See "Test programs" |

## Test programs

The owner, 2026-12-30: many tests probably need no crate of their own. Right: Cargo makes one program of each file directly in `tests/`, with all of ploke that it uses linked in, and links each again after a change.

There were 48 such programs. `syn_parser`, `ploke-mbe`, `ploke-db`, `ploke-embed`, `ploke-selection-score` and `xtask` now have one each (43 files before), with the former files as modules in `tests/all/`, or below `tests/mod.rs` where that existed. A single file is run with `cargo test -p <crate> --test all <file>::`.

These stay apart, since they count or change something for the whole process:

- `ploke-db`, `tests/allocations/`: three tests that count allocations, one after the other.
- `syn_parser`, `tests/parse_memory.rs`: counts the memory in use.
- `ploke-tui`, `tests/task_panics.rs`: the hook for panics.

`ploke-eval` has two and was left alone. The three examples of `ploke-db` are 170 MB each and are built with its tests.

## All test programs in one command

2026-12-31. The suites of eleven crates filled the disk of a build machine: 6.2 to 7.4 GB more on a base that had 7.8 GB free.

| Where it went | GB |
|---|---|
| 31 finished test programs of 80 to 290 MB. About a quarter is code, two thirds are line numbers and names of functions | 3.7 |
| Incremental files, for a next build that never comes | 3.0 |
| Libraries, built a second time: with many packages in one command, Cargo joins other features | 0.6 |
| Old programs that the cleaner missed, as they have a second name in `target/debug` or stand in `examples/` | 1.7 |

**What was changed.** Three settings for the run of the suites only:
`CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_STRIP=debuginfo CARGO_PROFILE_TEST_STRIP=debuginfo`. The cleaner deletes such old programs. The program `xtask` uses its library, where it had a second copy of all modules and ran 64 of its tests twice.

| Building the test programs, on a copy of the base | Time | Disk |
|---|---|---|
| As before | 91 s | 6.2 GB |
| Without incremental files | 98 s | 3.8 GB |
| And without line numbers in the finished programs | 97 s | 2.5 GB |

The whole run with these settings: 452 s, 3.0 GB at the peak, the same tests with the same results. **What is lost:** a backtrace shows functions without lines. A failed test still names its file and line. The normal builds are not touched.

## Open

- The feature `requests` of `cozo`, see above.
- `httpmock`, only for tests, turns on more features of `log`, so `ploke-embed`'s tests build about 50 units again. A lighter server would also end `lalrpop`.
- Several versions of one package: 24 names behind `ploke-tui`. Most need new versions of others.
- The numbers above in the performance tracking of phase 10, so that a new dependency shows.

## To decide again later: no embedding model in a normal build

Local models are behind a feature that is off by default, and the default model was a local one. So a normal build of `ploke` cannot make embeddings: keyword search works, embedding ends with an error that names the feature and `/embedding search`, and a config that names a local model is refused at the start.
The owner on 2026-12-30: fine while the work is on parsing and the deny list, and almost certainly to be changed when work on embeddings starts again. Then choose the default: local models on, a smaller one, or a remote one.
