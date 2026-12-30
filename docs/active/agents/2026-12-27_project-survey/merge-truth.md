# Is the merged branch as right as the better of the two?

Four versions, measured by the same programs on the same machine: start `69c448be0`, nomon `796c51eca`, wren `789265879`, and merged `5d531013a`.
Written by lane `truth`; the tables are made by `tools/truth/report.sh`, so change the scripts and not this file (`head.md` and `tail.md` hold the text).

- **Facts:** 78 facts about small packages whose right answer was written by hand (`tools/truth/facts.pl`, sources in `cases.txt`). Each runs in every edition where it is valid Rust, and counts as right only if it is right in all of
  them. "refused" means that ploke gives an error for the whole package. The lane is the one of `MERGE.md` that should bring the answer; `next` is step 12.
- **Downloaded packages:** all packages in Cargo's folder on the build machine, parsed, linked and stored.
- **rustc:** items by kind and path. Merged is the output of `cargo xtask compare-rustc`, which has the saved output of build scripts; the others are measured with the rule and lists of `796c51eca`, which name the same items. "Missing" does
  not count what built-in derives write, "derived" is how much of that is missing, and "extra" is what ploke has and rustc does not.

The facts that can be tests of the merged branch are in `crates/ploke-db/tests/unit/truth.rs`. An ignored one names its lane; take the `#[ignore]` away when the lane lands.

## Run it again

In a worktree of one's own, on the commit to measure. The first command builds (1 to 3 minutes), the second measures and writes the tables (about 3 minutes).

```bash
T=docs/active/agents/2026-12-27_project-survey/tools/truth
mkdir -p crates/ingest/{ploke-transform,syn_parser}/examples
cp $T/cases.rs crates/ingest/ploke-transform/examples/truth_cases.rs
cp $T/packages.rs crates/ingest/ploke-transform/examples/truth_packages.rs
cp $T/rustc_new.rs crates/ingest/syn_parser/examples/truth_rustc.rs   # nomon only; rustc_old.rs for start and wren, neither for merged
```
```bash
V=merged; cargo build --release --locked -p ploke-transform --example truth_cases --example truth_packages && mkdir -p ~/keep/{bin,rustc} && for x in cases packages; do cp target/release/examples/truth_$x ~/keep/bin/$x-$V; done
```
```bash
COMMIT=<commit>; cargo --version; T=docs/active/agents/2026-12-27_project-survey/tools/truth; rm -rf ~/keep/tools; cp -r $T ~/keep/tools; rustc --edition 2024 -O $T/compare.rs -o ~/keep/bin/compare; cargo xtask compare-rustc > ~/keep/rustc/merged.txt; bash ~/keep/tools/run.sh merged; bash ~/keep/tools/report.sh $COMMIT > docs/active/agents/2026-12-27_project-survey/merge-truth.md
```

`cargo --version` only sends the command to the build machine, where `~/keep` is. A new machine has no `~/keep`. The programs of start, nomon and wren, with the lists of rustc, are saved on the main machine in `/tmp/m-truth-save1/a.txz` and `/tmp/m-truth-save2/b.txz`.
Only the checkout is sent to a build machine, so copy both to a folder `truth-keep` in it (do not commit that), then `cargo --version; mkdir -p ~/keep; for f in a b; do tar xJf truth-keep/$f.txz -C ~/keep; done`,
and `run.sh` for each of the three (2 to 3 minutes each). If those files are gone, do the second block for each version (`git switch --detach <commit>`; the copied files stay), and
copy `tests/rustc_items` of `796c51eca` to `~/keep/lists`. For the three, also build `truth_rustc` of `syn_parser` and copy it to `~/keep/bin/rustc-<version>`. **Run all four after `compare-rustc`:** it downloads packages, and what is linked depends on which packages are on disk. `NOTES=1 perl facts.pl <file>...` says why a fact is wrong, and `~/keep/cmp-nomon.txt` and `cmp-wren.txt` list every difference with its place.

## Facts

| No | Lane | Fact | start | nomon | wren | merged |
|---|---|---|---|---|---|---|
| 1 | types | 32 pairs of different types in one item have different IDs | **wrong** | right | right | right |
| 2 | types | 10 pairs of equal types in one item have one ID | right | right | right | right |
| 3 | types | `T: ?Sized` and `T: Sized` can be told apart | **wrong** | right | right | right |
| 4 | types | `U` of two associated types of one trait: two types, each linked to its own `U` | **wrong** | **wrong** | right | right |
| 5 | types | `for<'a>` is kept: function pointer, `dyn`, bound, `where` | **wrong** | right | right | right |
| 6 | types | `dyn Tr + 'a` and `impl Tr + 'a` keep the lifetime | **wrong** | right | right | right |
| 7 | types | `T: 'a`, `where 'a: 'b`, `trait X: 'a`, `type A: 'a` are stored | **wrong** | right | right | right |
| 8 | types | Array lengths `4usize`, `N`, `1 + 2` are kept | **wrong** | right | right | right |
| 9 | types | Names in `fn(first: u8, second: u16)` are kept | **wrong** | **wrong** | right | right |
| 10 | types | `impl Tr + use<'a, T>` keeps what it captures; `use<>` is not nothing | **wrong** | right | right | right |
| 11 | types | `impl Tr + use<..>` in edition 2015 | **refused** | **refused** | **refused** | right |
| 12 | types | `T: ~const Tr` is stored and differs from `T: Tr` (refused on purpose since `cbe14efdf`, as the stable rustc does) | **wrong** | **refused** | right | **refused** |
| 13 | types | In `<S as Tr<A>>::X`, `A` is an argument of the trait only | **wrong** | right | right | right |
| 14 | types | Types of files that no target reaches are not stored | **wrong** | right | right | right |
| 15 | types | Generic parameters of methods, traits, aliases, associated types; defaults of consts | **wrong** | right | right | right |
| 16 | items | `unsafe`, `const`, `extern "C"` of functions | **wrong** | **wrong** | right | right |
| 17 | items | `unsafe`, `const`, `extern "C"` of methods | **wrong** | **wrong** | right | right |
| 18 | items | `async` of functions and methods | **wrong** | **wrong** | right | right |
| 19 | items | `unsafe impl`, `unsafe trait` | **wrong** | **wrong** | right | right |
| 20 | items | `auto trait` | **wrong** | **wrong** | right | right |
| 21 | items | `impl !Tr for X` is told apart | **wrong** | right | right | right |
| 22 | items | A method without a body in an `impl` is stored | **wrong** in 2018, 2021 | **wrong** in 2018, 2021 | right | right |
| 23 | items | `trait A = B;`, which is not stored, is told | **wrong** | **wrong** | right | right |
| 24 | items | `const X: u8;` in an `impl`, which is not stored, is told | **wrong** | **wrong** | right | right |
| 25 | items | `static X: u8;`, which is not stored, is told | **wrong** | **wrong** | right | right |
| 26 | items | `fn f();`, which is not stored, is told | **wrong** | **wrong** | right | right |
| 27 | items | `macro m($x:expr) {..}`, which is not stored, is told | **wrong** | **wrong** | right | right |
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
| 38 | items | `unsafe extern "C" { safe fn .. }` is read, `safe` is told from `unsafe` | **wrong** | **wrong** | right | right |
| 39 | items | Visibility of `extern crate` | **wrong** | right | **wrong** | right |
| 40 | items | A macro call in an `extern` block has the conditions of the block | **wrong** | right | right | right |
| 41 | links | `use crate::name` finds a `#[macro_export]` macro | **wrong** | **wrong** | right | right |
| 42 | links | A `#[macro_export]` macro is not found at `crate::module::name` | **wrong** | **wrong** | right | right |
| 43 | links | Exported macros with the paths of edition 2015: at the root only | **wrong** | **wrong** | right | right |
| 44 | links | `use a::b::{self}` takes a module, enum or trait, nothing else | **wrong** | **wrong** | right | right |
| 45 | links | `use a::b::{self}` with the paths of edition 2015 | **wrong** | **wrong** | right | right |
| 46 | links | `use super::*` takes no macro without `#[macro_export]`, and an exported one from the root only | **wrong** | **wrong** | right | right |
| 47 | links | `use std::fmt::{self as format}` has the path `std::fmt` | **wrong** | **wrong** | **wrong** | right |
| 48 | links | `T::Out` of a parameter `T` is not taken for the module `T` | **wrong** | **wrong** | right | right |
| 49 | links | `Box<Tr>` without `dyn` leads to the trait | **wrong** | **wrong** | right | right |
| 50 | links | `Self` in `impl<D> Dims for D` is the parameter, not `enum D` | **wrong** | **wrong** | right | right |
| 51 | links | `Self` in `impl<T> Tr for T` | **wrong** | **wrong** | right | right |
| 52 | links | `Self` in a field of its own type | **wrong** | **wrong** | right | right |
| 53 | links | `::shapes::Lit` in edition 2015 | **wrong** | right | right | right |
| 54 | links | `::shapes::Lit` through `extern crate self as shapes` | **wrong** | right | right | right |
| 55 | links | An own `struct f16` wins over the primitive | **wrong** | **wrong** | right | right |
| 56 | links | `where K: ..` on a method reaches the parameter of the impl | **wrong** | **wrong** | right | right |
| 57 | links | A parameter of a generic associated type, in its bound and in an impl | **wrong** | **wrong** | right | right |
| 58 | links | The cause for `N` in `A<N>` names the const parameter | **wrong** | right | **wrong** | right |
| 59 | links | `impl !Tr for X` is not found as an impl of `Tr` | **wrong** | right | **wrong** | right |
| 60 | related | Two items with one key are an error that names them | **wrong** | **wrong** | right | right |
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
| 72 | next | A macro in the place of a type | **wrong** | **wrong** | **wrong** | right |
| 73 | review | `std::thread_local!`: items, or told as a gap | **wrong** | right | **wrong** | right |
| 74 | derives | `#[derive(Clone, PartialEq)]` makes impls | **wrong** | **wrong** | **wrong** | right |
| 75 | buildrs | `[lib] edition` counts | **refused** | **refused** | **refused** | right |
| 76 | buildrs | A `[lib] path` that does not exist: the error names the file | **wrong** | **wrong** | **wrong** | right |
| 77 | buildrs | A `Cargo.toml` that cannot be read: an error with the reason | right | right | right | right |
| 78 | buildrs | An unknown `$TARGET`: one error, not one for each file | **wrong** | right | **wrong** | right |
|  |  | right of 78 | 2 | 33 | 47 | 73 |

Merged is behind the better of the two in 1: 12 (types)

Right in no version yet: 34 (items), 67 (review), 68 (review), 69 (review)

## Downloaded packages

| Count | start | nomon | wren | merged |
|---|---|---|---|---|
| Gap: Attribute | 0 | 121 | 0 | 0 |
| Gap: BuildScript | 0 | 0 | 0 | 22 |
| Gap: Derive | 0 | 0 | 0 | 2 |
| Gap: NotFound | 0 | 268 | 0 | 2,665 |
| Gap: NotInPackage | 0 | 261 | 0 | 35 |
| Gap: NotOnDisk | 0 | 784 | 0 | 4,111 |
| Gap: OtherPackage | 0 | 239 | 0 | 90 |
| Gap: Procedural | 0 | 122 | 0 | 4,339 |
| Imports without a link | 73,919 | 73,464 | 73,325 | 72,626 |
| Macro calls | 0 | 75,733 | 0 | 173,233 |
| Macro calls: Expanded | 0 | 73,938 | 0 | 130,124 |
| Macro calls: Expanded by a macro of another package | 0 | 25,207 | 0 | 37,482 |
| Macro calls: ExpandedVersionGuess | 0 | 0 | 0 | 31,845 |
| Macro calls: Gap | 0 | 1,795 | 0 | 11,264 |
| Nodes | 788,343 | 1,098,503 | 813,383 | 1,299,138 |
| Packages parsed, linked and stored | 942 | 942 | 942 | 944 |
| Packages refused | 3 | 3 | 3 | 1 |
| rows: attribute | 104,371 | 257,793 | 105,909 | 271,275 |
| rows: field | 88,998 | 105,186 | 88,998 | 106,600 |
| rows: function | 71,152 | 89,344 | 71,152 | 90,847 |
| rows: impl | 72,183 | 118,765 | 72,183 | 203,072 |
| rows: import | 140,623 | 151,528 | 140,623 | 152,214 |
| rows: macro_call | 0 | 75,733 | 0 | 173,233 |
| rows: method | 165,913 | 238,235 | 165,924 | 312,519 |
| rows: named_type | 1,549,107 | 1,246,989 | 928,882 | 1,396,826 |
| rows: param | 53,222 | 475,312 | 53,222 | 589,310 |
| rows: struct | 24,391 | 30,504 | 24,391 | 31,182 |
| rows: syntax_edge | 1,084,461 | 1,397,653 | 1,085,030 | 1,583,633 |
| rows: trait | 3,957 | 4,597 | 3,957 | 4,626 |
| rows: type_impl | 0 | 95,968 | 0 | 0 |
| rows: type_relation | 564,520 | 809,606 | 554,727 | 959,549 |
| rows: type_use | 979,724 | 1,425,517 | 985,532 | 1,840,160 |
| types without a link: `Self` of a header | 0 | 0 | 0 | 9,892 |
| types without a link: builtin | 128,974 | 189,144 | 128,934 | 205,241 |
| types without a link: const parameter | 0 | 7,022 | 0 | 7,702 |
| types without a link: glob? | 12,517 | 30,846 | 12,500 | 22,684 |
| types without a link: inside item | 94 | 91 | 92 | 90 |
| types without a link: macro | 105 | 4,422 | 105 | 4 |
| types without a link: macro? | 34,933 | 2,765 | 34,823 | 2,943 |
| types without a link: missed | 213 | 270 | 1 | 7 |
| types without a link: needs types | 48,529 | 79,105 | 34,114 | 0 |
| types without a link: not found | 7,005 | 17,202 | 6,921 | 7,262 |
| types without a link: other crate | 319,443 | 395,033 | 316,546 | 472,709 |
| types without a link: other kind | 465 | 1,371 | 51 | 60 |
| types without a link: through import | 6,575 | 7,520 | 6,533 | 7,245 |
| types without a link: trait `Self` | 0 | 0 | 13,522 | 14,566 |
| types without a link: trait without link | 0 | 0 | 0 | 20,923 |

Merged against each version. "Lost" is what that version has and merged does not.

|  | against start | against nomon | against wren |
|---|---|---|---|
| Nodes lost | 13 | 19,031 | 13 |
| ... but there under another ID | 9 | 17,055 | 9 |
| ... really lost | 4 | 1,976 | 4 |
| ... lost, of those written in a file | 12 | 12 | 12 |
| Nodes more | 509,069 | 217,927 | 484,029 |
| Nodes with the same ID and another kind | 0 | 0 | 0 |
| Links between items lost | 906 | 1,411 | 0 |
| ... gained | 3,638 | 3,699 | 2,174 |
| Type links lost | 301 | 70 | 17 |
| ... gained | 50,201 | 50,708 | 49,020 |
| ... that lead elsewhere | 2 | 2 | 0 |
| Rows of parameters, attributes, files lost | 0 | 0 | 0 |
| ... gained | 362,089 | 0 | 360,585 |
| Values of columns that differ | 25,074 | 11,636 | 2,713 |
| Types that read differently | 86,646 | 11,940 | 1,097 |
| Uses of types lost | 179 | 0 | 26 |
| Type links, all | 1,317,080 | 1,317,080 | 1,317,080 |
| Packages that parse in one version only | 2 | 2 | 2 |
| Packages refused by both | 1 | 1 | 1 |

## rustc

| Crate | rustc | start: missing / derived / extra | nomon: missing / derived / extra | wren: missing / derived / extra | merged: missing / derived / extra |
|---|---|---|---|---|---|
| anyhow-1.0.100 | 258 | 6 / 4 / 1 | 5 / 4 / 1 | 6 / 4 / 1 | 0 / 0 / 0 |
| hyper-1.7.0 | 282 | 12 / 18 / 0 | 0 / 18 / 0 | 12 / 18 / 0 | 0 / 0 / 0 |
| indexmap-2.14.0 | 1311 | 216 / 42 / 0 | 0 / 42 / 0 | 216 / 42 / 0 | 0 / 7 / 0 |
| itertools-0.14.0 | 1916 | 470 / 277 / 0 | 106 / 277 / 106 | 470 / 277 / 0 | 0 / 8 / 0 |
| petgraph-0.8.3 | 3362 | 576 / 640 / 0 | 0 / 640 / 0 | 576 / 640 / 0 | 0 / 49 / 0 |
| rayon-core-1.13.0 | 488 | 5 / 64 / 0 | 2 / 64 / 0 | 5 / 64 / 0 | 2 / 8 / 0 |
| reqwest-0.13.3 | 1007 | 796 / 131 / 0 | 0 / 131 / 84 | 796 / 131 / 0 | 0 / 9 / 94 |
| rustix-1.1.2 | 1110 | 835 / 111 / 0 | 835 / 111 / 0 | 835 / 111 / 0 | 0 / 23 / 0 |
| semver-1.0.27 | 228 | 0 / 77 / 0 | 0 / 77 / 0 | 0 / 77 / 0 | 0 / 14 / 0 |
| syn-2.0.100 | 3605 | 2059 / 0 / 0 | 0 / 0 / 0 | 2059 / 0 / 0 | 0 / 0 / 0 |
| thiserror-2.0.18 | 42 | 1 / 0 / 0 | 1 / 0 / 0 | 1 / 0 / 0 | 0 / 0 / 0 |
| tokio-1.52.3 | 546 | 119 / 61 / 0 | 4 / 61 / 0 | 119 / 61 / 0 | 4 / 5 / 0 |
| cargo_metadata-0.22.0 | 669 | - | - | - | 0 / 113 / 0 |
| all |  | 5095 / 1425 / 1 | 953 / 1425 / 191 | 5095 / 1425 / 1 | 6 / 236 / 94 |

## Reasons for what merged lacks

Written for merged = `9853dd641`, with all parts of the two branches, and read again for `5d531013a`, which adds the lanes after them.

**New since `9853dd641`:**

- Facts 72, 75 and 76 are right: a macro in the place of a type, `[lib] edition`, and a `[lib] path` that does not exist. Two more packages can be read (`fxhash` 0.2.1, `erased-serde` 0.4.6): what does not parse there is a file
  that no target leads to.
- Fact 12 is refused on purpose now, as the stable rustc refuses it. It is the only fact where merged is behind wren.
- Fact 48 asked for no link of `T::Out`. Merged now links it to the associated type of the trait, which is what rustc means, so the checker takes that too. The answers of the other versions count as before.
- 13 nodes of wren are gone under their old ID, 12 of them written in a file (`syn`, `async-trait`). Each is there at the same bytes with a new ID: the header has a macro call in a type (`From<Token![_]>`), which is expanded now.

**Behind the better version:** fact 12, see above. In the packages, 4 links of types are behind wren: in `U: ArraySize<ArrayType<T> = Self>` merged keeps the arguments of the name `ArrayType` as text, so its `T` is no type and leads nowhere. All 4 are in
`hybrid-array`. The place is `generic_arg` in `syn_parser/src/parser/visitor/type_processing.rs` (`own_args`). A repair makes them arguments like all others; that changes the type model, a table and the IDs of such types, so it was not made here.

**Against nomon:**

- 19,031 made nodes are not there under their old ID. 17,055 of them (impls and what is in them) have another ID, because `$crate` of a dependency was stored as `crate` and is now its name: `impl crate::__private::Clone for ..` became
  `impl ::dyn_clone::__private::Clone for ..`. The other 1,976:
  - 1,925 have a macro call in a type of their name, and are there with the expanded type (`itertools`, `zerocopy`, `tracing-core`).
  - 48 are in `num_enum_derive`: `extra-traits` of `syn` is on only for its tests, so a normal build has no such impls. nomon took the features of the tests too.
  - 3 are in an example of `smithay-clipboard`, from a macro that only the examples switch on. The call is recorded as a gap.
- 1,411 links between items are lost, to macros, and the ones looked at were wrong in nomon: `use super::*` took every `macro_rules!` of the module, but Rust gives such a macro no path unless it has `#[macro_export]` (fact 46).
- 70 links of types are "lost" because the text of the type is new (`crate::Any` is now `::downcast::Any`). They lead to the same items and are also among the gained ones.
- 2 links lead elsewhere: `Self` in `impl<D> Dims for D` is now the parameter, as in wren (fact 50).

**Against wren:**

- Nodes: the 13 above. Links between items: none lost.
- 17 links of types: the 4 above, and 13 of super traits whose number differs, because merged counts a lifetime in front of them. The 26 uses of types are such super traits too.
- About 1,000 types read differently: the kind of bracket of a macro in a type, and `FnOnce()` printed as `FnOnce`, which cannot be confused in valid Rust.

**Against start:** 906 links between items, the macros of fact 46. 301 links and 179 uses of types, all of `where` bounds: a part are the same bounds under another number, the rest was not traced.

**Gaps:** 11,264 against 1,795 in nomon is not a loss. Derives and attribute macros are calls now, and those that a procedural macro would have to make (`Serialize`, `Error`, ..) are told as a gap; nomon was silent about them.
31,845 calls are `ExpandedVersionGuess`: a downloaded package mostly has no `Cargo.lock`, so the version of its dependency is a guess.

**Changes of the checker:** `[patch]` (facts 70 and 71) was one fact without a lock file, and is two since lane `review`. Fact 71 asks only calls of macros from a package; a built-in derive has no version to guess.

**rustc:** 6 are missing: 4 in `tokio` and 2 in `rayon-core`, all from `thread_local!` of the standard library. The 236 derived ones are left out on purpose: the traits
`StructuralPartialEq` and `TrivialClone`, and the hidden method of `Eq`, which only the compiler uses.
The 94 extra ones are in `reqwest`, in a file behind `#![cfg(feature = "http3")]`. start and wren have fewer extras only because they make no items from macros.

## In the app

After an edit of a macro that other packages of the workspace call, their made items must be current. That needs the app: check `D15.12` in `merge-app.md`, which lane `app` measures again.
