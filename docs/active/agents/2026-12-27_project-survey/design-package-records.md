# A record for each package: what others can see of it

2026-12-30, lane `std`. A proposal with a trial. Nothing of it is built.

**What for.** 57% of ploke's method calls stay open because a name comes from a package that was not read (lane `calls`). With `use serde::Serialize;` in a file, `vec.len()` is open: `Serialize` could have a `len`.
The record of `std` answers such questions for `std`. This page is about the same for all other packages, and for ploke's own.

**In short**

1. **One form, two sources.** A record holds names, types, traits, impls and signatures. Outside packages get one for each version and build, ploke's own after each edit.
2. **It is cheap.** All 564 packages below ploke: 29 MB of files, about a minute to make, once. `ploke-core`: 9 ms after it is parsed.
3. **An edit inside a body leaves the record the same**, byte for byte. This is so in the present form already.
4. **Names in another package are written as a path**, not as a number in the other file. So an edit in `ploke-core` does not make the records above it wrong.
5. **What functions do (steps) goes into a second file**, since it changes with each body and the first must not.
6. **Before the form is fixed:** in the code of five packages 60 to 70% of the expressions have a type today. Records can settle at most 9 to 18% more. As much again waits for unknowns inside a body.

## 1. The trial

The code that makes the record of `std` was changed to take any package, with the hand-written list for `std`, and run on every package of `Cargo.lock` that is on the disk: library only, features and `cfg` as Cargo uses them for the build.
Release build, 4 cores. One package after the other, each dropped before the next.

| | Packages | Records | Parsing | Making | Files | Opening all |
|---|---|---|---|---|---|---|
| All of `Cargo.lock` whose source is on the disk | 841 | 887 | 76 s | 8.4 s | 43 MB | 33 ms |
| Those below `ploke-tui` and `ploke-eval` | 564 | 607 | 51 s | 5.4 s | 29 MB | 23 ms |

- None was refused. 236 packages of the lock file have no source on the disk, since this build does not use them (`block2`, `clipboard-win`).
- Two records for one package: Cargo builds it once for the program and once for build scripts and macros, with other features. 97 packages have the same features in both, and one record is enough.
- Largest memory of the whole run: 841 MB. Half of the records are below 12 KB, nine in ten below 122 KB.
- "Opening" reads the head of the file. An entry is read when it is asked for.

| Package | Parsing, ms | Making, ms | File, KB | Types | Traits | Impls | Functions and methods |
|---|---|---|---|---|---|---|---|
| `ash` (the largest) | 1536 | 749 | 1923 | 2753 | 112 | 16252 | 14753 |
| `libc` | 313 | 92 | 539 | 437 | 0 | 1852 | 2157 |
| `tokio` | 559 | 87 | 453 | 776 | 100 | 1918 | 3721 |
| `syn` 2 | 296 | 62 | 308 | 365 | 20 | 2999 | 3452 |
| `rayon` | 147 | 57 | 305 | 273 | 30 | 968 | 1994 |
| `serde_core` | 200 | 47 | 213 | 73 | 23 | 627 | 1864 |
| `itertools` | 115 | 42 | 207 | 123 | 20 | 537 | 1002 |
| `cozo` | 860 | 38 | 202 | 323 | 17 | 955 | 1606 |
| `regex-automata` | 168 | 35 | 199 | 268 | 13 | 1016 | 2555 |
| `clap_builder` | 117 | 27 | 138 | 100 | 28 | 674 | 1403 |
| `ratatui` | 445 | 23 | 138 | 114 | 14 | 912 | 1424 |
| `serde_json` | 274 | 25 | 128 | 86 | 16 | 373 | 1386 |
| `chrono` | 104 | 19 | 106 | 89 | 6 | 573 | 1156 |
| `hyper` | 157 | 19 | 102 | 155 | 27 | 328 | 708 |
| `indexmap` | 47 | 17 | 100 | 45 | 7 | 337 | 802 |
| `hashbrown` | 61 | 15 | 89 | 68 | 5 | 316 | 619 |
| `http` | 79 | 13 | 79 | 71 | 5 | 493 | 724 |
| `reqwest` | 709 | 16 | 77 | 131 | 21 | 276 | 571 |
| `serde` | 256 | 16 | 70 | 54 | 1 | 97 | 621 |
| `uuid` | 33 | 4 | 24 | 19 | 2 | 173 | 287 |

**ploke's own**, with the same code:

| Package | Parsing, ms | Making, ms | File, KB |
|---|---|---|---|
| `ploke-core` | 50 | 9 | 54 |
| `ploke-db` | 393 | 25 | 138 |
| `syn_parser` | 866 | 134 | 582 |
| `ploke-tui` | 758 | 62 | 366 |
| `ploke-eval` | 1634 | 412 | 1851 |
| 19 packages together | 6.1 s | 0.86 s | 4.2 MB |

Their graphs without code are 294 MB in memory (lane `calls`).

**What the trial does not show**
- Names were not followed into the packages below. They stand in the record as they are written: 210,000 places name a type or trait of another package. Section 3 says what following them needs.
- 921 macro calls in 76 packages are not expanded. Each could make an impl, so each is a gap of its record. `wayland-protocols` has the most (106), then `read-fonts` (85) and `object` (63); `cozo` has 52, `ratatui` 51.
- Nobody has compared these records with rustc. The witness for `std` (rustdoc) has to learn to take packages, and comes first when this is built.

## 2. What is in it, and what the form of `std` lacks

Lane `calls` listed what a body asks of another package. Against the form as it is:

| Asked | Now |
|---|---|
| Types, aliases, unions, fields and variants with types, private ones too; traits; consts and statics; functions and methods with signatures | There |
| Impls with header, bounds, associated types, names and signatures of their items; the index "impls of trait T for head H" | There |
| Modules, and what each offers, with `pub use` | There inside one record. A `pub use` that leads to another package is dropped: **has to become a link** |
| Macros that others can call, with their text and the edition they are written in | **Missing** |
| Edition, features that are on, dependencies with the name used in the code | **Missing** |
| Macro calls that are not expanded, by the module, impl or item in which they stand | **Missing**, only counted |
| Methods in impls inside of functions, by name | **Missing** |
| Why something is not known, at the place where it is missing | **Missing.** The record has one list of texts with counts, `Ty::Outside` has only a path and `Ty::Open(None)` nothing |

Not in it: bodies, positions, documentation, tests and programs of the package.

What else has to change, because the code knows of one library only:
- A number (`StdId`) has no package. It becomes the pair (package, number).
- `Known` is one record. It becomes several, looked up by package.
- The names `std`, `alloc`, `core`, the preludes, and `Sized` and `Future` as things that the source must have, are true for `std` only.
- What is not from `std` is an error there. In a package it is the usual case.
- **A gap has to carry its cause.** One type for all of them, as in `TypeGap` of lane `calls`: which package has no record, which macro call, which syntax. An answer then says "open, because `foo` 1.2 was not read" and not "open".

## 3. How a record names something in another package

`fn send(x: http::Request<Body>)` in `reqwest` needs `Request` of `http`. Three ways:

| | A. A number in the other file | B. A path (chosen) | C. One file for the whole build |
|---|---|---|---|
| How | The file lists the hashes of the files below it, and then (3rd file, item 71) | (package, `request::Request`), as a table of names in the file. The number is looked up on the first use | All packages of a lock file numbered together |
| Who does it | rustc between crates: `CrateDep` has the name and hash (`Svh`) of the other crate, and `cnum_map` translates the numbers | rustc between two runs of the incremental build (`DefPathHash`), rust-analyzer (item by place in its container) | Whole-program tools |
| A change below | Every file above is wrong, also if nothing in it changes | Only a name that is gone or moved | All is made again |
| A missing package | Cannot be written | The name stands there, with "no record" as the cause | Cannot be made |
| Cost | None at use | One lookup for each foreign name that is asked, then kept | The most memory while it is made |

A is right where nothing changes, and for outside packages it would do. But then ploke's own packages need another form, and one form was the point. B costs a table. How large it gets is not measured: the 43 MB have the paths in them already, each text once in its file.

**What making a record needs from below.** `use http::prelude::*;` and then `Request`: only the names of `http` tell where it comes from. And a macro of `http` makes items here. Signatures below are not needed.
So records are made from the bottom up, and of those below only names and macros are asked.

## 4. The name of the file, and two fingerprints

**File name = hash of all that went in:** every source file read (also those that `include!` brings from a build script), features and `cfg` as Cargo uses them, edition, the release of Rust, the number of the form, and the *names fingerprint* of each package directly below.
Another version, or the same version with other features, is another file. A file that is not there leaves the package open: never "has no such trait".

**In the file, two fingerprints:**

| | Of what | Equal means |
|---|---|---|
| **Names** | Modules, names, visibility, `pub use`, exported macros with their text, features | No record above has to be made again |
| **All** | Names, and signatures, bounds, fields, impls, and what is missing | No body above can get another type |

Neither contains the fingerprints below it. Signatures are written out in Rust, so a change in `B` cannot change what `C` says, only what it means. Who uses both asks both.

**The trial with `ploke-core`:**

| Edit | The bytes |
|---|---|
| A comment, a line of documentation, a line in a body | The same |
| A public signature | Others |
| A private signature; a private function added, at the end or in the middle | Others |

The last line must not stay so: it is the most frequent edit that nobody outside can see. The rules:

1. **A private function, const or static is left out**, unless a type in the record needs its value. (Private *types* and fields stay: `Send` and drops depend on them.) rustc is building the same now, "what can be reached from outside" (`-Zpublic-api-hash`, a draft).
2. **`-> impl Trait`, `async fn`:** the bounds are in it, the hidden type is not. rustc looks into the body to see whether it is `Send`. ploke says "hidden" there, and that is a gap with its cause. If steps bring the hidden type later, it goes into the second file and its fingerprint.
3. **A const in a type,** `[u8; SIZE]`: if ploke can work out the value, the value is in the fingerprint, and not how it is computed. If it cannot, the text of the const goes in, and of each const and `const fn` that it names, also private ones. So this is the one case in which a body counts. GHC has the same rule: a body counts if others can see it.
4. **A trait's method with a body:** only that it has one.
5. **No positions and no order.** Inside a file items are numbered, so one new item moves all numbers after it. The fingerprint is therefore made of names and not of the bytes. rustc has found positions to be its hardest part here.
6. **A gap counts.** A macro call that could be expanded after an edit is another answer.

The fingerprint is taken from the value that is written, by patterns without `..`, so that a new field does not compile until someone says on which side it belongs (proposal of lane `calls`).

## 5. What a user of a record keeps

Only the place for it; not part of this work.

A fingerprint for the whole package says *whether* to look again, not *where*. A changed signature in `ploke-core` means 15 packages again today, 22 s (lane `calls`). So **each entry has a fingerprint too**, 16 bytes: the 288,000 types, traits, impls and functions of all 887 records together need 4.6 MB (methods count with their impl).

Then each body can keep the questions that it asked, with the fingerprint of the answer:
- the signature or fields of an item,
- which impls of trait `T` there are for the head `H`,
- which traits have an item called `len`,
- what a module offers under a name.

**"There is none" is an answer as well**, and has to be kept: a new trait with a `len` must reach the bodies that relied on its absence. GHC stores such "usages" for each module and rustc for each query.
They belong beside the types of a body, in the same cache, and not into Cozo. If the first version keeps only the package's fingerprint, it is right and only slower.

## 6. Steps: a second file

What a function calls, drops and hands over changes with its body. In the same file, each edit would change the record. So there is a second file, under the same name, with its own fingerprint, read only by whoever asks about steps. Demands on it that must not get lost:
- A step keeps its **type arguments** (`Vec<T>::push` with `T` as the own parameter, not "some `push`").
- Steps, not verdicts: nothing in it knows the deny list.
- A step that is not known says why, and a function says whether its list is complete.

### Are the types there? Measured before the form is fixed

The code of lane `calls` (`48078c7c1`) on the library of five packages, **without their tests**, as a dependency is compiled. Features: those of ploke's build for `serde_json` and `cozo`, `full` for `tokio`, the defaults for the other two.

| | Expressions | Have a type | Other package, at most | Unknowns | `std` | The rest | Bodies with all types |
|---|---|---|---|---|---|---|---|
| `regex-automata` | 48,151 | **70%** | 9% | 12% | 5% | 4% | 867 of 2,355 |
| `hashbrown` | 7,752 | **66%** | 13% | 14% | 0% | 6% | 90 of 681 |
| `serde_json` | 18,192 | **65%** | 12% | 12% | 1% | 10% | 217 of 1,400 |
| `tokio` | 50,706 | **62%** | 13% | 14% | 6% | 6% | 1,003 of 3,676 |
| `cozo` | 80,661 | **60%** | 18% | 10% | 0% | 12% | 285 of 1,588 |

- **"Other package":** a type or signature from it, a trait of it that could have the method, or a name that is not certain. This is the most that records can settle. A few of these doubts are about `std` or about macros in a body, and what is settled can wait for an unknown next.
- **"Unknowns":** `Vec::new()`, `None`, numbers, closures. rustc solves these by letting later code decide.
- **"The rest":** several candidates at once, a type that is written in a form that is not read, macro calls.
- **"Have a type" is what ploke says. Nobody has compared these types with rustc in these five packages.**

**With the tests it looks worse, and that is misleading:** 42% for `hashbrown`, 60% for `regex-automata`. Tests use other packages (`rand`, `quickcheck`), and macro calls in tests that are not expanded make 7,700 answers in `regex-automata` doubtful. So a record, and later the steps of a package, have to be made from the library as a dependency, never with its tests.

**What follows:**
- Records alone do not get a package to complete steps. With records and unknowns together the table allows 88 to 93% at the very most.
- For the bodies of `std`, `design-outside-compared.md` says: stop and decide if more than 5% of the steps stay unknown. Steps are not expressions, but no package here is near it.
- So the order is: records, then unknowns, then steps. The form of the steps can be written down now, but should not be filled before unknowns are there. The same program can be run again after each piece.

## 7. Where the files lie, and who may write them

A record is an input of the deny list check. Whoever can write one can say "this package has no such impl".

- **The parent makes all of them**, with its own code, from the sources. Also for a child: the child's changed `ploke-core` is read by the parent. A record that a child made for itself is never used.
- They lie **outside of the workspace**, in a folder of ploke's data that the settings of a workspace cannot move.
- **The name does not protect.** It says what went in, not what is inside. The checksum in the file finds damage, not a forger.
- A child that runs as the same user can write everywhere that the parent can. So either the system keeps it out (another user, or a folder mounted read-only), or the parent keeps the list "file, hash of its content" in memory and compares it after each run of a child. Reading and hashing 29 MB should take well below a second (not measured). **Until the first exists, the second is needed.**
- Nothing is made in the background that a check then takes for granted: a record that is missing is a gap, the parent makes it before the check, and says how long that takes.
- **Old files:** those of outside packages stay until no lock file names them; of ploke's own only the last few.

What is written in Cargo's registry folder is trusted here only as far as Cargo compares it. The hash of all sources is in the name, so a changed file gives another record; whether the build used the same files is question C2 of the independent design.

## 8. What rustc stores for the same purpose

`rustc_metadata`, `rmeta/mod.rs`, read 2026-12-30:

| rustc | Here |
|---|---|
| `CrateHeader`: "just enough information to determine if we should load the `CrateRoot` or not": system, name, whether it is a macro package | The head of the file: name, key, two fingerprints |
| `CrateDep`: name, hash, the hash for the host, private or not | The table of packages below, without a hash |
| `LazyArray`, `LazyTable`: an entry is decoded when asked | `List<T>`, the same |
| `TraitImpls`: for each trait its impls with the simplified self type | The index by trait and head |
| `generics_of`, `explicit_clauses_of`, `fn_sig`, `type_of`, `impl_trait_header`, `module_children_reexports`, `visibility`, `macro_definition` | Entries of types, traits, impls, functions, macros |
| `optimized_mir`, only for generic and inline functions | The second file, for all functions |
| Positions, documentation, attributes, lints | Not here |

Fingerprints: rustc today has one hash for a crate. The draft "relink, don't rebuild" ([issue 158844](https://github.com/rust-lang/rust/issues/158844), [PR 156940](https://github.com/rust-lang/rust/pull/156940)) makes one of what can be reached from outside.
It has two warnings for us: positions of public items still count, so some edits in bodies do too; and the running code of macro packages is part of what others see. GHC (`GHC/Iface/Recomp.hs`) has had hashes for each declaration, usages for each module and a separate hash for instances for years. Sections 4 and 5 follow GHC more than rustc.

## 9. Alternatives as a whole

| | For | Against |
|---|---|---|
| **1. Keep the graphs in memory** (no files) | Nothing to build for own packages. `calls` can use it in a full index | 294 MB for ploke alone, all of it again at each start, and 564 packages on top |
| **2. Rows in Cozo** | One place for everything | Measured before: 7 GB at the peak, and nothing more was clear. A child's database would have the records in it |
| **3. rustdoc JSON or `.rmeta`** as the source | Right by definition | Needs a nightly compiler and a build of each package; the owner wants neither in the product. As a judge: yes |
| **4. Records** (chosen) | One form for `std`, packages, own ones. Small, and only what is asked is read | A second form beside the graph, which has to be kept equal. The judge is rustdoc, and for own packages the graph itself |

For 4 there is a cheap test that needs no rustc: `calls` in a full index asks the graphs, and in a rescan the records. Both have to give the same types for all 19 packages.

## 10. Order, if this is accepted

1. The causes of gaps as a type, and (package, number) in place of `StdId`. Nothing else changes; `std` gives the same answers.
2. Names of other packages as a table; links for `pub use`; macros, edition, features, unread calls.
3. The witness from rustdoc for about 20 packages, before anybody uses a record.
4. Files with key and fingerprints; the rules of section 4, each with an edit as its test.
5. ploke's method calls with records. **Measure: how many of the 57% are settled.** Stop and look if it is less than half.
6. Own packages in a rescan, with lane `calls`.

**For the owner, none of it urgent:** whether a first index may take a minute longer for the records of all packages, or whether they are made when first asked. And whether a child runs as another user, which would make section 7 simple.

**What I am least sure of:** how many names of other packages are found once they are followed; macros that make items (921 calls) sit in 76 packages, and `cozo` is one of them; and rule 3 of section 4, for which I have no count.

### Where the time goes, and what can be kept (measured 2026-12-31, nothing of it built)

All 927 records of a full run over ploke (`count-calls --packages`), one after the other, release build, 4 cores:

| Step | Seconds |
|---|---|
| Reading the packages (870 of the 927; the others have only macros) and expanding their macros | 81.3 |
| Making the records out of the graphs | 13.0 |
| Looking up what each package can reach | 1.0 |
| Writing the records as bytes, 47 MB | 0.65 |
| Loading them from the bytes | 0.02 |
| Not measured | about 6 |

It is spread widely: the 20 slowest packages take 23 s, the 100 slowest 49 s. Some are read twice, because they are built with different features or in two versions (`chrono-tz` 3.2 and 2.9 s).

**What a record depends on.** If all of these are the same, the record is:
- the package: name, version and checksum from the lock file, or for a path the content of its files
- the features and the `cfg`s that are on, and the target
- the release of the compiler, as `std` and `cfg(version(..))` depend on it
- what its build script has printed (`cfg`s) and the files that it has written
- the records of the packages below it, by their own sums (section 4 has the finer rule: only the names in them)
- the form of the records and the state of the reader, as another reader finds more

For downloaded packages only the last one changes while somebody works on their own code. So a second run would have to make those of ploke's own packages alone. The numbers of packages in a record are its own (`Record::from_bytes` puts in those of the run), so a file does not depend on the order in which packages were read.

## Found on the way

- **`tokio` with the feature `fs` cannot be read as a package of its own** (`resolve_types_and_bodies`): "multiple type candidates for `JoinHandle`". `src/fs/file.rs` has `use super::mocks::JoinHandle;` under `cfg(test)` and `use crate::blocking::JoinHandle;` under `cfg(not(test))`. Both are kept for a package with tests. Without tests it is read. The same pair in a project of a user would stop its index, so this is a fault and not only a gap. It is in the lane of `calls`.

## How it was measured

- Records: a changed copy of `record_of` on `wren/m-std` (`a7b15fb6e`), each package once. Parsing uses all cores, making one. "Below ploke" is `cargo tree -p ploke-tui -p ploke-eval -e normal,build`.
- Fingerprints: a copy of the repository, one edit in `crates/ploke-core/src/compilation_unit.rs` at a time, the files compared.
- Types: `resolve_types_and_bodies` for the library target, every expression counted but the name in front of a call. Tests were taken out in a copy: `test` inside of `cfg(..)` replaced by `any()`, which is never true. If several causes meet in one type, it is in no column (below 0.1%). The packages were told that rustc 1.101.0 built them, so macros of `std` are expanded.
