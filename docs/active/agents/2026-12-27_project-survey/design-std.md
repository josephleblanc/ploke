# Design: the signatures of the standard library

2026-12-30, lane `std`, branch `wren/m-std`. Goal: for a type or trait of `core`, `alloc` or `std`, ploke says what its methods, fields, associated types, bounds and impls are, by the same functions that answer for our own code
(`resolve/impls`), exactly for the toolchain that builds the project. Nothing is built yet. Everything measured here is from a throwaway probe on the source of 1.101.0.

## The idea

**The three packages are read once for each toolchain by ploke's own parser, and reduced to a table. The solver reads that table in place of the hand-written `std_items.rs`.**

The solver reaches `std` only through one struct, `Known` (`resolve/impls/known.rs`), with keys of its own (`StdId`). So what fills it can change without the solver noticing. Today it is a file of 1,593 lines written by hand: 80 of its types and traits are marked as not complete, and types have no methods of their own (`Vec::push`), no fields and no parameters of methods.

**What the probe showed.** With six unstable forms blanked and the unstable `cfg` names answered, ploke's parser of today reads all three, unchanged:

| | Files | Read, 4 threads | Types | Traits | Impls | Methods in impls | Macro calls expanded | Not expanded |
|---|---|---|---|---|---|---|---|---|
| `core` | 294 | 1.3 s | 529 | 260 | 9,289 | 14,684 | 3,724 | 427 |
| `alloc` | 97 | 1.5 s | 161 | 48 | 1,651 | 2,834 | 181 | 31 |
| `std` | 654 | 1.9 s | 294 | 19 | 1,437 (tests included) | 2,370 | 314 | 161 |

At most 0.3 GB for `core`. The impls of numbers, tuples and `NonZero` are made by macros of `std` itself, and ploke's expander makes them: 9,289 impls come from a source in which most are not written out.

## Which source, which version

- The folder `lib/rustlib/src/rust/library` of the toolchain that builds the project, found with `rustc --print sysroot` in the project's folder, so that `rust-toolchain.toml` and overrides count. The reader itself takes a folder and the version that it is for, so another place is possible.
- The version is release **and** commit, from `rustc -vV`. `rust-src` carries the commit in `git-commit-hash` only in the archive, not in the installed folder. So for the installed folder the toolchain vouches, and for any other folder the caller.
- **If it is missing:** nothing is downloaded. The answer is a gap of its own kind that names the toolchain and the command (`rustup component add rust-src`), shown once after indexing. Until then the hand-written table answers as today, and all of it counts as *not complete* unless the toolchain is 1.101, against which it was checked.

## Syntax that `syn` does not know

121 of 1,045 files. In the text, tokens of these forms are overwritten with spaces, so all places stay the same. The same is done to what a macro makes (`$constness impl ..`, 10 calls):

| Form | Times | What it means, and what is kept |
|---|---|---|
| `const trait`, `const impl` | 631 | Usable in `const` code too. For the questions here it is a plain trait or impl. Kept as a mark |
| `[const] Tr`, `const Tr` as a bound | 580 | The bound holds in any case; in `const` code more is asked. Code that compiles has met that. Kept as the plain bound |
| `impl(self) trait` | 61 | Nobody else can implement it. Dropped; it can only make an answer more exact |
| `final fn` | 2 | No impl can replace this method. Kept: a call then runs exactly this one |
| `super let` | 2 | In a body: how long a value lives. Dropped |

**How a loss is seen.** The list is closed: a token is only overwritten as part of a named form. After that three things are errors for the whole table, not remarks: a file that does not parse; something that `syn` keeps as plain tokens (`Verbatim`) and that is not `pub macro` or `safe fn`; and a removed token without a form. A new Rust version with a new form therefore stops loudly. It does not read less.

## `cfg` and macros

- **`cfg`:** as `std` was built, not as the project is: no tests, no debug assertions, default features and `backtrace`, `panic-unwind`. The unstable names (`target_thread_local`, `target_has_reliable_f16`, `target_has_atomic_load_store`) come from `RUSTC_BOOTSTRAP=1 rustc --print cfg --target <triple>`, which only prints. A name that rustc does not print is unset. One table for each target.
- **Not expanded, by cause.** Each has to be repaired or shown to make no impl:

| Cause | Calls | Repair |
|---|---|---|
| `#[lang]`, `#[lint::..]` and other attributes of rustc | about 350 | A list: they change nothing about signatures |
| `pub macro` definitions (`marker_impls`, `float_impl`, `impl_tuples`) | about 40 | Read them as `macro_rules!`; names are looked up where the macro is defined |
| `cfg_select!`, stable since 1.95 | 52 | Built into the expander. Also needed for our own code |
| `#[derive_const(..)]` | 25 | As `#[derive(..)]` |
| `pattern_type!` | 29 | A type that nothing outside can name; its own kind of open type |
| `${concat(..)}`, `${ignore(..)}` | 35 | 33 are in tests. The two others make impls of tuples and `Display`: support both |
| `include!` of three files of documentation | 6 | They hold only comments and empty modules |

A macro call that stays open and can make an impl leaves its *trait and type names* open, as today in our own code. The goal is that there is none.

## The table

For each type: parameters, fields with visibility (they decide `Send`), and its own methods. For each trait: parameters, supertraits, associated types with bounds, methods with their full signature and whether they have a body. For each impl: header, conditions, associated types, and which methods it has. For each method also `unsafe`, and `#[unstable]`: rustc looks for stable methods first and takes an unstable one only if there is none (`rustc_hir_typeck/src/method/probe.rs`, `pick_core`). Private items stay in, since fields lead to them.
Names are looked up by the parser as for any package. Paths between the three are followed in memory, through the list of exports that each package already has (`exports_of_library`), so `std::vec::Vec`, `alloc::vec::Vec` and `std::prelude::v1::Vec` are one item.

- **Where:** one file for each toolchain and target in the user's cache folder, `ploke/std/<release>-<commit>-<target>-<version of the reader>`. Read once for each machine, not for each project. Nothing goes into the project's database, and **no stored table changes**.
- **IDs:** `StdId` stays a place in the table and never leaves the process. What goes out is the path where the item is defined, with the version of the table. No existing ID changes. Nodes for `std` in the database would need care: `derive_crate_namespace` leaves the version out on purpose, so `core` of two toolchains would share all IDs. Should they be stored one day, the namespace has to have release and commit in it.
- **Time and memory (estimates, to be measured):** made once in 5 to 7 s with four threads. The table 3 to 6 MB, loaded in under 100 ms and kept once for the process, however many packages are open.

**Bodies, later.** The check wants to know which function of `std` reaches a forbidden one. The parser has every body in hand while it makes the table. When lane `calls` has its tree, the same pass can keep one more list for each function: what it calls. That ends in three things that can be listed: functions of `libc` (whose source is in `rust-src/vendor`), intrinsics and assembly. Then the deny list for `std` is computed from those and not written by hand. The table has a place for each function, public or not, so that this adds a column and changes no key.

## Two ways, and why this one

| | **A. `std` as three more packages of the workspace** | **B. A table for each toolchain** (chosen) |
|---|---|---|
| How | `Member::read` for each; the solver finds `Vec` as one of our own types | The same reading, then reduced |
| For it | No second form of an item. Bodies are there at once | Read once for each machine. The solver keeps its keys and its rules about `Sized`, `Fn`, `Drop` |
| Against it | Every start of ploke reads 1,045 files again (5 s) or keeps a graph of some 100 MB. The rules of the language name traits by `StdId`; each would then have two identities, in about 40 places. IDs without a version | A second form of an item, to be kept in step with what the solver asks |

Also looked at: **rustdoc JSON** is exact, but needs the same source, an unstable option, a build of `std` of a minute or more, and its format changes with versions. It is the judge instead. **`libstd.rmeta`** is on every machine and has all of it, but only the same rustc can read it. **Growing the table by hand** has stopped paying: 45% of the questions between items of `std` are undecided.

**How others do it.** *rust-analyzer* does A: `project-model/src/sysroot.rs` finds the folder (`discover_rust_lib_src_dir`, or `RUST_SRC_PATH`), `load_workspace` runs `cargo metadata` in it or uses a fixed list of crates (`stitched`), and `sysroot_to_crate_graph` (`workspace.rs`) adds them as ordinary crates without `test`. If the folder is missing it runs `rustup component add rust-src` by itself (`discover_rust_lib_src_dir_or_add_component`), which ploke will not do. Its parser knows `const trait`, `impl(..) trait` and `final fn` (`parser/src/grammar/items.rs`).
It finds `Sized` and `Fn` by `#[lang]` (`hir-def/src/lang_item.rs`), and methods of `u8` or `[T]` by looking in the crates of the sysroot (`with_incoherent_inherent_impls`). It reads everything again at each start. *rustc* does B: each crate is reduced once to a table by item (`rustc_metadata/src/rmeta/mod.rs`: `fn_sig`, `generics_of`, `impl_trait_header`, `inherent_impls`, `lang_items`), and a program that uses it never reads its source.

## For the owner: required or shipped

| | `rust-src` required | Tables shipped with ploke |
|---|---|---|
| Size | 6 MB to download, 84 MB on disk for each toolchain | 3 to 6 MB for each toolchain **and** target (estimate) |
| What a user does | `rustup component add rust-src` once for each toolchain. Without `rustup`: a package of the distribution | Nothing |
| Another version | Works for any stable version, unless new syntax stops it loudly | Only versions that ploke was released with. A new Rust every six weeks needs a new file |
| Licence | Nothing is passed on | `std` is MIT or Apache 2.0. The table is made from it, so the notice goes along |
| Bodies later | There | Only what the table was made with |

Both can be had together: shipped for some versions, and the source for the rest. The reader takes a folder and a version either way.

## Steps, each with the test that fails first

1. **Read.** The three packages go through with no file refused, and every macro call that is not expanded is on a list with its reason. A made-up new form (`frozen trait X`) stops with its place. Reading of our own packages stays the same: rows of all downloaded packages compared.
2. **Table.** Every line of `std_items.rs` follows from the table. It was checked by rustc, so each difference is a fault of one of them.
3. **Solver.** `known()` takes the table. `compare-rustc --impls` and `--methods` on the 13 packages: wrong stays 0, and undecided falls from 45% for `std` alone.
4. **Judge.** 200 types and traits that ploke uses most, against rustdoc JSON made from the same source: methods, impls and associated types, as resolved, open and missed. Then how many of ploke's method calls have a receiver from `std`, and for how many of them this gives the method.

**Not known yet:** whether special impls (`default fn`, 20 private traits) lead to "several fit" where rustc picks the narrower one; whether a table for one target is enough for a project that builds for two; the size of the table.
