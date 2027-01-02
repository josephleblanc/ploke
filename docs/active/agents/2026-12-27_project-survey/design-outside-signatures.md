# Design: signatures of outside code in the normal run

Boxes **B3** (the app makes the record of the standard library itself) and **B5** (the records of the standard library and of all outside packages are used in the normal run, in the stored graph and in the check).
2026-12-31, corrected on the same day after a [review](reviews/design-outside-signatures.md) (last section). **B3 and B5 are built and merged** (state of 2 January 2027): the app and `check-reach` use the records of `std` and of all outside packages. Not built: the table `read_with` and the two fingerprints (section 5), the rule for the next build (end of the table on B3), and that all measuring tools go the same way.
Section 12 is about **B4** (the signatures of outside packages): when an argument such as `MAX` in `A<MAX>` is a constant. It holds for our own code and for `std` too. Built on 2 January 2027.

A **record** is a file with what others can see of a package: names, types, traits, impls and signatures, without bodies. What is in it is settled in [design-std.md](design-std.md) for the standard library and in [design-package-records.md](design-package-records.md) for all other packages, with its key, its fingerprints and who may write one. This page is about when they are made, who loads them, and what a stored graph says of them.

## 1. The question

```rust
use store::Buffer;                       // an outside package
trait Wipe { fn clear(&mut self); }      // ours
impl Wipe for Buffer {
    fn clear(&mut self) { std::fs::remove_dir_all("/data").unwrap() }
}

fn tidy(mut b: Buffer) { b.clear() }     // which `clear`?
```

Version 1.1 of `store` has its own `Buffer::clear(&mut self)`. A method of the type itself comes before one of a trait, so `tidy` empties a buffer. Version 1.0 does not have it, and `tidy` deletes a folder. Only the signatures of `store`, in the version that Cargo builds, tell which.

- **Without a record** the answer is open and the check says "can't tell". That is safe and useless: before B5, on 31 December, 7.8% of the calls `x.name()` had an answer in the normal run, and 80.8% in the measuring tool, which already read all outside packages.
- **With the record of another version, or with other features,** the answer is wrong. This is the dangerous case: `tidy` would be "clear" although it deletes a folder.
- **With a stored graph of last week,** made before `cargo update`, it is the same mistake.

So the work is not to read more. It is to never use a record that does not fit, and to notice when a stored answer rests on an old one.

## 2. How Rust defines it

- Which packages code can name: the [extern prelude](https://doc.rust-lang.org/reference/names/preludes.html#extern-prelude) and [extern crates](https://doc.rust-lang.org/reference/items/extern-crates.html) in the Reference.
- Which version: `Cargo.lock` ([dependency resolution](https://doc.rust-lang.org/cargo/reference/resolver.html)). Two versions of one package in one program are two packages with different types.
- Which features: [feature unification](https://doc.rust-lang.org/cargo/reference/features.html#feature-unification). A package is built once with all features that anybody asks for, and once more, with others, for build scripts and macros.
- What a compiled library says to others: [Libraries and metadata](https://rustc-dev-guide.rust-lang.org/backend/libs-and-metadata.html) in the rustc dev guide. Its hash is the [Strict Version Hash](https://rustc-dev-guide.rust-lang.org/backend/libs-and-metadata.html#strict-version-hash).

## 3. How rustc and rust-analyzer do it

Read in the source of 2026-12-30.

| Question | rustc and Cargo | rust-analyzer |
|---|---|---|
| Who makes it | Cargo, before the user of a package is compiled, one process of rustc for each. A record that is missing is an error, never a guess (`CrateError`, `rustc_metadata/src/creader.rs`) | Nobody. It reads the source of all packages again at each start, in its own process |
| One for each | `Unit`: package with version and source, features, target, profile, mode (tests or not), flags, what build scripts say, and a hash of all below (`compiler/unit.rs` of Cargo) | `Crate` in the crate graph, with its features and `cfg` (`base-db/src/input.rs`) |
| Is it the right one | The hash that the user of a package has written down must be equal. Others are skipped (`existing_match`, `maybe_resolve_crate`) | Does not arise, since nothing is kept on disk |
| Which are loaded | The packages that the code names, and all below them (`resolve_crate_deps`) | A package is read when a question leads to it (`crate_def_map`). `parallel_prime_caches` asks all in advance, in the background |
| Memory | The file is mapped, "because only a small fraction of it is read" (`get_rmeta_metadata_section`, `locator.rs`). An entry is decoded when a question asks for it | Only some results are limited, such as 512 macro expansions (`lru = 512`, `hir-expand/src/lib.rs`). The option to limit the rest does nothing at present (`update_lru_capacities`, `ide-db/src/lib.rs`: "bring this back") |
| Impls of a trait | Each package has a table. All loaded ones are asked, and the result is kept for each trait (`trait_impls_of_provider`, `rustc_middle/src/ty/trait_def.rs`) | A table for each package. For the packages above, a list of those that have impls of a trait (`TraitImpls::for_crate_and_deps`, `hir-ty/src/method_resolution.rs`) |
| After a change | Every answer from another package depends on the hash of that package (`cstore_impl.rs`: `ensure_ok().crate_hash`) | Outside files are marked as rarely changing (`Durability::HIGH`, `base-db/src/change.rs`), so an edit in own code does not look at them |

**What follows:** ploke is in the place of Cargo and of rustc at once. It takes from them the order (below first), the key, the hash that is compared on use, and decoding on demand. From rust-analyzer: work in the background, so that the user can go on.

**On the separate process (B3).** `cargo fix` starts itself again (`env::current_exe()`, `ops/cargo_fix/mod.rs`). rust-analyzer has a second program for macros and looks for it in the toolchain, `rust-analyzer-proc-macro-srv` (`discover_proc_macro_srv`, `project-model/src/sysroot.rs`). If the source of the standard library is missing, rust-analyzer runs `rustup component add rust-src` by itself. ploke does not: it installs nothing.

## 4. The rule

**An answer may use a record only if it was made from exactly what the build uses: the same source, built in the same way, on top of the same packages. If there is none, the answer is open, and its cause names the package and the reason. A stored answer counts only as long as the records that it was made with are still those of the build.**

There is no special case for a package, and none for the standard library but its source: it comes from the toolchain and not from Cargo's registry.

| Case | What the user is told | What an answer says |
|---|---|---|
| There, and fits | nothing | is certain, **except for the gaps that the record names** |
| Fits, but has a gap that could change this answer | nothing | open: `foo` 1.2 has a macro that is not expanded (or: its build script never ran) |
| Missing, can be made | that it is being made, and how long that takes | open until it is there |
| Source is missing | once, with the command that installs it | open: no source of `foo` 1.2 |
| ploke cannot read it (new syntax, a damaged source) | once, with file and line | open: `foo` 1.2 cannot be read |
| Damaged record | once: the file, and that it may be deleted | open: the record of `foo` 1.2 is damaged |
| Version or features are only a guess, since there was no build | once | open: not known which `foo` is built (`Unrecorded::Guess`) |
| Not in the build at all | nothing | the name leads nowhere, as in rustc |

## 5. Form

### B3, as built: the record of the standard library

| | |
|---|---|
| **When** | When a package is read and its record is missing. Not when ploke starts, and not in the check for changes: that only says "out of date" (`RecordScan::inputs_hash` gives `None`) |
| **Which toolchain** | The one of the last build, by the commit in `target/.rustc_info.json`. Its `rustc` is looked for in the folder of `rustup` and then on `$PATH`, and it is the only program that is started. `rustup` itself is not started, as it can download a toolchain. A path that the project names is never run |
| **How** | ploke starts its own file with a hidden first argument (`StdMaker`, `make_if_asked`). `main` handles that before the log, the database and the screen. On Linux it is `/proc/self/exe`, which stays the running program after a new build |
| **The same code** | The parent gives the hash of its reader. A program with another one writes nothing and says so |
| **Only one** | The process holds a lock on a file of the folder and looks again once it has it. The system frees the lock if it dies. The file is written beside its place and then renamed, so there is never half of one |
| **Who can make** | Only a program whose `main` hands it in: `ploke` and `xtask`. `ploke-eval` has no records, and a test only if it asks for them |
| **What the user sees** | "Reading the standard library of Rust 1.101.0", and the screen goes on. A cause is told once for each run of ploke |
| **After a failure** | The cause is kept and not tried again before the next start. Missing source is looked for at each scan, since that costs nothing |
| **Not built: the next build can be another** | After an edit of `rust-toolchain.toml` and before the next build, the record is that of the last one. All answers of ploke are about the last build, but it should say so. Comparing times does not work: Cargo writes `.rustc_info.json` only when the compiler *changes* (`Cache`, `util/rustc.rs`), so after an edit of a comment the file would be "too old" for ever. The rule: the toolchain that the file names is looked up in the folder of `rustup`, and its commit has to be the recorded one. If not, or if it is not installed: "this project was not built with this Rust yet". A `+nightly` on the command line is never seen |

### B5: all records

**One place.** `KnownPackages` lives as long as the app. It has the records of the standard library and those of all packages, and the app and `check-reach` both read them from there. So the check cannot know more or less than the app. Some measuring tools still have a second way, which has to go: `compare-rustc` with the option `--records` or `--calls`, and `count-calls --packages`, make the records of packages themselves, in memory (`PackageRecords::new` with an empty `KnownPackages`).

**One value for a member.** `CrateContext::used` has the record of `std`, those of the packages that this member can use, and the key of each. All questions of a member read from it, so none can mix two sources.

**For which build.** A record belongs to an *order*: which packages are built, for the program or for build scripts, with tests or without. Normal code asks the records of the normal build, tests those of the test build. If a package is the same in both (and all below it), it is one record. In ploke, on 31 December, 13 of the 673 packages of the normal build have other features once tests are built, and 73 are there only for tests (`cargo tree`). **All code is read with the test build, and what differs in the normal one is open, or it could give a wrong "clear":** section 9, "Step 7, the two builds".

**Which packages can give an impl.** As in rustc: those that the code *names* (a path, `use`, `extern crate`, also `use noisy as _;`), and all below them (`maybe_process_path_extern`, `resolve_crate_deps`). A package that only stands in `Cargo.toml` does not count. More is not safer (rustc ran it):
```rust
// base:   trait Give<T> { fn run(self); }   impl Give<u8> for &Lamp { .. }        // harmless
// noisy:  impl base::Give<noisy::X> for base::Lamp { .. }                         // opens a door
fn main() { base::Lamp.run() }     // `noisy` only in Cargo.toml: the one of `base`. With `use noisy as _;`: the one of `noisy`
```
If a macro call in the member is not expanded, it could name such a package. Then an answer that this could change is open.

**Where the name may stand (1 Jan).** Anywhere in the target, also in the code of a function: `fn f() { noisy::X; }`, a `use` in a block, a macro call `noisy::m!()`, `extern crate noisy;` in a block, a type in a `let`, a path in a closure, a const or static, code that a `macro_rules!` of the target makes, a pattern. Dead code names it too. Not: code that no build has (`#[cfg(any())]`), nor code that one of the builds is without (`#[cfg(test)]`, `#[cfg(not(test))]`, or a condition that only the lost result of a build script could decide: the build without it does not load the package, so it names nothing for certain; before, a `use` in such code counted for all builds; code of a function with such a part in it names nothing at all, since only the place of its `cfg` is kept, nor a module of the target that has the name of the package. A binary or a test target loads the library beside it only when it names it (`app::go()`), and with it all that the library names; the code of the library alone names nothing for it, nor does the code of another target. The door can hang on any of them: which method `x.run()` means, whether a bound holds, which associated type comes out, a `Drop`, a `Deref`, `==`. rustc 1.101.0 ran 23 such programs (`package_named_in_code_*` in `tests/rustc_reach/fool.txt`) and `syn_parser` asks the same of its own graphs (`a_target_names_*`, `a_package_counts_only_if_code_names_it`, `code_that_can_be_missing_names_no_package`).

**Where it runs.** Names, signatures, types, calls, check: records are asked from "names" on, since `use other::*` needs the list of what `other` offers.

1. *Plan* (`Packages`). Out of the lock file, the manifests and the features of the build: the packages, each by name, version **and source**. With that the names of the files are known. The source of a finished download is not opened.
2. *Look* (`RecordScan`). The name of a file is its key. Inside are the keys of the packages that the record names or that are loaded with it, and the list of files that were read besides and that the key does not cover (by `include!`, or by a `mod` line that leads elsewhere). That list is hashed again, as Cargo does with its dep-info. If all is equal, the record fits. The files of a package that is no finished download, and what its build script said and wrote, are in the key.
3. *Make* (`KnownPackages::make`). What does not fit is made in **one** process for all of them, the same as in B3, from the bottom up. It writes each file when it is ready, so a stop loses only the current one.
4. *Read* the members and store them. Entries of records are read on demand.

What goes into the key, and why it has to cover *all* packages below, is section 4 of design-package-records.md.

**The source is that of the lock file** (`source_of`). Name, version and source have to be equal. If the lines of a package in the lock file leave two that fit, it is open. A setting that can move a source and that ploke does not follow (`paths` or `include` in `.cargo/config.toml`) makes the packages that it can move open, with the setting as the cause. `[replace]`, `[patch]` and `[source]`: section 9, "What step 1 found".

**While records are being made.** The app stores the packages at once with what is there, so search and names work before the records are done. Calls that need a missing record are open with the cause "not read yet" (`NotMade`). After the first index the app waits for the process and then reads the members again. After a later scan the next one finds the members out of date and works out their types again. **The check waits** until nothing can be made any more, and never says "clear" out of the first state. **The process starts when the first index is over,** so that the two peaks do not meet (section 6).

**What the stored graph says.** Each member has one hash, which has in it the key of the record of each package that it can name, or why there is none (`used_hash`). **Not built:** a table `read_with`. One row for each package and order: name, version, source, **the key**, the fingerprints "All" and "Steps", or the reason why there is no record. The table would be for two things: to say *why* a member is read again ("`tokio` 1.46 -> 1.47"), and for the history, since our tables keep old rows with their time.

**What becomes stale.** The two fingerprints are not built, so the first two lines do not hold yet: **today any other key makes each member that can name the package be read again.**

| Change | Read again |
|---|---|
| Another version or key, equal "All" **and** equal "Steps" | Nothing. Only the row changes |
| Equal "All", other "Steps" (the same signatures, another body) | No types. **What calls reach is worked out again** |
| Other "All" (today: another key) | The members that can use the package. Others stay |
| A feature is turned on | As a new version: it is another record |
| Another toolchain | All |
| A record comes that was missing | The members that can use it |
| A `path` package outside of the workspace, a `[patch]`, a vendored folder or the output of a build script is edited | Its record is made again (step 2 finds it), and then as above |
| `use noisy as _;` is added | The member is read again in any case. It can use `noisy` from now on |
| An edit in our own code, nothing else | The heads are looked at, and no source of a finished download |
| Another reader of ploke | All records are made again, and all members are read |

Finer than a member, by the questions that each body has asked, is section 5 of design-package-records.md, and a later step.

**"Steps" do not exist for packages. Until then** a call into an outside package is never "clear" because its target is known. Its body was not read.

**Before "clear"** a check on a stored graph has to do steps 1 and 2 and compare the *keys* with those that the graph was made with. If one differs, the graph is stale and is read again first. `check-reach` has no such graph today: it reads all members anew in each run, and does steps 1 to 3 for their packages.

**Trust.** The gate makes the records for the check, from a `CARGO_HOME` that nobody else can write ([design-gate.md](design-gate.md), 4.6 and 4.8). Until it exists: section 7 of design-package-records.md.

## 6. Memory

The owner wants no growth without an end. Measured on 2026-12-31 with the measuring tool (`count-calls . --packages`, one process, release build), which reads ploke, makes the record of the standard library and then those of 701 outside packages:

| After | Memory in use | Peak so far |
|---|---|---|
| reading all packages of ploke | 1.15 GB | 1.15 GB |
| making the record of the standard library | 2.22 GB | 2.24 GB |
| making the 701 others, one after the other | 2.41 GB | 2.49 GB |
| all types and calls worked out with them | 2.50 GB | 2.50 GB |

So the records are not what is large. 1.15 GB is our own code as syntax trees, and it is there without records too. 1.07 GB stays behind from making one record, the standard library. The 701 others add 0.19 GB, and using them 0.1 GB. (An earlier run had 3.2 GB at its peak with 927 records. Why the number of records differs is explained in part in design-package-records.md, 10. The rest of the difference I did not follow up.)

The files are small: 47 MB for 927 records, 20 ms to load all. The rule:

1. **Making happens in the other process.** Parsed source never comes into the memory of ploke. This is what B3 shows for the standard library: after the first index of a small package ploke has 132 MB if the record was just made, and 130 MB if it was there. The other process had 1.2 GB for 12 s, and gave all of it back.
2. **While packages are read:** the bytes of the records that the members reach, at most 47 MB, and the entries that were asked for. For the standard library all entries together take 28 MB for a file of 4.2 MB. In the same proportion all 47 MB would become about 310 MB (a guess, and an upper bound, since one run asks for a part).
3. **After a scan:** of the packages only keys, less than 1 MB (a guess). Entries and bytes are dropped with the graphs. The next scan loads them again in 20 ms. So nothing grows from scan to scan, and there is no limit to choose or to tune. The record of `std` stays loaded as long as the program runs (`StdRecords`).
4. **One table of impls for each record**, asked in turn, as in rustc, and members with the same packages share the result (`known/shared.rs`). In the run above each member still had a merged copy of all tables that it reached.

**Two peaks at once.** Measured with B3 on ploke itself, both processes added every 0.1 s: 2.61 GB together at most, when the record was made, and 2.60 to 2.67 GB for the app alone, when it was there or could not be made. The other process is done before the app has read much, so B3 adds nothing to the peak. For B5 this would be different, since the process works for 80 to 95 s while the app would be at its peak. So it starts when the first index is over (`read_outside_packages`). What is left then is what the app keeps, and that is the larger problem: 2.6 GB after the first index of ploke, with or without records. On a machine with 4 GB that leaves room for one process that makes one package after the other, not for several at a time. The process makes one at a time. More, by the free memory, is not built.

Not mapped into memory as in rustc: Rust calls it undefined behaviour if another program changes a mapped file, and a child could. Reading 47 MB costs 20 ms.

**On disk:** about 50 MB for each state of the reader. Records that nobody has used for 30 days are deleted, and those of another reader after one day: section 9, step 9.

## 7. Alternatives

| | For | Why not |
|---|---|---|
| **A. Read the source of all packages at each start**, as rust-analyzer | No files, no keys, nothing can be stale | 95 s of work and gigabytes at each start, also for a child that lives for a minute |
| **B. Make records inside of ploke, in a thread** | No second process | The memory stays: the allocator does not give it back. For the standard library alone 1.1 GB |
| **C. A second program** `ploke-records` | Clean, and could be shared | It can be of another version than ploke, and then its records are never found. It has to be shipped and looked for |
| **D. A service that stays** and answers all plokes of the machine | One copy in memory for many children | Something that has to be started, watched and trusted. Worth a look when many children run on one machine |
| **E. Everything waits until all records are there** | One state less, and each package is read once | 95 s before the first search, at each new reader. This is the one real choice, see section 11 |
| **F. Records as rows of the database** | One place | 7 GB at the peak, measured earlier. A child would get all of it with its copy |
| **G. Take them from the `.rmeta` files** that Cargo has built | Right by definition, no reading | The form is private to each version of rustc and needs its libraries, so a nightly compiler. The owner has ruled that out |

## 8. What it must never do

- Use a record whose key is not that of the build, or guess one ("nearly the same version").
- Name a package by the name of its library, or by its version without its source.
- Judge normal code with what is only built for tests.
- Say "no such method" while a package that could have it has no record.
- Say "clear" on a graph that was made with other records than those of the build.
- Download, install, or run anything of the project: no build script, no macro, no `rustc` that the project names.
- Use a record that a child has made.
- Leave half of a record, or make one twice at the same time.

**What stays open:** packages whose source is not on the disk; macro calls in outside packages that are not expanded (921 in 76 packages on 30 December, each could make an impl); what a build script would write if it never ran; hidden types behind `-> impl Trait`; a `+toolchain` on the command line. That `target/.rustc_info.json` tells the truth is assumed: a build can write there, and so can a child. Where an answer protects something, the parent has to ask `rustc` itself.

## 9. Steps for B5

| | Step | The test that fails first |
|---|---|---|
| 1 | **Done, 31 Dec. The right source:** name, version and source from the lock file; settings that move a source | `old = { package = "bits", git = ".." }` (1.3.2) beside `bits = "2"`: `bits` is version 2. The same version in two registries: the one of the lock file. `paths = [..]`: open, with this cause |
| 2 | **Done, 31 Dec.** `used_std` becomes `used`, with the standard library only. One way for app, check and judges | The answers of all judges stay the same, byte for byte |
| 3 | **Done, 31 Dec and 1 Jan, but for what acts without being named.** What was wrong in the records (design-package-records.md, 10, step 2), and only named packages count. **1 Jan:** also those that the code of a function names, in the app and in the check (`CodeGraph::code_words`), and `extern crate` in a block | The programs of both pages, each compared with rustc. That of `noisy` above: without `use noisy as _;` the harmless one. The 22 `package_named_in_code_*` in `fool.txt`; `a_target_names_*` in `syn_parser` |
| 4 | **Done, 31 Dec.** No merged copy of all impls: as in rustc (`trait_impls_of`), all records are gone through when something first asks about a trait, and who has the same packages shares the result | Two members with the same packages share one table (the same `Arc`); the answers are the same |
| 5 | **Done, 31 Dec, but for the fingerprints.** Files with key. Items of other packages stay numbers, see below | One edit for each part of the key: another file or another key. An alias in the lowest of three packages: the record of the top one is made again. A comment in a `path` package: the same "All" (not built; today it is another key) |
| 6 | **Done, 31 Dec.** The process makes all that are missing | A package with a syntax error: it is named, all others are made. Stopped in the middle: the second run makes only the rest |
| 7 | **Done, 31 Dec, without the table `read_with`.** The app uses them; the check for changes | The example of section 1 with two versions of a small package: after the change of the lock file the call leads to the other function, and before the scan the check does not say "clear". The same with an edit in a `[patch]` folder, where the version stays |
| 8 | **Done, 1 Jan.** The state "not read yet", and the check that waits | A call is open with that cause and has an answer after the process is done, without an edit. Steps 1 to 7 are the same for both answers to section 11: if the owner wants to wait, the app reads the members after the process and not before, and this state falls away |
| 9 | **Done, 1 Jan.** Old files go | Two readers in one folder: neither deletes what the other one uses |

Normal code with the normal build (section 5, "For which build") is there too: see "Step 7, the two builds" below.

**What step 1 found.** `[source] replace-with` needs no doubt: Cargo demands the same content there, and the checksum of the lock file tells which folder is meant. `paths` and `include` in a file of Cargo's settings, and one that cannot be read, make every package open. `[replace]` and `[patch]` are followed, and are open where more than one fits. A change of only those settings is seen by the check for changes since step 7 (point 4 there).

**What step 2 changed for whoever measures.** `CrateContext::used` has the record of `std` and that of the packages, and everything reads it from there. `xtask with-std` gives `std` to every command, so `--whole-std` and the argument after `--records`, `--calls` and `--packages` are gone. Before, `with-std compare-rustc --methods` and `--impls` ran without the record and did not say so. That a record of packages comes without the release of Rust is a doubt now, where the second way dropped it.

**Step 3 (31 Dec): names, `$crate`, impls inside of code.** Each has programs in `tests/rustc_reach/fool.txt` or a test that failed first.

- *A name that a module has for itself* hides that of `pub use other::*` for others too. The list that a module offers says so (`Hidden`), by namespace, in the record and in the stored graph (`exported_name` without an item). Still open: behind a package or macro that is not read, such a name is "not known" and not a sure "no". A glob through two members of the workspace is not followed for traits, so four of the programs are "can't tell". In a block, a name does not hide that of a glob import of the same block.
- *`$crate`* is the package of the macro. Only where the name of its library means another package, or the lock file has several versions, the made code gets a name with the version (`bits·1·0·0`), so only there IDs change. The path of a glob import behind another member (`["other"]`) is still looked up among the names of whoever asks: not built.
- *Impls inside of functions*, and those that only some builds have, are in the record with header and names. Code that is not read makes the whole package open. **For `std` there is a closed list** (`std_source/gaps.rs`): four macros, each with the reason why it hides no impl, and the attributes of the compiler. Anything else there is an error.
- *What acts without being named* (allocator, `link_section`, `no_mangle`) is left out for now: only the part of the check that knows where a program starts will read it, and until then such a program is "can't tell" (tried with an allocator in a package). It can be added to the record at any time: the name of each file has the hash of the code that reads in it, so older files are not used then.
- *Only named packages count* (`impls/named.rs`). For each target: the first words of its paths, imports and types, in signatures and in the code of functions, and with each package what that names itself. The impls of all others leave the lists and are a doubt wherever one could match, as those inside of code. So a name that ploke misses makes a doubt and never a wrong answer. In ploke itself 334 of 365 normal dependencies are named by a path in the library. Each record keeps what rustc loads with it (`Reach::loaded`); the file of step 5 needs it too. Not covered: a member of the workspace that is only in `Cargo.toml` still counts, as members are read as code and not from a record.
- *Named in the code of a function* (1 Jan). The app and `check-reach` take the code out of the graphs before they ask for the impls (`take_codes`), and until now `first_words` saw the signatures only: a package that only a function named was "not named for certain" there, a doubt where rustc has the impl. That is the safe side (the impls of an unnamed package only make doubts), but it made the app and the check know less than the records, which are made from the whole package. `take_codes` keeps the words of each code that goes with the graph (`CodeGraph::code_words`), and `first_words` reads codes and kept words by one rule, so both ways of reading name the same packages. The crate of `extern crate a;` or `extern crate a as b;` in a block counts too (it is an item there, not an import; before, the block's binding hid it). What only the tests of the target have names nothing for certain (`test_only` in `Impls::new`), as code that no build has does: before, a `use` under `#[cfg(test)]` counted for the normal code of the library, and with the bodies kept, a path in a test would have too. rustc does not load the package in the build without tests. **Measured on ploke** (`with-std check-reach . --pieces`, the same records, `cargo check --workspace --tests` before each run): 73,929 pieces before and after, the same verdicts; 2 pieces lose a reason (`method`, `operator`, `deref`) and stay open. The 968 pieces that [2027-01-01_deny-list-speed.md](../2027-01-01_deny-list-speed.md) saw with all the code in the graphs came from the records and not from the names: with the output of the build scripts missing from `target/`, the same binary changes 5,541 pieces (197 clear -> can't tell, 38 forbidden -> can't tell, 23 allowed -> can't tell, 13 can't tell -> clear) and adds the reasons `package` and `name`. **Cost:** none seen. `with-std check-reach .` on that copy, records warm, beside other work (load 17 to 32): CPU 172.7 to 180.9 s before and 167.4 to 177.3 s after (three runs each; one run of 242 s right after a cold run of the other binary is left out), peak 3.48 to 3.73 GB before and 3.48 to 3.71 GB after. The store of the app (`profile-ingest --stages parse,transform`, two turns each): CPU 132.8 to 135.1 s before and 133.0 to 135.9 s after, peak 3.42 to 3.47 GB both times. A last turn with the final code, in which the rule for code that only tests have changes no piece of the 73,929: CPU 169.7 s before and 167.4 and 170.2 s after (load 16 to 19), peak 3,640 MB before and 3,538 to 3,656 MB after.
- *Hidden impls are kept by trait*, for all packages. Before, only the packages of the names in a question were asked, and in `Lamp: Give<_>` the open argument can be a type of any package.

**Step 3, the end.** An unknown in a question got its value from the one impl that was known, although a hidden one or one of a package that is not named could fit too (`Lamp: Make<_>`). `Impls::hidden_impl` now knows both. With it, 28 of 242,594 method calls of ploke and its tests went from known to a doubt. `--methods`, `--types` and `--bodies` with records: 0 wrong.

**What step 4 gave.** `count-calls --packages`: every line the same, 1,969 MB became 1,799 MB, the time did not change.

**What steps 5 and 6 gave.** Measured on ploke with `count-calls --packages`, release build. All answers are the same with and without the files.

| | Records | Memory at the peak |
|---|---|---|
| No files, all made in the tool itself | 81.1 s | 1,999 MB |
| All made by the process | 76.1 s, then 9.9 s to read them | process 788 MB, tool 1,787 MB |
| All there | 9.9 s for the process, which finds nothing to make, and about as long to read them | process 606 MB, tool 1,812 MB |

637 files, 33 MB. In this measurement only records of finished downloads had files. Since step 7 a package that can be edited has one too, with the content of its files in the key, and so has each one above it. One that ploke cannot read has a file with the reason. Where the 9.9 s go was not measured.

**Why items of other packages stay numbers** (this changes section 3 of design-package-records.md, 31 Dec). Paths were chosen there so that a change below does not move the numbers in a record above. But the key covers all that the records below say, since an alias or a default of theirs is already filled in above (E0460 in rustc). So whenever a number below can move, the record above is made again in any case. Paths would save that work only if somebody reorders items and changes nothing else. The bytes of a record already have the other packages in a table beside them, and do not depend on the order in which packages were read. rustc does the same between crates.

**Step 7, the two builds (built 31 Dec).** rustc compiles a member twice, each time with the packages of that build. ploke works out its types once. Two ways were compared:

- *Twice, as rustc does.* Exact, but it needs a second run of type inference for every member, and two answers for each call in the graph.
- *Once, with the form of the tests, and what differs is open.* The same rule as for our own items that only one build has (`resolve/builds.rs`). It loses the answers that touch a difference.

Measured on ploke: 146 outside packages are there in two forms, and in two of them the records differ, `log` 0.4.29 and `similar` 2.7.0, by 195 items together. So the second way. What it does, for a package with a second form (`known/both_builds.rs`):

| Differs | In the record |
|---|---|
| An impl that only the form of the tests has, or that says something else there | a hidden impl, so a doubt wherever it could match |
| An impl that only the normal form has | a hidden impl too. A type or trait in its header that this form does not have can be any |
| Code that is not read, and that only the normal form has | the package has something that is not read |
| A method or constant of a trait | the trait has items that are not known, and this one is not found |
| Anything else of a trait | the package has something that is not read |
| A type | its fields and what an alias stands for are open |
| A function, const or name in a module | the name is there, and what it stands for is not known |

An impl about a type or trait that only the form of the tests has stays as it is. The key of the record has that of the other form in it. A package that only tests can reach counts as one that normal code does not name.

**Step 7, the app (built 31 Dec).** `KnownPackages` has a folder for the records, `~/.cache/ploke/packages`, beside those of `std`. **The table `read_with` of section 5 is not built.** The hash in point 4 already makes a member out of date when anything changes that it was read with. The table would only say *why*, and keep that as history. No later step needs it.

1. Before members are read together, `RecordScan` adds what the files say. It never reads a package itself. One without a file is `NotMade`, and calls that need it are open. The check whether members have changed asks the same `RecordScan`, so that each file is read once for all of them.
2. After the first index the app starts the process for what is `NotMade`, waits for it, and reads the members again. After a scan it only starts the process, and the next scan reads them. What the process could not make is not tried again before the package changes or ploke starts anew.
3. A package that does not parse gets a file with the reason, so that it is not read again and again, and the packages above it have a key. Only for an error that comes from the text alone, never for one of the disk.
4. The hash with which ploke sees that a member has changed (`used_hash`) has in it, for each package that the member can name, the key of its record or why there is none. With the key come the lock file, features, Cargo's settings and edits in a `path` package, also of packages further below.
5. Members are read as code and have no record. So the process is told which folders the app reads as code, and both look for the same files. A package above a member, as in a cycle through tests, has none (`OverMember`).
6. Two members can call different packages by one name. What a member says is written with the names that the asker has. If the numbers of the packages come from another workspace, they are "not known" there.

**Step 8, the check that waits (built 1 Jan).** "Not read yet" is the gap `NotMade` of step 7. `xtask check-reach` makes the records that are missing and waits for them (`add_packages`), so none of its answers has this gap. That holds for `xtask with-std`. Without the source of `std` the check gets no records, as before, and more is open.

**Step 9, old files (built 1 Jan).** Who reads a record notes the time at its file, at most once an hour. The process that makes records deletes those that nobody has used: after 30 days if they are of its own reader, after one day if they are of another one. A file that ploke did not write is never deleted. If one goes while another ploke wants it, that one makes it again.

**Judge.** `compare-rustc --between` compares our types and calls with those of rustc for ploke itself. It reads the members with the records that the app has (`known_packages`), but works on graphs in memory. It has to go through the stored graph too, with 0 wrong, and with the 80.7% that the measuring tool had on 31 December. Results are counted as resolved, open and missed, never added together.

## 10. Cost

| | Time | Memory | |
|---|---|---|---|
| Record of the standard library | 12 to 13 s, once. First index of a small package 13.0 s, second start 0.6 s | 1.2 GB in the other process, 2 MB more in ploke | measured, B3 |
| All 927 other records, one after the other | 81 s reading, 13 s making (701 records on 31 December: 80 s for both) | in the other process | measured, in the measuring tool |
| The same, several packages at a time (not built) | perhaps 40 to 60 s | more at the peak | a guess |
| Load at a later start | 48 ms and 20 ms | 6 MB and up to 47 MB | measured |
| First index of ploke itself in the app | 78 s if the record is made, 61 and 69 s if it is there, 56 s without source | 2.6 to 2.7 GB, and it stays | measured 2026-12-31. [design-types-in-code.md](design-types-in-code.md) has 32 s and 2.8 GB, measured in another way. Not caused by the record, since it is there without one too; I did not look for the cause |
| Second round of types after the first index | 15 to 60 s | as the first | a guess |

**The first start on a machine** for a project of the size of ploke: search after about a minute, all answers after three to four minutes (a guess from the lines above). **Each later start:** no wait. **A new version of ploke with another reader:** as the first start, since a record is only of use to the code that made it. For an outside package that is new in `Cargo.lock`: the time to read it, 0.1 s for most and 1 to 3 s for the largest.

## 11. To decide by the owner

**May the first index be usable before it is complete?** Built is the first way. On a new machine, or after an update of ploke, outside packages have to be read once, which takes about one and a half minutes for a project like ploke, on top of about one minute for its own code. Two ways:

- **Go on (my advice, and built):** search works at once, and calls into outside packages say "not read yet" until they are there. The check waits in any case. It costs one more state that we have to test, and types are worked out twice, once.
- **Wait:** ploke shows what it reads and is usable afterwards. Simpler, and each answer is final from the start.

## 12. A constant as an argument (box B4)

2 January 2027. **All four steps are built.** "Ran" means rustc 1.101.0 and `check-reach` of `4d9176438`, which is before step 1. A **door** is a forbidden function. An **argument** is what stands between `<` and `>`, a **parameter** what the item declares for it.

**The question.** `syn` reads one word as an argument, `A<MAX>`, as a type, also if `MAX` is a constant. Two things went wrong:

```rust
use held::MAX;                                    // another package: pub const MAX: usize = 8;
struct A<const N: usize>;
trait G1 { fn go(&self); }   impl G1 for A<8> { fn go(&self) { door() } }
trait G2 { fn go(&self); }   impl<T> G2 for &T { fn go(&self) {} }
fn start() { let x: A<MAX> = A; (&x).go() }       // ran: rustc opens the door, ploke said "clear"
```

- *Wrong "clear".* ploke compared the "type" `held::MAX` with the constant `8` and was sure that they differ.
- *Needless doubt.* In a signature the kinds were compared, and the **whole** type was given up. `impl From<u8> for ArrayString<MAX_DEC_LEN>` (`num-format`) became an impl for any type. It was the only printed cause of 1,126 open calls `x.name()` and 2,822 open conversions of ploke, an upper limit.

**How Rust defines it.** Reference, *Generic parameters*: a const argument is a block, one word, a literal with or without `-`, or `_` (`items.generics.const.argument`, `.inferred`). A word that could be both is a type (`.type-ambiguity`).
**rustc** decides by the name: a type if there is one, else a constant (`visit_generic_arg`, `rustc_resolve/src/late.rs`; `lower_generic_arg`, `rustc_ast_lowering/src/lib.rs`). Afterwards the kind has to be that of the parameter, or it is error E0747 (`lower_generic_args`, `hir_ty_lowering/generics.rs`). Constants are evaluated (`try_evaluate_const`), then compared by value (`structurally_relate_consts`, `rustc_type_ir/src/relate.rs`).
**rust-analyzer** decides by the parameter: a path or `_` for a const parameter is a constant (`type_looks_like_const`, `hir-ty/src/lower/path.rs`).
**The two never differ in code that compiles.** Ran, each is an error: `A<K>` with a type *and* a constant `K`, with an alias `K`, with a module of that name, with a macro that makes such a type, `A<Self::N>`, `A<(K)>`, `A<m!()>`; and `W<K>` for `struct W<T>` with only a constant `K`. So the parameter is enough for the *kind*. Only if the parameter is not known is there something to decide, and then ploke does not decide. *Which* constant a word is, its name says: in rustc an item of a block is nearer than a parameter of the function, for the whole block, also if it stands further down (`resolve_ident_in_lexical_scope`, `rustc_resolve/src/ident.rs`).

### The rule
1. **The parameter says what an argument is.** For a type parameter, a word is a type, also if a const parameter has the same name. For a const parameter, a word is a constant, and `_`, also as `(_)`, is an unknown constant. Every other form there (`&u8`, a macro) is open. If the parameter is not known (the item was not found, its package has no record), one word is open: it can be either. It is a type only if the name leads to one that ploke knows, since rustc asks for a type first. A literal or a block is a constant there, and every other form a type, also a path of two words: rustc tries a constant only for a single one.
2. **A constant is one of five things:** a const parameter; an unknown that the code around says; a *value* (rule 3); a `const` item of our own package; or *open*, with the place where it is written. To "our own package" belongs its library, as its programs and tests name it, and no other member of the workspace. Which one a word or path is, the one lookup of names says, asked for a **value**: [design-names.md](design-names.md), "Which item", rules 1, 3 and 8. So the nearest wins, and behind a scope that is not fully read the word is open. Open are also a `const` of any other package (also of a member, or of `std`), a name with two items, associated constants, a path that starts with `::`, sums and calls. Braces around one word, path or literal change nothing: `{ N }` is `N` (Reference, `items.generics.const.standalone`).
3. **A value is a literal:** integer, `bool`, `char` or `b'a'`. `8`, `0x8`, `8usize` and `0_8` are one value, and so are `-0` and `0`. In a body, a negative number without braces is open, since `syn` 2.0.100 reads no such argument (`{ -1 }` is a value). Two equal literals are the same whatever the type is. Two unequal ones are "different" only if both fit the type of the parameter, and that is written as a built-in one: a lint refuses `A<255>` for an `i8`, but where that is allowed it is `-1` (ran). For `usize` and `isize`, "fits" means 32 bits.
4. **"Different"** needs two such values, or a const parameter *that the code around declares* against a value or another such parameter. The parameter of a *header* that is compared with a type (of an impl, a bound, a called function) is an unknown and takes any constant (`fit`, `with_vars`, `declared`). **"The same"** needs equal values, the same parameter, the same item or the same place. **Everything else is a doubt** (`Doubt::Consts`), also two arguments of different kinds: in code that compiles this means that ploke misread one.
5. **Rule 4 holds wherever something is tried,** in impls and in bodies. Only where rustc demands that two types are equal (`equal` in `infer.rs`) does a doubt count as "the same", since the code compiles.

| | `A<8>` | `A<9>` | `A<MAX>` | `A<LEN>` | `A<N>`, `N` of the function around | `A<N>`, `N` of an impl's header |
|---|---|---|---|---|---|---|
| `A<8>` | same | different | doubt | doubt | different | fits, `N` is 8 |
| `A<MAX>`, our own item, another place | doubt | doubt | same | doubt | doubt | fits |
| `A<MAX>` of another crate, another place | doubt | doubt | doubt | doubt | doubt | fits |

### What was wrong
318 small programs: 126 for the first version of this section, 110 of the review, 82 for the answers to it. rustc opens the door in 298. **51 of these were "clear" in ploke: step 1 closed the 8 of e, and step 2 all others.** Compared rightly were `8`, `0x8`, `8usize`, `{ 8 }` and `-1`, where nothing but the constant can make a doubt.

| Cause | Where | "Clear" (`impl G1 for A<8>` and `(&x).go()` as above, if nothing else is said) |
|---|---|---|
| **a.** In a body, a constant that is not of our own crate is taken for a type and is "different" | `constant_named`, `bodies/names.rs`, accepts only `End::Own` | 10: `MAX` of a package, a member or `std`, by `use` or `use held::*`; in `held::B<MAX>`, `mk::<MAX>()`, `O.mk::<MAX>()`, an alias, the type of a closure's parameter |
| **b.** In a body, `_` is always an unknown *type* | `arguments`, same file; `unify_args`, `solve.rs` | 3: `A::<_>::go()` and `A::<(_)>::go()` with `impl A<8> { fn go() }` beside a trait with `go`; `mk::<_>([0; 8])` |
| **c.** In a signature, a word with the name of a const parameter is that parameter, also where a type is needed | `lower_arg`, `impls/lower.rs` | 6: `struct N {} impl<const N: usize> G1 for (W<N>, [u8; N])`, with any name or struct, in a function, in a package |
| **d.** Digits are compared, not values | `Const::value`, `ty.rs` | 14: `-0` and `0`, also in braces; `255` and `-1` for `i8`, `256` and `0` for `u8`, in hex, in a body, with `type U = i8` |
| **e.** (closed by step 1) The unknown of a built type is not the one in its fields | `fields_with`, `bodies/types.rs`, by `Types::tree`, `table.rs` | 8: `struct R<const N: usize>([u8; N]); impl Deref for R<8> { type Target = R<9>; .. }`, `let x = R([0u8; 8]); let y: &R<9> = &x;`; also with a named field, in an enum, through `take(&x)` or a second `let` |
| **f.** The same text counts as the same constant | `turned_to`, `types/unwritten.rs`: `from != to` | 1: `a::mk() -> A<MAX>` with `a::MAX = 8`, `b::take(_: &A<MAX>)` with `b::MAX = 9`, and a `Deref` from `A<8>` to `A<9>`: `b::take(&a::mk())` |
| **g.** In a body, a const parameter wins over a nearer constant | `constant_named` asks for a *type* first, and `param_named` (same file) answers that with a const parameter | 9: `fn f<const N: usize>() { const N: usize = 9; let x: A<N> = A; .. }` with `impl G1 for A<9>` and `f::<8>()`; also with the `const` further down, in an outer block, by `use` or from a macro; in `mk::<N>()`, a closure, an inner function |

**How e happened** (read). `constructor` makes `R<_>` of `R(..)`, and `fresh_part` makes an unknown `k` of that. `fields_with` asked for the fields of the type *without* its numbers, so the field was `[u8; j]` with a new `j`. `[0u8; 8]` said `j`, nobody said `k`, and `&R<9> = &x` made `k` a 9 without a `deref`. In rustc `j` and `k` are one.

**A wrong conclusion that a doubt hid** (closed by step 3). `unify_consts` in `infer.rs` called an open constant "the same" as any other, and then *learned from the rest of the type*:

```rust
struct P<const N: usize, T>(T);   impl G1 for i32 { .. }   impl<T> Deref for P<8, T> { type Target = P<9, u8>; .. }
const MAX: usize = 8;
fn start() { let x: P<MAX, _> = P(1); let y: &P<9, u8> = &x; let v = x.0; (&v).go() }   // ran: the door, `v` is an `i32`
```

ploke took `v` for a `u8`, so that `go` was surely not the one of `G1`. `start` was "can't tell" only because `turned_to` asks `solve.rs` about the `deref`. In 26 programs of this kind that doubt was always there. But it is another question's answer and no protection, hence rule 5. Now the type of `v` is open, and the call of `go` is open for its own reason (`method`). ploke cannot name `G1::go` there, since nobody knows whether `v` is a `u8` or an `i32`. `unify_consts` in `solve.rs` is right about open constants.

### Form
```rust
pub enum Const { Param(ParamKey), Var(u32), Value(ConstValue), Item(ConstNodeId), Open(Option<OpenId>) }   // `None` is `_`
pub struct ConstValue { .. }         // private: the value, and whether it fits. Only `ConstValue::read(literal, type of the parameter)`
impl ConstValue { fn compare(&self, other: &Self) -> Option<bool> }                     // rule 3, once. `None`: a doubt
pub enum Arg { Type(Ty), Const(Const), Open(Option<OpenId>) }                           // `Open`: the kind is not known
pub struct WrittenArg { .. }         // private. What is written, with all that it can mean there. Only `for_param` makes an `Arg` of it
impl WrittenArg { fn for_param(&self, kind: ParamKind) -> Arg }                         // rule 1, once
pub enum ParamKind { Type, Const(Option<&'static str>), Unknown }                       // a const with its built-in type
```

- **A `WrittenArg` is made where the scope is,** by `written_args` (`impls/lower.rs`) for a signature and by `arguments` (`bodies/names.rs`) for a body. A word gets both: the type that it is, and the constant that it is, each open if there is none. So `for_param` needs no scope. That matters for `x.f::<MAX>()`, where the parameter is known only once the method is.
- **Which constant a word is:** in a body `end_of(path, Namespace::Value)`, which walks the blocks (`in_ribs`) and then asks `in_modules`, later `meaning` (L5b). In a signature it is the parameters of the item and of the impl around, between which no block can stand, and then `Place`, asked by the walk that links the types (`const_named`, `type_resolution_v2.rs`). No second lookup is written.
- **What it needs of the lookup:** what is there today, L1 and L2a of [design-names.md](design-names.md). It does not wait for L2b, but is stricter in edition 2015 until then. Without L1, `use m::x::{self}` in a block can bring a constant that rustc does not take; without L2a, `$crate::MAX` of a macro can lead to an item of ours. No other later step changes which `const` of ours a word is. **L2b:** in a package of edition 2015 with a `mod held` of its own, `use ::held::MAX;` from a macro of edition 2021 means the package `held`, and the lookup takes the module (P9). In the same way a macro of edition 2015 writes `use held::MAX;` into newer code and means the module at the root of the crate, and the lookup takes one that is nearer. In both, "the same item" is a wrong "clear" (ran, with the exception below taken out: six programs). **So until L2b is built, no `const` is "the same item" as another if**
  - the package or its library is of edition 2015, or
  - a macro of another package, or one that ploke does not know, has written a `use` among the items of the package. This counts macros of edition 2021 too: the graph does not say of which edition a `use` is. Or
  - a macro of edition 2015 has written a `use` in the body that names it.

  Each is then open, with its place. L2b takes this exception away.
- **`==` may be used on a `Const`** only because an open one names its place: `ConstPlace` for a word, for "argument number n of this type" and for the default of a parameter, `CodePlace` for a place in a body. In a signature, equal texts in one item are one place, as equal types there are one node. That is right, since they have one value, unless a macro is called in them: `{ line!() as usize }` is another number on the next line (ran: with one place for both, a `deref` was not seen). Such a text, and one that cannot be read, is `OpenId::Unread`, which is never the same as anything. It names no place, so a body gives it a number that is withheld, as it does for types. A withheld number is never set: else `let y: &A<9> = &x` would first make a 9 of it and then see no `deref`.
- **An argument that is left out** in `Row::new(..)`, for `type Row<T, const K: usize> = Of<T, [u8; K]>`, is an unknown that the code says, as rustc has it, also inside of an array, a tuple or a reference (`open_as_vars`, `solve.rs`).
- **No text inside.** The words stay where they are written, for messages and for the fingerprint of a record (`design-package-records.md`, "A const in a type"). In the record each open constant has a number of its own, as open types do, also one that is an item of the package: others do not know its items.
- **Who calls `for_param`:** own types, aliases and traits (`with_missing`, `impls/lower.rs`, for signatures and bodies); types and traits of packages and `std` (`for_params`, `known.rs`); functions and methods (`arguments`, `methods.rs`, and `declared`, `types/infer.rs`), which take the kinds from the declaration, `Scheme::kinds`. The default of a const parameter has the type of that parameter. The length of an array is a const of type `usize`, and goes the same way without the first question: rustc reads `[u8; N]` as a value.
- **In:** the written argument, the parameter. **Out:** an `Arg` of the right kind. **After an edit:** nothing new, as it is a part of reading signatures and bodies. All records are made again once, since the reader is another one (`READER_HASH`).

**What went away:** `Const::Written`; `Const::value`; the text `"_"` as a constant (`lower.rs`, `known.rs`, `ty.rs`, `solve.rs`, `table.rs`, `types.rs`, `infer.rs`); both `format!("{id:?}")` (`names.rs`, `types.rs`); `constant_named` (`names.rs`; `constant` there only makes a `WrittenArg` now); the answer with a const parameter to the question for a type in `param_named` (`names.rs`); `const_named` (`lower.rs`) and the kind tests in `Links::args` and `lower_arg`; the `unwrap_or(args)` in `Known::trait_args`; `_ => false` in `unify_args`. `lower_args` in `known.rs` (the list inside of ploke) dropped const arguments without a word, and uses `WrittenArg` too.

### Steps
| | Step | Fails first | Must not change |
|---|---|---|---|
| 1 (built) | The unknown constants of a body are `Const::Open` with `OpenId::Code`, as its unknown types are `Ty::Open`. Before, they were `Const::Var`, which is the word for an unknown of a *question*, and each way out of a body had to change them into the text `_`. Now a type keeps them wherever it goes, and its fields have them too. Nothing is asked with numbers, and the solver in `fields_of_own` (`values.rs`) cannot mistake them for its own | e | `R::<8>(..)`, `let x: R<8>`, `R(mk())` where only later code says the length |
| 2 (built) | `Const`, `ConstValue` and `WrittenArg::for_param`, in all places above. **One piece:** a value in a body needs the type of the parameter, and only `for_param` has it there. Without the type, either the programs of d that do not fit stay "clear", or any two unequal literals in a body are a doubt | a, b, c, d, f, g. Then, in a package, `impl From<Own> for ArrayString<MAX>`: 3 of 7 calls such as `PathBuf::from("x")` are open today, and 0 if it says `ArrayString<8>` (counted on 2 January, in the study of open calls) | The controls. A value of type `ArrayString<8>` against that impl, `A<{ 4 + 4 }>`, `A<{ O::N }>`, two constants of one name in two modules or functions: a doubt. One own `const` in two signatures, or in a signature and a body: "clear", as today. Impls over a const parameter: found, or a doubt where there is one today |
| 3 (built) | Rule 5: a doubt in `try_unify` and `tried`. After step 2, as before it each own constant would be a doubt here | In the program with `P`, the call of `go` has to be open for its own reason | As in step 2. `[u8; LEN]` given to a `&[u8; LEN]`: "clear" |
| 4 (done, 2 January) | Measure: `count-calls --packages --causes` and `check-reach --pieces`, `local/night` against all steps. On ploke, `x.name()` complete 242,524 → 242,762 of 258,491; conversions not known 13,603 → 13,364; written code without tests "clear" 8,450 → 8,489. No call waits for `ArrayString` any more, but nearly all of them wait for the next impl of that kind, `From<..> for proc_macro::TokenStream`, a crate without a record | | Each piece that turns "clear" is looked at: 49, nearly all of them conversions between ids of ploke. `compare-rustc --types`, `--impls`, `--methods`: 0 wrong. `--bodies`: 61 wrong, the same before and after |

The programs go into `tests/rustc_reach/` as a file of their own, those of a step with that step; rustc says again what they run.

**What could become wrongly "clear":** an impl that was "for any type" is now for one type, so its doubt goes at all other types. That is right only if everything else in its header is known: a second argument that is open has to stay open by itself. A constant that an attribute macro, a `cfg` or a build script changes is no risk, as no constant is evaluated. "The same item" is right because both words stand in one crate and are always compiled together; if a `cfg` leaves two items, the name is open (rule 2).

**Not now:** reading `const MAX: usize = 8;` as the value 8, which needs `cfg`, attribute macros and both builds of a package. And "the same item" for a `const` of another crate: a path there is only names (`OutsidePath`), and two versions of a package can have the same. The cost is a doubt where one such constant stands in two places and the type has a `Deref` that could fit. Nobody has counted either.
**Lost:** *ask the name for the kind, as rustc.* It gives a doubt about the kind behind each unread macro, and says nothing more in code that compiles. *Every named constant by its place.* Simpler, but then one own `const` in two signatures is a doubt: five programs that are rightly "clear" today would not be. *Take each word as both, and let the comparison decide.* Each comparison would need the rule, and "different" would again be said in many places.
**Cost:** one lookup for each word or path that is given to a const parameter, and one more number for each open constant: not measurable (a guess). **For the owner:** nothing.

## Review

[Review of 2026-12-31](reviews/design-outside-signatures.md). "Ran" means that I ran a program of my own with rustc 1.101, and "source" that I looked the place up.

| Finding | Answer | Where |
|---|---|---|
| 1 Normal code is judged with the packages of the tests | Right (source: `Packages::below`). Counted for ploke: 13 packages with other features, 73 more. Named here, repaired with `#[cfg(test)]`. The second form is right too: `cargo tree -p ploke-tui` gives 32 of 454 package forms other features than the workspace does. So the order is a part of the row | 5 |
| 2 The key cannot be worked out in step 1, and the row does not have it | Right. Two kinds of source; file name before reading, a list that is hashed again; the row has the key | 5 |
| 3 Files before names are paths | Right. Both: paths *and* the keys of all below. Paths are needed since "All" of a package that can be edited does not see that numbers move | 9, step 5 |
| 4 The wrong source, called certain | Right (source: `Lock::find`, `in_registries`). First step. It is wrong in the measuring tools and in macros today | 5; 9, step 1 |
| 5 Equal "All" is not enough for "clear" | Right | 5 |
| 6 "Fits" is not "certain" | Right | 4 |
| 7 Two peaks | Partly. For B3 measured: they do not meet. For B5 right, and the process waits for the end of the first index | 6 |
| 8 The last build is not the next | Right that it has to be said. The rule with times is wrong, since Cargo does not write the file again for the same compiler (source) | 5, B3 |
| 9 A declared package that nobody names | Right, and worse than the review says ("ploke does not get a wrong answer from this"). It would: rustc ran the example with `noisy` both ways, and ploke loads `noisy` in both (read, not run). An impl too many can win at an earlier step of the method search | 5 |
| Contradictions | All right. `design-std.md` said `rustc --print sysroot` in the folder of the project; corrected there | |
| 701, 927, 887 | Explained in part | design-package-records.md, 10 |
| Departures "change" | Changed: test and normal build, key in the row, two kinds of source | 5 |
| Departure "loads what the member reaches", unclear | Decided by the example of finding 9: as rustc | 5 |
| Departures "keep" | Kept. The peak of the one process is measured for the standard library only | 6 |

[Review of 2 January 2027](reviews/design-outside-signatures-constants.md), of section 12. I ran all its programs again, with rustc and with `check-reach`: each answer is as the review says.

| Finding | Answer | Where in 12 |
|---|---|---|
| 1 An item of a block is nearer than the parameter | Right for constants, and wider: six more programs are "clear". For types partly: that is rustc's rule, but ploke keeps it. In six programs (`type T = K;`, `use self::K as T;` or `struct T;` in `fn f<T>()`, also further down, in an outer block or used in a closure) it finds the door of the nearer type | Rule 2; g |
| 2 More forms of a to f | Right. The table now names causes. New besides: d through `type U = i8`, e in an enum | Table of causes |
| 3 The second half of e | Right (read). It is the whole cause: with one unknown, the number is kept too | "How e happens"; step 1 |
| 4 The parameter of a header | Right. ploke does it so today | Rule 4 |
| 5 Step 1 cannot be built alone | Right. One piece, and e before it, which needs none of it | Steps |
| 6 Equal literals of an unknown type | Right. But "different" does need the type: with `type U = i8`, `-1` and `255` are "clear" today | Rule 3 |
| 7 `{ N }`, and forms that are none | Right | Rules 1, 2 |
| 8 Place or item | The item for our own `const`, as rule 2 looks it up anyway. The place for other crates | Rule 2; "Not now" |
| 9 The tool | Right, all three. They are faults of `check-reach --programs` and no part of this section | |
| 10 `OpenId::Unread` is the same as itself | Agreed, no wrong answer in the four programs. No constant may have it all the same | Form |
| Contradiction: "the same" in `infer.rs` | Right, and it matters: it makes a wrong type, which only another doubt hides | Rule 5; step 3 |
