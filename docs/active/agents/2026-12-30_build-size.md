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
| Our own test programs, 90 to 220 MB each | about 3,000 | each file in `tests/` and `examples/` is a program of its own | Fewer programs for each crate; less debug information for dependencies (`[profile.dev.package."*"] debug = false`) |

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
4. Put local models and Google login behind features, if the owner agrees.
5. The numbers above in the performance tracking of phase 10, so that a new dependency shows.
