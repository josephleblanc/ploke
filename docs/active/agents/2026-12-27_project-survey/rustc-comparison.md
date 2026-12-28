# ploke compared with rustc

`cargo xtask compare-rustc` lists, for 12 pinned crates, how many items ploke has and how many rustc sees. `--list <name-version>` prints each difference.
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


## Why

- **Macros (F34)** cause almost all of "missing". `reqwest` has nearly its whole library inside one macro call, `if_hyper!`. `syn` writes its node types with `ast_struct!`, and its `Debug` and `Clone`
  impls with others. `itertools`, `petgraph` and `indexmap` repeat impls with a local `macro_rules!`.
- **`cfg` set by a build script (F28):** `rustix` loses its whole `backend` module. `anyhow` takes the other branch for `Backtrace` and lacks two functions.
- **Code written by a build script:** `thiserror` includes a module, `__private18`, from a file that its build script writes.
- **`type Item;` in a trait without a default has no node (F64).** One for each such line, in most crates.
- **`cfg` on an associated item is ignored (F28).** Most of "extra", such as `Incoming::ffi` in `hyper`.
- **A file mounted with `#[path]` is stored under the wrong path (F69).** `syn` has `crate::parse::discouraged`; ploke has `crate::discouraged`. This is counted in both columns.

`semver` has no differences apart from derived code. In no crate did an item that is written plainly in an active file go missing for another reason that I found, but I read the lists of the large
crates only in part.
