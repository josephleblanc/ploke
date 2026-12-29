# ploke compared with rustc

`cargo xtask compare-rustc` lists, for 12 pinned crates, how many items ploke has and how many rustc sees. `--list <name-version>` prints each difference.
It takes about 8 seconds and compiles nothing, because rustc's side is saved in `tests/rustc_items/`.

**What is compared:** the library with its default features, after macro expansion and `cfg`. Modules, functions, types, traits, impls, consts, statics, macros and associated items, each by
kind and path. Not imports, fields, variants, or items inside function bodies. Items that exist only in a test build are left out on ploke's side. Impls are matched by the last name of the trait
and of the type, so impls that differ only in their generic arguments are counted together.

**How a list is made:** `cargo xtask compare-rustc --record <name-version>` copies the package from Cargo's registry folder, removes the packages only tests need, and builds it with a small driver around rustc
that stops after expansion (see "Causes" below). It needs `rustup component add rustc-dev`; comparing does not. The versions are those in `Cargo.lock`, so `cargo fetch` provides the sources. The packages they depend on are the newest that fit. This is for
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

## Causes, 2026-12-29

Each missing item now has one cause. `cargo xtask compare-rustc` prints this table and, for each crate, the macros and derives with their counts. `--list <name-version>` names the cause of each item.
A missing item without a cause ends the command with an error that names it. There is none in the 12 crates.

| Crate | rustc | ploke | extra | missing | own macro | other package's | std's | derive | compiler internal | build script: file | build script: `cfg` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| anyhow-1.0.100 | 258 | 249 | 1 | 10 | 1 | 0 | 0 | 4 | 0 | 0 | 5 |
| hyper-1.7.0 | 282 | 252 | 0 | 30 | 12 | 0 | 0 | 18 | 0 | 0 | 0 |
| indexmap-2.14.0 | 1311 | 1053 | 0 | 258 | 216 | 0 | 0 | 37 | 5 | 0 | 0 |
| itertools-0.14.0 | 1916 | 1169 | 0 | 747 | 470 | 0 | 0 | 272 | 5 | 0 | 0 |
| petgraph-0.8.3 | 3362 | 2146 | 0 | 1216 | 576 | 0 | 0 | 603 | 37 | 0 | 0 |
| rayon-core-1.13.0 | 487 | 419 | 0 | 68 | 3 | 0 | 1 | 57 | 7 | 0 | 0 |
| reqwest-0.13.3 | 930 | 80 | 0 | 850 | 705 | 14 | 0 | 123 | 8 | 0 | 0 |
| rustix-1.1.2 | 630 | 164 | 0 | 466 | 0 | 0 | 0 | 14 | 2 | 0 | 450 |
| semver-1.0.27 | 228 | 151 | 0 | 77 | 0 | 0 | 0 | 68 | 9 | 0 | 0 |
| syn-2.0.100 | 3605 | 1546 | 0 | 2059 | 2059 | 0 | 0 | 0 | 0 | 0 | 0 |
| thiserror-2.0.18 | 42 | 41 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 1 | 0 |
| tokio-1.52.3 | 544 | 366 | 0 | 178 | 115 | 0 | 2 | 57 | 4 | 0 | 0 |
| **All** | **13595** | **7636** | **1** | **5960** | **4157** | **14** | **3** | **1253** | **77** | **1** | **455** |

No item of these crates comes from a procedural macro or from a built-in macro such as `include!` of an own file. Both are causes in the tool, and have tests.

**Against the numbers before the change**, measured on the same commit: rustc, ploke and extra are equal for every crate, and "missing" equals the old "missing" plus "derived". One count moved: `rustix` had 66 derived items and now has 16. The other
50 are in modules that a `cfg` of its build script turns off, so that is their cause. The saved lists hold the same items as often as before. Only the names of impls for `dyn Trait + 'a` lost the lifetime, because the graph does not keep it.

**How a cause is found.** rustc notes for each definition the expansion whose output it is in (`expn_that_defined`), and for each expansion its macro and the expansion around it. The driver (`xtask/src/compare_rustc/driver.rs`) reads this after macro
expansion. So it also holds for code that a macro only passes on, as `if_hyper!` does with whole files.

- **Several macros around one item:** the cause is the one that ploke will learn last in the [plan](design-macros-wren.md): own macros, other packages', the standard library's, built-in ones, derives, procedural ones, files of the build script. Of equals, the innermost.
- **The name** is that of the macro that was called, not of a helper that it calls itself, if both are in the same package.
- **Compiler internal:** a built-in derive wrote an impl of an unstable trait that is not the derive's own: `StructuralPartialEq` and `TrivialClone`. Over all 12 lists these are 85, of which 8 in `rustix` count under `cfg`.
- **`cfg` of the build script:** rustc keeps each condition that held. The driver evaluates it again without the names from the build script. If it fails then, it is saved, and the comparison asks ploke's own evaluation whether it holds. When ploke
  learns those names, the cause goes away by itself.
- **A `cfg` comes before a macro.** In `rustix`, 31 of the 450 items are also made by `bitflags!`, and 50 by derives. They need both.

**What the graph lacks for the header of an impl.** Trait and type now come from the graph. Only the `!` of `impl !Trait for Type` is not there, so for impls of a trait it is still read from the file. When `ImplNode` holds it, that reading can go,
and it must go before ploke stores impls made by a macro. The graph also lacks lifetimes, `?Sized` and `for<'a>` in `dyn Trait`. The comparison leaves these out on both sides.

**Not covered:** two impls with the same names but other generic arguments still count together. If ploke has some of them and they have different causes, the tool reports an error and does not choose. An attribute macro that hands back the item it stands on is told
from one that writes a new item by whether the name stands in the source.
