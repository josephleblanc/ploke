# ploke compared with rustc

`cargo xtask compare-rustc` lists, for 12 pinned crates, how many items ploke has and how many rustc sees. `--list <name-version>` prints each difference. `--signatures` and `--links` compare more than names: see [merge-values.md](merge-values.md).
It takes about 8 seconds and compiles nothing, because rustc's side is saved in `tests/rustc_items/`.

**What is compared:** the library with its default features, after macro expansion and `cfg`. Modules, functions, types, traits, impls, consts, statics, macros and associated items, each by
kind and path. Not imports, fields, variants, or items inside function bodies. Items that exist only in a test build are left out on ploke's side. Impls are matched by the last name of the trait
and of the type, so impls that differ only in their generic arguments are counted together.

**How a list is made:** `cargo xtask compare-rustc --record <name-version>` copies the package from Cargo's registry folder, removes the packages only tests need, and runs
`cargo rustc -- -Zunpretty=expanded`. rustc prints the expanded source and stops. The versions are those in `Cargo.lock`, so `cargo fetch` provides the sources. This is for
measuring, on a developer's machine. ploke itself never runs rustc. Build scripts see an ordinary stable compiler, because several of them set other `cfg`s for a nightly one.

## First numbers, 2026-12-28

"Derived" is code that a built-in `#[derive]` writes. ploke stores the attribute and not the impl. "Missing" is everything else ploke does not have. "Extra" is what ploke has and rustc does not.

| Crate | rustc | ploke | derived | missing | extra |
|---|---|---|---|---|---|
| anyhow-1.0.100 | 258 | 259 | 4 | 4 | 9 |
| hyper-1.7.0 | 282 | 286 | 18 | 12 | 34 |
| indexmap-2.14.0 | 1311 | 1056 | 42 | 216 | 3 |
| itertools-0.14.0 | 1916 | 1169 | 277 | 470 | 0 |
| petgraph-0.8.3 | 3362 | 2152 | 640 | 576 | 6 |
| rayon-core-1.13.0 | 487 | 419 | 64 | 4 | 0 |
| reqwest-0.13.3 | 930 | 80 | 131 | 719 | 0 |
| rustix-1.1.2 | 630 | 164 | 66 | 400 | 0 |
| semver-1.0.27 | 228 | 151 | 77 | 0 | 0 |
| syn-2.0.100 | 3605 | 1558 | 0 | 2059 | 12 |
| thiserror-2.0.18 | 42 | 41 | 0 | 1 | 0 |
| tokio-1.52.3 | 544 | 366 | 61 | 117 | 0 |

The first run also counted items of a package's programs and methods that only a test build has. That added three to "extra" and is corrected here.

After associated consts and types got their own nodes (F64, the same day), "missing" is smaller by one for each `type Item;` in a trait, and "extra" is the same: anyhow 4, hyper 12, indexmap 216, itertools 470, petgraph 576, rustix 404, syn 2077,
thiserror 1, tokio 117.

After `cfg` counted on associated items (task 11, the same day), "extra" is 0 everywhere but in anyhow, where it is 1: the other branch for `Backtrace`. anyhow misses 6, two more than before: both methods named `backtrace` are under a `cfg` that its build script sets, and
ploke had them only because it ignored `cfg` there.

## With macros expanded, 2026-12-29

After steps 5 to 9 of [design-macros.md](design-macros.md). "Derived" is as above. The labels of impls now come from the types in the graph and not from the text of the file.
Since step 9 the comparison also looks into `const _: () = { .. }`, where macros and derives put much of what they make. That adds items to rustc's lists: `reqwest` 77, `rustix` 480, `tokio` 2, `rayon-core` 1. "Before" has not been measured with them.

| Crate | rustc | ploke before | ploke now | missing before | missing now | extra now |
|---|---|---|---|---|---|---|
| anyhow-1.0.100 | 258 | 249 | 250 | 6 | 5 | 1 |
| hyper-1.7.0 | 282 | 252 | 264 | 12 | 0 | 0 |
| indexmap-2.14.0 | 1311 | 1053 | 1269 | 216 | 0 | 0 |
| itertools-0.14.0 | 1916 | 1169 | 1639 | 470 | 106 | 106 |
| petgraph-0.8.3 | 3362 | 2146 | 2722 | 576 | 0 | 0 |
| rayon-core-1.13.0 | 488 | 419 | 422 | 4 | 2 | 0 |
| reqwest-0.13.3 | 1007 | 80 | 960 | 719 | 0 | 84 |
| rustix-1.1.2 | 1110 | 164 | 164 | 400 | 835 | 0 |
| semver-1.0.27 | 228 | 151 | 151 | 0 | 0 | 0 |
| syn-2.0.100 | 3605 | 1546 | 3605 | 2059 | 0 | 0 |
| thiserror-2.0.18 | 42 | 41 | 41 | 1 | 1 | 0 |
| tokio-1.52.3 | 546 | 366 | 481 | 117 | 4 | 0 |

With what build scripts told Cargo (2026-12-30, see `discovery/build_script.rs`), `rustix` has 999, `anyhow` 254 and `thiserror` 42 items: nothing missing, nothing extra. The comparison lets Cargo check a copy of these packages first, since ploke reads only what is saved.

What is left: `rustix` needs the `cfg`s of its build script; all it lacks is in or behind `backend`. `itertools` has `(A, ignore_ident!(B, A))` as the type of impls, so the same 106 items are missing under one name and extra under another (calls in types, step 12).
`reqwest` has all that rustc has, with what `pin_project!` of its dependency makes; its extra items are in `h3_client`, whose file starts with `#![cfg(feature = "http3")]` (files under such a condition are parked). `tokio` and `rayon-core` lack only what `thread_local!` makes (step 10).

## With built-in derives, 2026-12-30

After step 10, for the nine built-in derives. "Derived" is as above. "Missing" and "extra" are as before, but `reqwest` has 94 extra: 10 derived impls on types of `h3_client`.

| Crate | derived, missing before | now |
|---|---|---|
| anyhow-1.0.100 | 4 | 0 |
| hyper-1.7.0 | 18 | 0 |
| indexmap-2.14.0 | 42 | 7 |
| itertools-0.14.0 | 277 | 8 |
| petgraph-0.8.3 | 640 | 49 |
| rayon-core-1.13.0 | 64 | 8 |
| reqwest-0.13.3 | 131 | 9 |
| rustix-1.1.2 | 111 | 97 |
| semver-1.0.27 | 77 | 14 |
| tokio-1.52.3 | 61 | 5 |

What is left is `StructuralPartialEq`, `TrivialClone` and the hidden method in `Eq`, which only the compiler uses, and in `rustix` also derives on types that are missing themselves.

## Why

- **Macros (F34)** cause almost all of "missing". `reqwest` has nearly its whole library inside one macro call, `if_hyper!`. `syn` writes its node types with `ast_struct!`, and its `Debug` and `Clone`
  impls with others. `itertools`, `petgraph` and `indexmap` repeat impls with a local `macro_rules!`.
- **`cfg` set by a build script (F28):** `rustix` loses its whole `backend` module. `anyhow` takes the other branch for `Backtrace` and lacks two functions.
- **Code written by a build script:** `thiserror` includes a module, `__private18`, from a file that its build script writes.
- **`cfg` on an associated item was ignored (F28, fixed the same day).** It caused most of "extra", such as `Incoming::ffi` in `hyper`.
- **A file mounted with `#[path]` was stored under the wrong path (F69, fixed the same day).** `syn` has `crate::parse::discouraged`; ploke had `crate::discouraged`. Since the fix, `syn` has 2059 missing and 12 extra. `rustix` has 400 missing, since `cfg` inside an
  active `cfg_attr` counts now (F85).

`semver` has no differences apart from derived code. In no crate did an item that is written plainly in an active file go missing for another reason that I found, but I read the lists of the large
crates only in part.

## With calls in types, 2026-12-30

`itertools-0.14.0` loses its 106 missing and 106 extra items: rustc and ploke both have `(A, A)` now. No other count of the 12 packages changed by this.
Signatures that differ (`--signatures`): `syn` 71 → 0, `reqwest` 28 → 7 (another version of `pin-project-lite` in the saved list), `itertools` 11 → 12, all `count_ident!(..)` in the length of an array. The twelfth is in an impl that had another name before.
