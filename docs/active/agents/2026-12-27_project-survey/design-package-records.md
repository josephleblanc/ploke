# A record for each package: what others can see of it

2026-12-30, corrected on 2026-12-31 after a [review](reviews/design-package-records.md) (last section). **State of 2 January 2027:** records of all outside packages are built and merged, as files with keys, and the app and `check-reach` use them (how: [design-outside-signatures.md](design-outside-signatures.md)). Not built: the two fingerprints and those of each entry (sections 4 and 5), a file of steps for packages (section 6), records of ploke's own packages, what acts without being named, and a result that is kept for each version of a package.

**What for.** Before there were records, 57% of ploke's method calls stayed open because a name came from a package that was not read (lane `calls`). With `use serde::Serialize;` in a file, `vec.len()` was open: `Serialize` could have a `len`.
The record of `std` answers such questions for `std`. This page is about the same for all other packages, and for ploke's own.

**In short**

1. **One form, two sources.** A record holds names, types, traits, impls and signatures. Outside packages get one for each version and build, ploke's own after each edit (not built: they are read as code).
2. **It is cheap.** All 564 packages below ploke: 29 MB of files, about a minute to make, once. `ploke-core`: 9 ms after it is parsed.
3. **An edit inside a body leaves the record the same**, byte for byte. This is so in the present form already.
4. **A record holds only what its name covers.** Its key covers everything that was read for it, and all packages below. Two packages are the same only by identity (name, version, source, build), never by the name of the library.
5. **What functions do (steps) goes into a second file**, since it changes with each body and the first must not. Not built: only functions of `std` have steps, and these are in the record itself.
6. **What acts without being named is in it, as yes or no:** a global allocator, a panic handler, code that runs before `main`. Not built.
7. **Before the form is fixed:** in the code of five packages 60 to 70% of the expressions have a type today. Records can settle at most 9 to 18% more. As much again waits for unknowns inside a body.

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

**What the trial does not show** (it is of 30 December)
- Names were not followed into the packages below. They stood in the record as they are written: 210,000 places name a type or trait of another package. They are followed now, and section 3 says what that needs.
- 921 macro calls in 76 packages are not expanded. Each could make an impl, so each is a gap of its record. `wayland-protocols` has the most (106), then `read-fonts` (85) and `object` (63); `cozo` has 52, `ratatui` 51.
- Nobody had compared these records with rustc. `compare-rustc` now compares what ploke says with them (`--methods`, `--types` and `--bodies` with `--records`). The witness for `std` (rustdoc) still takes no packages.

## 2. What is in it, and what it lacks

Lane `calls` listed what a body asks of another package. Against the form as it is on 2 January 2027:

| Asked | Now |
|---|---|
| Types, aliases, unions, fields and variants with types, private ones too; traits; consts and statics; functions and methods with signatures | There |
| Impls with header, bounds, associated types, names and signatures of their items; the index "impls of trait T for head H" | There |
| Modules, and what each offers, with `pub use` | There, as a finished list, also of what comes from another package: see below |
| Macros that others can call, with their text, the edition they are written in, and the package that `$crate` means | Only the name. The rest is read from the source of the package when a macro is expanded |
| Edition, features that are on, packages below with the name used in the code | Not in the record. They decide its key |
| Macro calls that are not expanded, by the module, impl or item in which they stand, also in bodies; derives and attributes that are not expanded, on types *and traits* | There for calls outside of functions (`unread`). A type or trait with an unread derive or attribute says that it is not complete (`is_partial`). Code that is not read makes the whole package open |
| Impls inside of functions and in `const _` | There since 31 Dec. Those in `const _` are like any other. Those in functions have header and names of items, so a question that they can answer is open, and not "no". Reading them in full comes with the types of bodies |
| What acts without being named | **Missing**, see below. Our own code is checked for it (`xtask/src/reach/unsafety.rs`) |
| Why something is not known, at the place where it is missing | There: an open type or bound has a number, and `Gap` says for it which name, macro or form was not read |

Not in it: bodies, positions, documentation, tests and programs of the package.

The code knew of one library only. Since then:
- A number (`StdId`) is the pair (package, number).
- `Known` has several records, looked up by package.
- The names `std`, `alloc`, `core`, the preludes, and `Sized` and `Future` as things that the source must have, are true for `std` only.
- What is not from `std` is an error there. In a package it is the usual case.

**What a module offers.** Without the rule below, this gives another function than rustc (rustc ran it):
```rust
// a:     pub use other::*;   fn run() {}          // private, and it hides other::run
// ours:  fn run() { /* opens a door */ }
fn main() { use a::*; run(); }                    // rustc: our run, not other::run
```
> **What a module offers is worked out once, in its own package, with all of its names, private ones too. The record holds the finished list.** (Built: `known/tree.rs`.)

- An entry is: name, namespace, and the item that it leads to (package and number). A name that two globs bring with different items is there with both, since using it is an error. This is how rustc writes it (`module_children_reexports`, `ambig_module_children` in `rmeta/encoder.rs`).
- A link "`*` of `other`" with the names that it does *not* bring would do the same. It leaves the rule about hiding to each reader, and saves nothing once the key covers all below.
- If a glob leads to something that is not known (no record, a macro call that is not expanded), the list says so: "there can be more, because of `other` 1.2". Then each name that is not in it is open. The private names of the module that would hide one of them go along, so that `a::run` stays a sure "no".
- `pub use inner::Direction`, where a derive in `inner` is not expanded: `Direction` is known as a type, and the derive can also have made a function or macro of that name. The `use` brings no other name (`ImportKind::Single` in `rustc_resolve/src/imports.rs`), so the list stays finished, and only this name is unsure (`ExportTo::Hidden(Hidden::Unsure)`). If it is not known as a *type*, the list stays open, since who asks for a trait takes the list as all. Before 2027-01-01 each such name opened the whole list, and `ratatui::prelude` was open for this reason alone.
- Private functions, consts and `use` lines are not needed otherwise. They have done their work when the list is finished. (The functions and consts are still in the record, see rule 1 in section 4.)

**What acts without being named.** A program calls only `quiet::nothing()`, and still code of `quiet` runs (rustc ran both):
- `#[global_allocator] static A: Loud = Loud;`, private. Each `Box::new` runs it.
- `#[used] #[link_section = ".init_array"] static A: extern "C" fn() = before;`, private. It runs before `main`.

So a record needs a part that is **always there** (not built): global allocator, handler for failed allocations, panic handler, items that others fill in (`#[eii]`), functions with an exported name (`#[no_mangle]`, `#[export_name]`), statics with `#[link_section]` or `#[used]`. Each is "none", a list of paths, or "not known" with the cause. rustc has the first four in `CrateRoot` (`has_global_allocator`, `has_alloc_error_handler`, `has_panic_handler`, `externally_implementable_items`), and the names in `exported_non_generic_symbols`. Whoever asks looks through *all* packages of the program (`inject_allocator_crate`).

## 3. How a record names something in another package

`fn send(x: http::Request<Body>)` in `reqwest` needs `Request` of `http`. Three ways:

**Changed on 31 Dec: A, not B.** The key of section 4 makes a record again whenever a number in one below can move, so paths protect from nothing. The reasons are in design-outside-signatures.md, section 9. What follows is how it was weighed before.

| | A. A number in the other file | B. A path | C. One file for the whole build |
|---|---|---|---|
| How | The file lists the hashes of the files below it, and then (3rd file, item 71) | (package, `request::Request`), as a table of names in the file. The number is looked up on the first use | All packages of a lock file numbered together |
| Who does it | rustc between crates: `CrateDep` has the name and hash (`Svh`) of the other crate, and `cnum_map` translates the numbers | rustc between two runs of the incremental build (`DefPathHash`), rust-analyzer (item by place in its container) | Whole-program tools |
| A change below | Numbers move, also if nothing changes that others see | Only a name that is gone or moved. (Whether the *record* is still right is the question of the key, section 4) | All is made again |
| A missing package | Cannot be written | The name stands there, with "no record" as the cause | Cannot be made |
| Cost | None at use | One lookup for each foreign name that is asked, then kept | The most memory while it is made |

A is right where nothing changes, and with the key of section 4 it would do for outside packages. But then ploke's own packages need another form, and one form was the point. B costs a table. How large it gets is not measured: the 43 MB have the paths in them already, each text once in its file.

**"Package" is an identity and never a name:** name, version and source as in the lock file, with the features, and whether it is built for the program or for build scripts. rustc: `StableCrateId`. The name of the library is not enough (rustc ran it):
```rust
// a 1: macro door => $crate::act()  (opens a door)      a 2: pub fn act()  (harmless)
// b (on a 1): pub use a::door;                          ours (on a 2 and b):  b::door!()      rustc: act of a 1
```
The code put `::a` for `$crate`, and the reader took its own `a`, which is a 2. Where the name of the library could mean another package, the made code now has a name with the version (`a·1·0·0`). What the design asks for:
- The file has a table of **all packages below**, not only the direct ones, each with identity and key. A name in the record is (place in this table, path). rustc writes all of them too (`encode_crate_deps`). Built with less: the file has the keys of the packages that it names and of those that are loaded with it, and its key covers all.
- By which name the code of a package calls another one is a second table, and only the direct ones are in it. Built: these names are in the key and not in the file.
- `$crate` stays `$crate` in the text of a macro. What it means is the package of that macro. In code that a macro has made, it is a place in the table and no text. Not built: it is a name there.

**Items without a path.** An item in a body is named as in rustc (`DisambiguatedDefPathData`): path of the function, kind and name, and a number among those that are equal. A private helper function moves none of these.

**What making a record needs from below: all of it.** Names, since `use http::prelude::*;` and then `Request` says nothing about where it comes from; macros, since they make items here; and signatures. The first version of this page said "signatures below are not needed". That was wrong: `known.with`, called while a record is made, expands an alias and fills in a default of another package. So records are made from the bottom up, and each is made from finished ones.

## 4. The key, and two fingerprints

> **A record may hold only what its key covers. Whoever uses it compares the key.**

The key is built, the fingerprints are not (`known/kept.rs`, `Packages::key_text`).

The first version had the *names* of the packages *directly* below in the key. Both limits were wrong (rustc ran it):
```rust
// b:  pub type Slot = Soft;             later: = Hard;       // the names are the same
// c:  pub fn slot() -> b::Slot { .. }                        // its text never changes, but its record says `Soft`
c::slot().clear()                                             // Soft::clear before, Hard::clear after
```
The same happens with a default argument, with the value of a const, and through a package in the middle that has only `pub use a::*`. rustc refuses the old `c` beside the new `b`: E0460.

**The key is a hash of:**

| Part | What |
|---|---|
| Who | Name, version, source; for the program or for build scripts |
| Its source | **A finished download:** the checksum or the revision in the lock file. No file is opened. **Everything else** (`path`, `[patch]`, a folder of `cargo vendor`, a changed copy): its folder, and the content of each file that was read |
| How it is built | Features; all `cfg`s that are on, so also the target by name, `debug_assertions`, `panic` and those of `RUSTFLAGS` |
| What its build script said and wrote | `cfg`s, variables, and the files in `OUT_DIR` by content |
| What it reads besides | Variables of `env!` and `option_env!`; files of `include!`, `include_str!`, `include_bytes!` outside of its folder. Built for files |
| The tools | Release *and commit* of Rust, the key of the record of `std`, the hash of our reader, what stood in for a macro package |
| **All packages below**, not only the direct ones | Of a finished download its key. Of a package that can be edited its fingerprint "All" (below); as built, its key too. And by which names the direct ones are called |

This is `Fingerprint` of Cargo (`deps`, `local`) and the crate hash of rustc (`upstream_crates` in `rustc_middle/src/hir/map.rs`).

- **Two steps, as in Cargo.** Which files and variables are read is only known after reading. So the *name of the file* is the hash of what is known before. The rest stands as a list with hashes in the head of the file, as in the dep-info of Cargo, and is hashed again before each use. For a finished download the list is nearly always empty. *The key* should be the hash of both, and is what others write down. As built, the key is the name of the file, without the list.
- **On loading,** the packages below have to be those that the build has now. Their keys are in the name of the file, so with one difference the record is not found. This is E0460 of rustc.
- **Why "All" and not the key for packages that can be edited** (not built: today such an edit makes the records above again)**:** an edit in a body of `ploke-core` changes its key, but nothing that a record above can have asked. "All" is everything that a record says, and a record above is made from records only. So it is as safe as the key and stops early. A changed signature makes all records above again. Finer is only section 5, which is rustc's way.
- **A finished download is trusted as Cargo trusts it.** Cargo checks the archive when it unpacks it, and never the unpacked folder. That is enough in the normal run. In the check it is enough because the gate has a `CARGO_HOME` of its own that nobody else can write ([design-gate.md](design-gate.md), 4.6). A folder of `cargo vendor` is checked by Cargo, but only when it compiles, so for us it counts by content.
- Two builds of one package share a record only if all of this is equal, also what lies below. That 97 packages have equal features in both is not enough.

A file that is not there leaves the package open: never "has no such trait".

**In the file, two fingerprints** (not built)**:**

| | Of what | Equal means |
|---|---|---|
| **All** | Everything in this file: what modules offer, signatures, bounds, fields, impls, macros, what acts without being named, and what is missing | No record above changes. No body above gets another *type*, if "All" is equal in every package that it reaches |
| **Steps** | The second file (section 6) | What a call reaches is the same too |

A third one of the names alone is gone. It was there to say "no record above has to be made again", and that is not so.

**Equal "All" is not enough for "clear".** `store` 1.1 can have the signatures of 1.0, and `flush` now deletes a file. Then types stay, and the check walks again.

**The trial with `ploke-core`:**

| Edit | The bytes |
|---|---|
| A comment, a line of documentation, a line in a body | The same |
| A public signature | Others |
| A private signature; a private function added, at the end or in the middle | Others |

The last line must not stay so: it is the most frequent edit that nobody outside can see. The rules for the fingerprint (not built; private functions and consts are still in the record):

1. **A private function, const or static is left out**, unless a type in the record needs its value or it acts without being named (section 2). What it hides from a glob is in the finished list already. (Private *types* and fields stay: `Send` and drops depend on them.) rustc is building the same now, "what can be reached from outside" (`-Zpublic-api-hash`, a draft).
2. **`-> impl Trait`, `async fn`:** the bounds are in it, the hidden type is not. rustc looks into the body to see whether it is `Send`. ploke says "hidden" there, and that is a gap with its cause. If steps bring the hidden type later, it goes into the second file and its fingerprint.
3. **A const in a type,** `[u8; SIZE]`: if ploke can work out the value, the value is in the fingerprint, and not how it is computed. If it cannot, the text of the const goes in, and of each const and `const fn` that it names, also private ones. So this is the one case in which a body counts. GHC has the same rule: a body counts if others can see it.
4. **A trait's method with a body:** only that it has one.
5. **No positions and no order.** Inside a file items are numbered, so one new item moves all numbers after it. The fingerprint is therefore made of names and not of the bytes. rustc has found positions to be its hardest part here.
6. **A gap counts**, and what is left out by these rules is counted in the record. A macro call that could be expanded after an edit is another answer.

The fingerprint is taken from the value that is written, by patterns without `..`, so that a new field does not compile until someone says on which side it belongs (proposal of lane `calls`).

## 5. What a user of a record keeps

Only the place for it; not part of this work, and not built.

A fingerprint for the whole package says *whether* to look again, not *where*. A changed signature in `ploke-core` means 15 packages again today, 22 s (lane `calls`). So **each entry has a fingerprint too**, 16 bytes: the 288,000 types, traits, impls and functions of all 887 records together need 4.6 MB (methods count with their impl).

Then each body can keep the questions that it asked, with the fingerprint of the answer:
- the signature or fields of an item,
- which impls of trait `T` there are for the head `H`,
- which traits have an item called `len`,
- what a module offers under a name.

**"There is none" is an answer as well**, and has to be kept: a new trait with a `len` must reach the bodies that relied on its absence. GHC stores such "usages" for each module and rustc for each query.
They belong beside the types of a body, in the same cache, and not into Cozo. If the first version keeps only the package's fingerprint, it is right and only slower.

## 6. Steps: a second file

Not built for packages. The record of `std` has the steps of its functions in itself (`Code::Steps`): that source changes only with the toolchain.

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
- **In the check they are made by the gate** ([design-gate.md](design-gate.md), 4.8). What follows is for the time until the gate exists.
- They lie **outside of the workspace**, in a folder of ploke's data that the settings of a workspace cannot move.
- **The name does not protect.** It says what went in, not what is inside. The checksum in the file finds damage, not a forger.
- A child that runs as the same user can write everywhere that the parent can. So either the system keeps it out (another user, or a folder mounted read-only), or the parent keeps the list "file, hash of its content" in memory and compares it after each run of a child. Reading and hashing 29 MB should take well below a second (not measured). **Until the first exists, the second is needed.** Neither is built.
- Nothing is made in the background that a check then takes for granted: a record that is missing is a gap, and `check-reach` makes it and waits before it answers.
- **Old files:** those that nobody has used for 30 days are deleted, and those of another reader after one day (`remove_unused`).

What is written in Cargo's registry folder is trusted as far as Cargo trusts it, see section 4. In the check the gate has such a folder of its own.

## 8. What rustc stores for the same purpose

`rustc_metadata`, `rmeta/mod.rs`, read 2026-12-30:

| rustc | Here |
|---|---|
| `CrateHeader`: "just enough information to determine if we should load the `CrateRoot` or not": system, name, whether it is a macro package | The head of the file: what it is, the reader, the keys. The key is the name of the file |
| `CrateDep`: name, hash, the hash for the host, private or not | The keys of the packages that the record names, and of those loaded with it |
| `LazyArray`, `LazyTable`: an entry is decoded when asked | `List<T>`, the same |
| `TraitImpls`: for each trait its impls with the simplified self type | The index by trait and head |
| `generics_of`, `explicit_clauses_of`, `fn_sig`, `type_of`, `impl_trait_header`, `module_children_reexports`, `visibility`, `macro_definition` | Entries of types, traits, impls, functions. Of macros only the name |
| `optimized_mir`, only for generic and inline functions | The second file, for all functions (not built) |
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

## 10. Order, corrected after the review

1. *(done)* The causes of gaps as a type, and (package, number) in place of `StdId`.
2. *(done, but for what acts without being named)* **What was wrong, in memory and without files:** the finished list of what a module offers; a package by its identity, also for `$crate`; impls and unread places in bodies; what acts without being named. Each with its program above as the test.
3. **The judge, before anybody uses a record.** Small packages compiled by rustc: one in the middle that only passes things on, two versions of one package, an edit below. Then rustdoc for about 20 real ones. And the hashes of source files that rustc writes into the `.rmeta`, for all downloads: was that what we read what was built?
4. *(done in another way)* Items of other packages stay numbers (section 3), and the keys of the packages below are in the file.
5. *(files and keys done, fingerprints not)* Files with key and fingerprints. Each part of the key has an edit as its test: the record is made again. Each line of "the bytes" in section 4 has one too: it is not. **No file is written before 2 and 4 hold.**
6. *(done)* ploke's method calls with records. (Measured in memory: from 25.6% to 80.7% with an answer.)
7. Own packages in a rescan. Not built: they are read as code.

**For the owner, not urgent:** whether a child runs as another user, which would make section 7 simple.

**What I am least sure of:** macros that make items (921 calls) sit in 76 packages, and `cozo` is one of them; and rule 3 of section 4, for which I have no count.

### Where the time goes, and what can be kept (measured 2026-12-31, before there were files)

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

**What a record depends on** is the key in section 4. For downloaded packages only the reader and the compiler change while somebody works on their own code. So a second run makes only those of packages that can be edited, and what is above them, if they have changed. The numbers of packages in a record are its own (`Record::from_bytes` puts in those of the run), so a file does not depend on the order in which packages were read.

**Why the numbers differ from run to run** (887, 927, 701): they are runs over different lock files and different choices of packages. The lock file went from 1,110 to 1,078 packages on 2026-12-31. Counted with `cargo tree` on `c1f950ba1`: the normal build of the whole workspace has 673 packages in 697 forms (features, program or build script), with tests 746 in 775. How each run got its exact number I did not follow up.

## Found on the way

- **`tokio` with the feature `fs` cannot be read as a package of its own** (`resolve_types_and_bodies`): "multiple type candidates for `JoinHandle`". `src/fs/file.rs` has `use super::mocks::JoinHandle;` under `cfg(test)` and `use crate::blocking::JoinHandle;` under `cfg(not(test))`. Both are kept for a package with tests. Without tests it is read. The same pair in a project of a user would have stopped its index. On 2 January a small program with such a pair is read, and the call on the type is "can't tell" (ran). `tokio` itself was not tried again.

## How it was measured

- Records: a changed copy of `record_of` on `wren/m-std` (`a7b15fb6e`), each package once. Parsing uses all cores, making one. "Below ploke" is `cargo tree -p ploke-tui -p ploke-eval -e normal,build`.
- Fingerprints: a copy of the repository, one edit in `crates/ploke-core/src/compilation_unit.rs` at a time, the files compared.
- Types: `resolve_types_and_bodies` for the library target, every expression counted but the name in front of a call. Tests were taken out in a copy: `test` inside of `cfg(..)` replaced by `any()`, which is never true. If several causes meet in one type, it is in no column (below 0.1%). The packages were told that rustc 1.101.0 built them, so macros of `std` are expanded.

## Review

[Review of 2026-12-31](reviews/design-package-records.md). "Ran" means that I ran a program of my own with rustc 1.101, and "source" that I looked the place up.

| Finding | Answer | Where |
|---|---|---|
| 1 The key covers only names, and only directly below | Right (source: `upstream_crates`, `Fingerprint.deps`, and our `known.with`). Keys of all below. For packages that can be edited "All" in place of the key, which is as safe and stops early. The fingerprint of names has lost its use and is gone | 4 |
| 2 A glob brings names that rustc hides | Right (ran, also with `pub(crate)`). The finished list and not a link with exceptions: the reason for a link was that an edit below leaves the file, and that has gone with finding 1 | 2 |
| 3 The global allocator disappears | Right, and it is one of a group. Ran: a private static in `.init_array` runs before `main` and nobody names it. Added, with exported names | 2 |
| 4 "Package" is the name of a library | Right. Identity; table of all below; `$crate` is no text | 3 |
| 5 Own inputs missing in the key | Right, all six | 4 |
| 6 Use before the judge | Right. Order changed, and the three small programs are in the judge | 10 |
| Table "wrong or open": impls in functions, derives | Right | 2 |
| Contradictions: signatures below; direct names; `pub use` dropped; names as paths; header; 887 and 43 MB | Right. All corrected here. `pub use` is followed in the code, and for globs wrongly. The numbers are explained in part | 2, 3, 4, below 10 |
| Departures "change": hash, E0460, `CrateDep`, children, facts | Changed, all five | 2, 3, 4 |
| Departures "keep" | Kept | |
| Unclear: is what we read what was built? | A judge can tell from the `.rmeta`, step 3. It is no input of the key, since a build can write in `target/` | 10 |
