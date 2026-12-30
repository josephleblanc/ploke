# Is the merged branch as right as the better of the two?

Four versions, measured by the same programs on the same machine: start `69c448be0`, nomon `796c51eca`, wren `789265879`, and merged `7e044228e`.
Written by lane `truth`; the tables are made by `tools/truth/report.sh`, so change the scripts and not this file (`head.md` and `tail.md` hold the text).

- **Facts:** 78 facts about small packages whose right answer was written by hand (`tools/truth/facts.pl`, sources in `cases.txt`). Each runs in every edition where it is valid Rust, and counts as right only if it is right in all of
  them. "refused" means that ploke gives an error for the whole package. The lane is the one of `MERGE.md` that should bring the answer; `next` is step 12.
- **Downloaded packages:** all packages in Cargo's folder on the build machine, parsed, linked and stored.
- **rustc:** the rule and the saved lists of `796c51eca` for all four. "Extra" is what ploke has and rustc does not. "Derived" is code of built-in derives, which counts as missing too.

The facts that can be tests of the merged branch are in `crates/ploke-db/tests/unit/truth.rs`. An ignored one names its lane; take the `#[ignore]` away when the lane lands.

## Run it again

In a worktree of one's own, on the commit to measure. The first command builds (1 to 3 minutes), the second measures and writes the tables (about 3 minutes).

```bash
T=docs/active/agents/2026-12-27_project-survey/tools/truth
mkdir -p crates/ingest/{ploke-transform,syn_parser}/examples
cp $T/cases.rs crates/ingest/ploke-transform/examples/truth_cases.rs
cp $T/packages.rs crates/ingest/ploke-transform/examples/truth_packages.rs
cp $T/rustc_new.rs crates/ingest/syn_parser/examples/truth_rustc.rs   # rustc_old.rs for start and wren
```
```bash
V=merged; cargo build --release --locked -p ploke-transform --example truth_cases --example truth_packages && cargo build --release --locked -p syn_parser --example truth_rustc && mkdir -p ~/keep/bin && for x in cases packages rustc; do cp target/release/examples/truth_$x ~/keep/bin/$x-$V; done
```
```bash
COMMIT=<commit>; cargo --version; T=docs/active/agents/2026-12-27_project-survey/tools/truth; rm -rf ~/keep/tools; cp -r $T ~/keep/tools; rustc --edition 2024 -O $T/compare.rs -o ~/keep/bin/compare; bash ~/keep/tools/run.sh merged; bash ~/keep/tools/report.sh $COMMIT > docs/active/agents/2026-12-27_project-survey/merge-truth.md
```

`cargo --version` only sends the command to the build machine, where `~/keep` is. A new machine has no `~/keep`. The programs of start, nomon and wren, with the lists of rustc, are saved on the main machine in `/tmp/m-truth-save1/a.txz` and `/tmp/m-truth-save2/b.txz`:
`cargo --version; mkdir -p ~/keep; cat /tmp/m-truth-save1/a.txz | tar xJ -C ~/keep; cat /tmp/m-truth-save2/b.txz | tar xJ -C ~/keep`, then `run.sh` for each of the three (2 to 3 minutes each). If those files are
gone, do the second block for each version (`git switch --detach <commit>`; the copied files stay), and
copy `tests/rustc_items` of `796c51eca` to `~/keep/lists`. `NOTES=1 perl facts.pl <file>...` says why a fact is wrong, and `~/keep/cmp-nomon.txt` and `cmp-wren.txt` list every difference with its place.

## Facts

| No | Lane | Fact | start | nomon | wren | merged |
|---|---|---|---|---|---|---|
| 1 | types | 32 pairs of different types in one item have different IDs | **wrong** | right | right | right |
| 2 | types | 10 pairs of equal types in one item have one ID | right | right | right | right |
| 3 | types | `T: ?Sized` and `T: Sized` can be told apart | **wrong** | right | right | right |
| 4 | types | `U` of two associated types of one trait: two types, each linked to its own `U` | **wrong** | **wrong** | right | **wrong** |
| 5 | types | `for<'a>` is kept: function pointer, `dyn`, bound, `where` | **wrong** | right | right | right |
| 6 | types | `dyn Tr + 'a` and `impl Tr + 'a` keep the lifetime | **wrong** | right | right | right |
| 7 | types | `T: 'a`, `where 'a: 'b`, `trait X: 'a`, `type A: 'a` are stored | **wrong** | right | right | right |
| 8 | types | Array lengths `4usize`, `N`, `1 + 2` are kept | **wrong** | right | right | right |
| 9 | types | Names in `fn(first: u8, second: u16)` are kept | **wrong** | **wrong** | right | **wrong** |
| 10 | types | `impl Tr + use<'a, T>` keeps what it captures; `use<>` is not nothing | **wrong** | right | right | right |
| 11 | types | `impl Tr + use<..>` in edition 2015 | **refused** | **refused** | **refused** | **refused** |
| 12 | types | `T: ~const Tr` is stored and differs from `T: Tr` | **wrong** | **refused** | right | **refused** |
| 13 | types | In `<S as Tr<A>>::X`, `A` is an argument of the trait only | **wrong** | right | right | right |
| 14 | types | Types of files that no target reaches are not stored | **wrong** | right | right | right |
| 15 | types | Generic parameters of methods, traits, aliases, associated types; defaults of consts | **wrong** | right | right | right |
| 16 | items | `unsafe`, `const`, `extern "C"` of functions | **wrong** | **wrong** | right | **wrong** |
| 17 | items | `unsafe`, `const`, `extern "C"` of methods | **wrong** | **wrong** | right | **wrong** |
| 18 | items | `async` of functions and methods | **wrong** | **wrong** | right | **wrong** |
| 19 | items | `unsafe impl`, `unsafe trait` | **wrong** | **wrong** | right | **wrong** |
| 20 | items | `auto trait` | **wrong** | **wrong** | right | **wrong** |
| 21 | items | `impl !Tr for X` is told apart | **wrong** | right | right | right |
| 22 | items | A method without a body in an `impl` is stored | **wrong** in 2018, 2021 | **wrong** in 2018, 2021 | right | **wrong** in 2018, 2021 |
| 23 | items | `trait A = B;`, which is not stored, is told | **wrong** | **wrong** | right | **wrong** |
| 24 | items | `const X: u8;` in an `impl`, which is not stored, is told | **wrong** | **wrong** | right | **wrong** |
| 25 | items | `static X: u8;`, which is not stored, is told | **wrong** | **wrong** | right | **wrong** |
| 26 | items | `fn f();`, which is not stored, is told | **wrong** | **wrong** | right | **wrong** |
| 27 | items | `macro m($x:expr) {..}`, which is not stored, is told | **wrong** | **wrong** | right | **wrong** |
| 28 | items | Docs of fields and variants | **wrong** | right | **wrong** | right |
| 29 | items | Docs of impls, methods, associated consts and types | **wrong** | right | right | right |
| 30 | items | Docs of `use` and `extern crate` | **wrong** | right | **wrong** | right |
| 31 | items | Attributes of fields and variants | **wrong** | right | **wrong** | right |
| 32 | items | Attributes of impls and methods | **wrong** | right | **wrong** | right |
| 33 | items | Attributes of `use` and `extern crate` | **wrong** | right | **wrong** | right |
| 34 | items | Attributes of parameters and generic parameters | **wrong** | **wrong** | **wrong** | **wrong** |
| 35 | items | Attribute macros on functions, impls, methods, structs, traits, modules | **wrong** | right | **wrong** | right |
| 36 | items | Parameters of methods have rows with name, place and `self` | **wrong** | right | **wrong** | right |
| 37 | items | `self: Box<Self>` is a receiver | **wrong** | right | **wrong** | right |
| 38 | items | `unsafe extern "C" { safe fn .. }` is read, `safe` is told from `unsafe` | **wrong** | **wrong** | right | **wrong** |
| 39 | items | Visibility of `extern crate` | **wrong** | right | **wrong** | right |
| 40 | items | A macro call in an `extern` block has the conditions of the block | **wrong** | right | right | right |
| 41 | links | `use crate::name` finds a `#[macro_export]` macro | **wrong** | **wrong** | right | **wrong** |
| 42 | links | A `#[macro_export]` macro is not found at `crate::module::name` | **wrong** | **wrong** | right | **wrong** |
| 43 | links | Exported macros with the paths of edition 2015: at the root only | **wrong** | **wrong** | right | **wrong** |
| 44 | links | `use a::b::{self}` takes a module, enum or trait, nothing else | **wrong** | **wrong** | right | **wrong** |
| 45 | links | `use a::b::{self}` with the paths of edition 2015 | **wrong** | **wrong** | right | **wrong** |
| 46 | links | `use super::*` takes no macro without `#[macro_export]`, and an exported one from the root only | **wrong** | **wrong** | right | **wrong** |
| 47 | links | `use std::fmt::{self as format}` has the path `std::fmt` | **wrong** | **wrong** | **wrong** | **wrong** |
| 48 | links | `T::Out` of a parameter `T` is not taken for the module `T` | **wrong** | **wrong** | right | **wrong** |
| 49 | links | `Box<Tr>` without `dyn` leads to the trait | **wrong** | **wrong** | right | **wrong** |
| 50 | links | `Self` in `impl<D> Dims for D` is the parameter, not `enum D` | **wrong** | **wrong** | right | **wrong** |
| 51 | links | `Self` in `impl<T> Tr for T` | **wrong** | **wrong** | right | **wrong** |
| 52 | links | `Self` in a field of its own type | **wrong** | **wrong** | right | **wrong** |
| 53 | links | `::shapes::Lit` in edition 2015 | **wrong** | right | right | right |
| 54 | links | `::shapes::Lit` through `extern crate self as shapes` | **wrong** | right | right | right |
| 55 | links | An own `struct f16` wins over the primitive | **wrong** | **wrong** | right | **wrong** |
| 56 | links | `where K: ..` on a method reaches the parameter of the impl | **wrong** | **wrong** | right | **wrong** |
| 57 | links | A parameter of a generic associated type, in its bound and in an impl | **wrong** | **wrong** | right | **wrong** |
| 58 | links | The cause for `N` in `A<N>` names the const parameter | **wrong** | right | **wrong** | right |
| 59 | links | `impl !Tr for X` is not found as an impl of `Tr` | **wrong** | right | **wrong** | right |
| 60 | related | Two items with one key are an error that names them | **wrong** | **wrong** | right | **wrong** |
| 61 | review | What an own macro makes is stored, with links | **wrong** | right | **wrong** | right |
| 62 | review | A call that no rule fits is told, the items around it stay | **wrong** | right | **wrong** | right |
| 63 | review | A macro of a dependency, called by path or under another name | **wrong** | right | **wrong** | right |
| 64 | review | A macro of a dependency with the name of its crate, `use lamp::lamp;` | **wrong** | **wrong** | **wrong** | right |
| 65 | review | `$crate` of a dependency is not this package | **wrong** | **wrong** | **wrong** | right |
| 66 | review | `$crate` in tests is the library | **wrong** | **wrong** | **wrong** | right |
| 67 | review | A file mounted twice: written items at both places | **wrong** | **wrong** | **wrong** | **wrong** |
| 68 | review | A file mounted twice: made items, each by the macro of its place | **wrong** | **wrong** | **wrong** | **wrong** |
| 69 | review | A file shared by library and program, made items of both | **wrong** | **wrong** | **wrong** | **wrong** |
| 70 | review | `[patch.crates-io]` is followed | **wrong** | **wrong** | **wrong** | right |
| 71 | review | `[patch.crates-io]` without a lock file: the version is said to be a guess, or the call is a gap | **wrong** | **wrong** | **wrong** | right |
| 72 | next | A macro in the place of a type | **wrong** | **wrong** | **wrong** | **wrong** |
| 73 | review | `std::thread_local!`: items, or told as a gap | **wrong** | right | **wrong** | right |
| 74 | derives | `#[derive(Clone, PartialEq)]` makes impls | **wrong** | **wrong** | **wrong** | **wrong** |
| 75 | buildrs | `[lib] edition` counts | **refused** | **refused** | **refused** | **refused** |
| 76 | buildrs | A `[lib] path` that does not exist: the error names the file | **wrong** | **wrong** | **wrong** | **wrong** |
| 77 | buildrs | A `Cargo.toml` that cannot be read: an error with the reason | right | right | right | right |
| 78 | buildrs | An unknown `$TARGET`: one error, not one for each file | **wrong** | right | **wrong** | right |
|  |  | right of 78 | 2 | 33 | 47 | 38 |

Merged is behind the better of the two in 30: 4 (types), 9 (types), 12 (types), 16 (items), 17 (items), 18 (items), 19 (items), 20 (items), 22 (items), 23 (items), 24 (items), 25 (items), 26 (items), 27 (items), 38 (items), 41 (links), 42 (links), 43 (links), 44 (links), 45 (links), 46 (links), 48 (links), 49 (links), 50 (links), 51 (links), 52 (links), 55 (links), 56 (links), 57 (links), 60 (related)

Right in no version yet: 11 (types), 34 (items), 47 (links), 67 (review), 68 (review), 69 (review), 72 (next), 74 (derives), 75 (buildrs), 76 (buildrs)

## Downloaded packages

| Count | start | nomon | wren | merged |
|---|---|---|---|---|
| Gap: Attribute | 0 | 121 | 0 | 121 |
| Gap: NotFound | 0 | 268 | 0 | 250 |
| Gap: NotInPackage | 0 | 261 | 0 | 0 |
| Gap: NotOnDisk | 0 | 783 | 0 | 783 |
| Gap: OtherPackage | 0 | 237 | 0 | 237 |
| Gap: Procedural | 0 | 122 | 0 | 196 |
| Imports without a link | 71,376 | 71,327 | 70,801 | 71,336 |
| Macro calls | 0 | 73,184 | 0 | 78,260 |
| Macro calls: Expanded | 0 | 71,392 | 0 | 54,512 |
| Macro calls: Expanded by a macro of another package | 0 | 25,207 | 0 | 30,488 |
| Macro calls: ExpandedVersionGuess | 0 | 0 | 0 | 22,161 |
| Macro calls: Gap | 0 | 1,792 | 0 | 1,587 |
| Nodes | 780,802 | 1,085,121 | 805,716 | 1,099,812 |
| Packages parsed, linked and stored | 935 | 935 | 935 | 935 |
| Packages refused | 3 | 3 | 3 | 3 |
| rows: attribute | 103,542 | 254,384 | 104,816 | 261,449 |
| rows: field | 88,727 | 104,401 | 88,727 | 104,660 |
| rows: function | 70,435 | 88,483 | 70,435 | 88,627 |
| rows: impl | 71,032 | 115,821 | 71,032 | 119,642 |
| rows: import | 138,344 | 149,249 | 138,344 | 149,461 |
| rows: macro_call | 0 | 73,184 | 0 | 78,260 |
| rows: method | 164,323 | 234,312 | 164,334 | 241,388 |
| rows: named_type | 1,536,936 | 1,232,382 | 920,756 | 1,252,421 |
| rows: param | 52,776 | 469,233 | 52,776 | 480,052 |
| rows: struct | 24,245 | 30,132 | 24,245 | 30,353 |
| rows: syntax_edge | 1,073,603 | 1,379,636 | 1,074,163 | 1,398,124 |
| rows: trait | 3,920 | 4,560 | 3,920 | 4,562 |
| rows: type_impl | 0 | 93,383 | 0 | 97,222 |
| rows: type_relation | 560,525 | 798,994 | 550,724 | 814,475 |
| rows: type_use | 971,644 | 1,407,355 | 977,431 | 1,434,461 |
| types without a link: builtin | 128,333 | 186,709 | 128,247 | 188,821 |
| types without a link: const parameter | 0 | 7,022 | 0 | 7,022 |
| types without a link: glob? | 12,517 | 30,846 | 12,500 | 22,205 |
| types without a link: inside item | 94 | 91 | 92 | 91 |
| types without a link: macro | 96 | 4,288 | 96 | 4,288 |
| types without a link: macro? | 30,245 | 2,765 | 30,135 | 1,761 |
| types without a link: missed | 213 | 270 | 1 | 270 |
| types without a link: needs types | 48,279 | 78,742 | 33,951 | 79,078 |
| types without a link: not found | 5,764 | 15,773 | 5,680 | 6,258 |
| types without a link: other crate | 300,743 | 373,031 | 297,894 | 399,036 |
| types without a link: other kind | 465 | 1,370 | 51 | 762 |
| types without a link: through import | 6,544 | 7,485 | 6,502 | 7,142 |
| types without a link: trait `Self` | 0 | 0 | 13,445 | 0 |

Merged against each version. "Lost" is what that version has and merged does not.

|  | against start | against nomon | against wren |
|---|---|---|---|
| Nodes lost | 0 | 16,825 | 11 |
| ... but there under another ID | 0 | 16,825 | 0 |
| ... really lost | 0 | 0 | 11 |
| ... lost, of those written in a file | 0 | 0 | 11 |
| Nodes more | 319,010 | 31,516 | 294,107 |
| Nodes with the same ID and another kind | 0 | 0 | 0 |
| Links between items lost | 0 | 0 | 1,446 |
| ... gained | 0 | 0 | 897 |
| Type links lost | 293 | 70 | 1,840 |
| ... gained | 20,893 | 570 | 20,481 |
| ... that lead elsewhere | 0 | 0 | 2 |
| Rows of parameters, attributes, files lost | 0 | 0 | 0 |
| ... gained | 359,244 | 0 | 357,970 |
| Values of columns that differ | 24,628 | 11,309 | 2,418 |
| Types that read differently | 85,925 | 10,948 | 1,169 |
| Uses of types lost | 175 | 0 | 679 |
| Type links, all | 1,041,676 | 1,041,676 | 1,041,676 |
| Packages that parse in one version only | 0 | 0 | 0 |
| Packages refused by both | 3 | 3 | 3 |

## rustc

| Crate | rustc | start: missing / derived / extra | nomon: missing / derived / extra | wren: missing / derived / extra | merged: missing / derived / extra |
|---|---|---|---|---|---|
| anyhow-1.0.100 | 258 | 6 / 4 / 1 | 5 / 4 / 1 | 6 / 4 / 1 | 5 / 4 / 1 |
| hyper-1.7.0 | 282 | 12 / 18 / 0 | 0 / 18 / 0 | 12 / 18 / 0 | 0 / 18 / 0 |
| indexmap-2.14.0 | 1311 | 216 / 42 / 0 | 0 / 42 / 0 | 216 / 42 / 0 | 0 / 42 / 0 |
| itertools-0.14.0 | 1916 | 470 / 277 / 0 | 106 / 277 / 106 | 470 / 277 / 0 | 106 / 277 / 106 |
| petgraph-0.8.3 | 3362 | 576 / 640 / 0 | 0 / 640 / 0 | 576 / 640 / 0 | 0 / 640 / 0 |
| rayon-core-1.13.0 | 488 | 5 / 64 / 0 | 2 / 64 / 0 | 5 / 64 / 0 | 2 / 64 / 0 |
| reqwest-0.13.3 | 1007 | 796 / 131 / 0 | 0 / 131 / 84 | 796 / 131 / 0 | 0 / 131 / 84 |
| rustix-1.1.2 | 1110 | 835 / 111 / 0 | 835 / 111 / 0 | 835 / 111 / 0 | 835 / 111 / 0 |
| semver-1.0.27 | 228 | 0 / 77 / 0 | 0 / 77 / 0 | 0 / 77 / 0 | 0 / 77 / 0 |
| syn-2.0.100 | 3605 | 2059 / 0 / 0 | 0 / 0 / 0 | 2059 / 0 / 0 | 0 / 0 / 0 |
| thiserror-2.0.18 | 42 | 1 / 0 / 0 | 1 / 0 / 0 | 1 / 0 / 0 | 1 / 0 / 0 |
| tokio-1.52.3 | 546 | 119 / 61 / 0 | 4 / 61 / 0 | 119 / 61 / 0 | 4 / 61 / 0 |
| all |  | 5095 / 1425 / 1 | 953 / 1425 / 191 | 5095 / 1425 / 1 | 953 / 1425 / 191 |

## Reasons for what merged lacks

Written for merged = `7e044228e`: the code of nomon and lane `review`. Read it again when more lanes have landed: a loss that stays needs a new reason.

**Against nomon:** no node is really lost. 16,825 made nodes (impls and what is in them) have another ID, because `$crate` of a dependency was stored as `crate` and is now its name:
`impl crate::__private::Clone for ..` became `impl ::dyn_clone::__private::Clone for ..`. No node that is written in a file is among them. The 70 lost links of types lead to the same items under the new text (`crate::Any`, now
`::downcast::Any`), so they are also among the gained ones.

New in the counts: 22,161 calls are `ExpandedVersionGuess`. A downloaded package mostly has no `Cargo.lock`, so the version of its dependency is a guess, and now that is told. With them 76,673 calls are expanded (nomon 71,392).

**Against wren:**

- 11 nodes: methods without a body in an `impl` (fact 22, lane `items`).
- 1,446 links between items: 1,443 are links from an import to a macro, which merged does not find at the root of the crate (facts 41 to 43, lane `links`). The other 3 lead to the same module, once as
  its `mod x;` and once as its file.
- 897 links between items gained: 893 are links to a macro, and the ones looked at are **wrong**. `use super::*` takes every `macro_rules!` of the module, but Rust gives such a macro no path unless it has
  `#[macro_export]` (fact 46, lane `links`). So a gain in this row is not good by itself.
- 1,840 links of types: 1,035 are `Self` in an impl for a type parameter or in a field (facts 50 to 52), 538 belong to `where` bounds on a parameter of the impl (fact 56) or to a super trait with another
  number, 264 are `f16` in `half` (fact 55), and 3 are parameters of an associated type (fact 57). All lane `links`.
- 679 uses of types: 653 are the same `where` bounds, 26 are super traits whose number differs because merged counts a lifetime in front of them.
- 1,169 types read differently: mostly names in function pointers (fact 9), the kind of bracket of a macro in a type, and `FnOnce()` printed as `FnOnce`, which cannot be confused in valid Rust.

**`[patch]`:** the first form of this fact had no lock file. The fix of lane `review` reads the patch through the lock file, so the fact is now two: with a lock file the patch is followed (70), without one the version is marked as a guess (71).

**Against start:** 293 links and 175 uses of types, all of `where` bounds. A part are the same bounds under another number. The rest was not traced.

**rustc, extra:** 106 in `itertools` are impls for a type that a macro call writes, missing under one name and extra under another (fact 72). 84 in `reqwest` are in a file behind `#![cfg(feature = "http3")]`.
Both are described in `rustc-comparison.md`. start and wren have fewer extras only because they make no items from macros.

## In the app

One fact needs the app and is not in the table: after an edit of a macro that other packages of the workspace call, their made items must be current. nomon: **wrong**, they stay stale (`D15.12` of the check of nomon's final version,
2026-12-30). start and wren make no items from macros, so it does not apply to them. merged was not run for it; lane `app` should measure it.
