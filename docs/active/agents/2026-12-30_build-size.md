# Dependencies, disk space and build time

A living list, asked for by the owner on 2026-12-30: "we have a shitload of dependencies, way more than we need almost certainly". Aim: ploke builds and tests on small cloud machines, which the self-edit loop needs. Not urgent.
It also makes the deny list smaller: the check has to read every package that is compiled in, and its build script and macros run on the machine.

## The numbers to track

| | 2026-12-30, `3694c43fb` |
|---|---|
| Packages in `Cargo.lock` | 1,109 |
| Names in it with more than one version | 164 |
| Packages behind `ploke-tui`, normal / with build and tests | 561 / 609 |
| Packages behind `xtask`, normal / with build and tests | 491 / 507 |
| `target/debug/build` after the suites of four crates and a check of all | about 12 GB: libraries 5.2, programs 3.5, `rmeta` 2.2, macros as `.so` 1.0 |

Made with `cargo tree --locked -p <crate> -e normal --prefix none`, sorted and counted by name and version. Not measured yet: time and size of a build from nothing, which should be added before anything is changed.

## What is large, and who brings it

MB in `target/debug/build`, several copies counted together.

| What | MB | Comes from | Idea |
|---|---|---|---|
| Machine learning on this computer: `candle-*`, `tokenizers`, `hf-hub`, `pulp` | over 660 | `ploke-embed`, only `src/local/mod.rs` | A feature that is off by default. `candle-transformers` alone has 107 packages behind it, some shared. **The owner decides** whether local models stay in the default build |
| Google login: `google-cloud-auth` | 139 | `ploke-llm` | 160 packages behind it, some shared. A feature, or only the part that is used |
| Four ways to encrypt: `openssl-sys`, `aws-lc-sys`, `ring`, two versions of `rustls` | over 490 | `hf-hub`, `google-cloud-auth`, `cozo` through `minreq` | One of them. The first two go with the rows above |
| Cozo's extras: `jieba-rs` (Chinese words), `chrono-tz`, SQLite, `minreq` | over 570 | `cozo` 0.7.6 | See which of its features ploke needs. SQLite holds the saved databases |
| Two versions of `criterion`; `httpmock` with `lalrpop` | over 135 | tests and benches | One version; a lighter server for tests |
| Our own test programs, 90 to 220 MB each | about 3,000 | unit tests, `tests/`, examples and the app itself | See "Test programs"; less debug information for dependencies (`[profile.dev.package."*"] debug = false`) |

## Test programs

The owner, 2026-12-30: many tests probably need no crate of their own. Right: Cargo makes one program of each file directly in `tests/`, with all of ploke that it uses linked in, and links each again after a change.

There are 48 such programs. Built on 2026-12-30 (with those of the unit tests, examples and `ploke` itself, so not all can go):

| Crate | Test programs | Built | Size of all | Idea |
|---|---|---|---|---|
| `ploke-selection-score` | 15 | not built | not measured | One |
| `ploke-db` | 7, and 3 examples | 11 | 946 MB | One, apart from tests that need a process of their own |
| `ploke-embed` | 6 | 6 | 578 MB | One, or one more for the tests that use the network |
| `xtask`, `ploke-mbe` | 5 each | not built | not measured | One each |
| `syn_parser` | 4 | not measured | not measured | One |
| `ploke-tui` | 2 | 6 | 946 MB | Has one large program already (`tests/integration/`). The rest are the unit tests, the app and examples |
| `ploke-rag`, `ploke-ty-mcp` | 1 each | 1 | 148 MB (`ploke-rag`) | Nothing to do |
| `ploke-eval` | 2 | not built | not measured | Off limits for now |

Rough gain for `ploke-db` and `ploke-embed` together: 0.8 to 1 GB, and fewer programs to link after each change. **How:** one `tests/integration/main.rs` for each crate with the present files as modules, as in `ploke-tui`.
**What to watch:** tests of one program share a process. Tests that set variables, change the folder, set up logging for the whole process or count memory with an allocator of their own can then disturb each other. The number of tests must be the same before and after, by name.

## Dependencies that the code never names

Found by searching each crate for the name, not by building without them. Used only by a macro, a feature or a build for the browser is possible, so each needs a try. `crates/ploke-eval` was left out.

- `ploke-tui`: `fake`, `flume`, `governor`, `nonzero_ext`, `num_cpus`, `quote`, `test-context`, `tokio-test`, `tokio-utils`
- `ploke-embed`: `futures`, `rayon`; `ploke-db`: `clap`, `ploke-embed`; `ploke-io`: `blake3`, `mockall`; `ploke-core`: `lazy_static`
- `common`: `syn`, `thiserror`; `ploke-error`: `proc-macro2`; `test-utils`: `proc-macro2`, `serde`; `syn_parser`: `ploke-test-macros`, `ron`
- `ploke-test-macros`: `colored`, `heck`, `itertools`, `lazy_static`, `ploke-common`; `syn_parser_macros`: `proc-macro-error`, `proc-macro2`
- `ploke-egui`, `ploke-tree-egui`: `getrandom`, `getrandom_02`, `wasm-bindgen-futures`, `serde` (probably needed for the browser)

## Order

1. Measure a build from nothing: time, disk, packages.
2. Take out what is not used, one crate at a time, all suites as before.
3. Debug information of dependencies, and one copy instead of several for each set of features.
4. One test program for each crate.
5. Put local models and Google login behind features, if the owner agrees.
6. The numbers above in the performance tracking of phase 10, so that a new dependency shows.

## To decide again later: no embedding model in a normal build

Local models are behind a feature that is off by default, and the default model was a local one. So a normal build of `ploke` cannot make embeddings: keyword search works, embedding ends with an error that names the feature and `/embedding search`, and a config that names a local model is refused at the start.
The owner on 2026-12-30: fine while the work is on parsing and the deny list, and almost certainly to be changed when work on embeddings starts again. Then choose the default: local models on, a smaller one, or a remote one.
