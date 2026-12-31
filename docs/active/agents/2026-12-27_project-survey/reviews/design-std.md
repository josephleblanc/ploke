# Review: design-std.md (the record of the standard library)

2026-12-31. The page says that this is built. I read the code on `wren/m-all` (`parser/std_source/`, `resolve/impls/known/file.rs`, parts of `known.rs`, `given.rs`, `methods.rs`) and ran none of it. "rustc ran it" means rustc 1.101.0 ran the program; they are in `/tmp/claude-1000/s/148249410440/scratchpad/reviews/work-std/`.

## 1. In short

The design is sound, and the best checked one that I have read: by its own count 137,822 answers about traits and 3,483 methods agree with rustc, and none is wrong. The `rust-src` text really is the source of the linked library, as far as files go, and the chosen `cfg` values are right for x86-64 Linux.
Three things have to change. The file lies where a child of the loop can write it, and only a checksum guards it. `load` never looks at the installed library again. A `#![no_std]` package is answered with the impls of all of `std`.
None of them touches the reader or the solver's rules.

## 2. Findings, worst first

**1. Whoever can write the cache folder decides the answers.** Kind 1. Read in the code.
- `StdRecords::of_user` takes `$XDG_CACHE_HOME/ploke/std`, else `~/.cache/ploke/std`. A child that runs as the same user can write there, and an environment variable moves the folder. `inside` (`file.rs`) compares four public values and an MD5 of the rest. Anyone can compute both.
- Smallest case: a child writes a file under the right name, in which `Vec<T>` has no `Drop`, or one method less. The parent loads it. "There is no such impl" is then a certain answer.
- `design-package-records.md` section 7 demands the contrary: outside of the workspace, in a folder "that the settings of a workspace cannot move", made only by the parent, and a list of hashes that the parent keeps. "The checksum in the file finds damage, not a forger."
- **Rule:** a record of `std` is an input of the check like that of a package. One set of rules for where both lie and who compares them.

**2. A record that was right once is never compared with the library again.** Kind 1 or 2. Read in the code.
- The check of the files against the `.rmeta` runs only in `make`. `load` compares release, commit, target and `READER_HASH`. The hashes of the sources and of the `.rmeta` are not in the file.
- Case: a distribution, or a person, builds `std` with patches from the same commit. `rustc -vV` prints the same. The record that was made from the library of `rustup` is used for it. The same if the toolchain is replaced in place.
- The page says "the folder is checked against the library that gets linked, not trusted". That holds on the day the file is made.
- **Rule:** the head of the file holds the hash of each `.rmeta` that it was checked with. `load` hashes the installed ones and compares. There are five. rustc does this for each crate: the loader refuses one whose hash (`Svh`) is not the expected one.

**3. A package without `std` gets the methods of `std`.** Kind 2 today, kind 1 once bodies of packages count. rustc ran it; ploke's side read.
```rust
#![no_std]                                         // package floaty
pub trait Root { fn sqrt(self) -> f32; }
impl Root for f32 { fn sqrt(self) -> f32 { 0.0 } }
pub fn go() -> f32 { 4.0f32.sqrt() }               // rustc: Root::sqrt
```
- `f32::sqrt` is an inherent method that `std` adds. In this package only `core` is loaded, so the trait's method runs. ploke has one record of `core`, `alloc` and `std` together. In `resolve` and `std_source` I found `no_std` only in lists of known attributes. So it would take the inherent method, and miss whatever the method of the trait does.
- **The attribute alone does not decide.** I ran the same package with a dependency that uses `std`: then rustc takes the *inherent* method. It looks in all crates that are loaded (`incoherent_impls`, `assemble_inherent_candidates_for_incoherent_ty` in `probe.rs`).
- Of the 1,035 package folders in this machine's Cargo registry, 295 have `#![no_std]` without a condition, and 226 with one. How many of them end without `std` in a build of ploke was not counted.
- **Rule:** each impl in the record keeps its crate (it has the path already). A question carries the set of crates that are loaded for this package, through all its dependencies. The attribute decides the prelude and the names; the set decides the inherent impls.

**4. The files prove which files were compiled, and not with which `cfg`.** Kind 1 later, when bodies count. No wrong value found. Read in the code and in rustc's build system.
- The page: "features `backtrace` and `panic-unwind` (from its manifest; the list of files in the `.rmeta` is the check)". A `cfg` before a `mod` changes the list of files. One before an item, or a `cfg!(..)` in a body, does not. `cfg!(feature = "backtrace")` in `std/src/panic.rs` is such a place: it decides what the hook does.
- The features do not come from the manifest of `std`. They come from `std_features` in `src/bootstrap/src/core/session.rs`, and differ by target: `llvm-libunwind` or `system-llvm-libunwind`, `profiler`, `compiler-builtins-mem`. A distribution can set others in `bootstrap.toml`.
- The rustdoc witness gets the same three `--cfg` by hand (`built_with` in `xtask/src/compare_rustc/standard.rs`). A wrong assumption is in both. The questions to rustc use the installed library and are independent, but see only public signatures.
- **Rule:** for each feature and each name of the build script one witness from the compiled library: an item or symbol that exists only with it. The `.rlib` has symbols. Without a witness the target is not supported, and that is an error.

**5. "As in rustc" is not so for unstable methods of the own crate.** No effect on our code; kind 2 for the bodies of `std`. Read on both sides.
- `is_offered` asks whether the crate names the feature. rustc allows every item of the same crate before it looks at features (`eval_stability_allow_unstable`). Details in the review of `design-std-bodies.md`, finding 6.

**6. The table by hand is still a second source of answers.** Kind 4, and kind 2 on another toolchain. Read in the code.
- The owner has decided that `rust-src` is required. The page still says "Until then the hand-written table answers". In the code `known()` takes over when no record is there. 1,593 lines have to be kept right beside the record, and every new rule of the solver has to work with both.
- A missing record is silent in `StdRecords::load` (`Missing` gives `None`). A damaged one is an error. The page promises a gap that names the command.
- **Rule:** no record, then every answer about `std` is a gap with one cause. The table can go, or stay as test data.

**7. Special impls: "several fit" is still not settled.** Kind 3 today. For types it can become kind 2. Argument.
- The page leaves it as "not known yet". For the question *which code can run*, taking all that fit is a safe upper bound. For *which type* it is not: if the two impls give an associated type two values, taking one of them is a guess.
- **Rule:** follow the order of rustc: impl A is more special than B if A's header and bounds imply B's (`specializes` in `traits/specialize/mod.rs`). It needs only what the record has. Until then, two values are a gap.

**8. The proof that special impls hide nothing is in a comment.** Kind 1 for a later release. Read in the code and in the source of `std`.
- `given.rs`: "`std` also looks whether a type has more traits than a bound says, but these have no methods that we could write." I looked through the special traits of 1.101 and found no counterexample, as far as I went (58 files, most of them only by name). No test holds this for the next version, although every other assumption of the page has one.
- **Rule:** a closed list of the traits that special impls ask for, each "marker" or "cannot be written outside". A new one stops the reader.

**Sound, one line each:** blanking unknown syntax with a closed list; an unknown `cfg` name or attribute as an error; macros of the compiler with empty rules (`is_built_in`); the names that a `pub macro` writes, checked by file; `StructuralPartialEq` and the like always open; paths and not numbers leave the process.

**The hard questions of the order, answered:** panic is `unwind` in the library, and `panic = "abort"` only links another small crate; debug assertions and overflow checks are off (`debug-assertions-std` and `overflow-checks-std` are false by default), but 60 functions follow the final program all the same (review of `design-std-bodies.md`, finding 4); `optimized_compiler_builtins` links C code that is in no source here, for speed only; `backtrace` links `addr2line`, `object`, `gimli` and others, which are not in the record: with signatures only, no consequence.

## 3. Contradictions

- **Where records lie:** "the user's cache folder" here; section 7 of `design-package-records.md` forbids it (finding 1).
- **Who makes a file:** "`load_or_make` makes the file again" and "ploke should make the file in a process of its own" here. `design-package-records.md`: the parent, before the check, never in the background.
- **Key of the file:** "the sum of the form (`FORM`)" and the first of the "two traps" here. The code has a hash of the whole reader (`READER_HASH`). The code is right, and the first trap is gone.
- **Bodies:** "A kept body is the tree" here; `design-std-bodies.md`: "Steps and not the tree".
- **Required or not:** heading "decided: `rust-src` has to be installed" against "Until then the hand-written table answers".
- **Size without bodies:** 4.2 MB in "The record", 3.2 MB in the table for the owner.

## 4. Departures from rustc

| What rustc does | What ploke does | Chosen? | Gain | Cost | Verdict |
|---|---|---|---|---|---|
| Reads metadata that it wrote itself (`rmeta/mod.rs`) | Reads the source again | Chosen | Works with stable Rust and any version | A reader for new syntax each release | **Keep** |
| Refuses a crate with another hash (`Svh`) | Compares release and commit | Happened | Start is 48 ms | Finding 2 | **Change** |
| Trusts its own folder; it has no enemy there | The same trust, but a child of the loop is one | Happened | - | Finding 1 | **Change** |
| Each crate for itself; asks those that are loaded | One record of five packages | Happened; the page does not discuss it | One lookup | Finding 3 | **Change**: keep one file, add the crate to each question |
| Same crate: no question about stability | Asks for the feature | Happened | - | Finding 5 | **Change** |
| Stable first, unstable only if nothing fits (`pick_core`) | The same | Chosen | - | - | **Keep** |
| Most special impl (`specialization_graph::assoc_def`) | All that fit, or open | Not decided | - | Finding 7 | **Unclear**: count the questions where two special impls give two types |
| `macro` items: a name keeps the place where it was written (`rustc_span/src/hygiene.rs`) | One rule for all, and an error if the file differs | Chosen | No second kind of name | One macro looked at by hand | **Keep** |
| Derives write `StructuralPartialEq` and `TrivialClone` | Open, never "no" | Chosen | Honest | Some copies stay open | **Keep** |
| Unknown `cfg` name is a warning | An error for the whole record | Chosen | A new release cannot pass by unseen | Work at each release | **Keep** |
| `std` missing is an error | A table by hand takes over | Left over | Works without `rust-src` | Finding 6 | **Change** |
| Reads an entry when asked (`LazyTable`) | The same | Chosen | 6 MB instead of 28 | - | **Keep** |

*rust-analyzer* does less here: it asks Cargo for the packages of `library/`, or takes a fixed list, and trusts the folder that it finds, or `RUST_SRC_PATH`. It sets `debug_assertions` and `miri` for `std` (`sysroot_to_crate_graph`), so it does not read the library that is linked. For an editor this is enough. ploke is right to be stricter. It keeps crates apart, which ploke does not (finding 3).

## 5. Sources

- **In full:** the page; `design-std-independent.md`; `design-package-records.md`; dev guide `backend/libs-and-metadata.md`, `lang-items.md`, `traits/specialization.md`, `building/bootstrapping/` (`intro`, `what-bootstrapping-does`, `how-bootstrap-does-it`, `bootstrap-in-dependencies`, `debugging-bootstrap`, `writing-tools-in-bootstrap`); rust-analyzer `sysroot.rs`; rustc `specializes`; Reference `names/preludes.md`, `special-types-and-traits.md`, `runtime.md`, `panic.md`, `linkage.md`, `inline-assembly.md`, `items/external-blocks.md`; unstable book `rustc-attrs`, `auto-traits`, `marker-trait-attr`, `negative-impls`, `allocator-internals`, `derive-eq-internals`, `derive-clone-copy-internals`; `library/Cargo.toml`, `std/Cargo.toml`, `std/build.rs`, `std/src/sys/mod.rs`; ploke `known/file.rs`, `library.rs`, `attributes.rs`, `gaps.rs`, `records.rs`.
- **Only these parts:** `rmeta/encoder.rs` (`encode_source_map`, `should_encode_mir`, `encode_mir`), `rmeta/mod.rs` (the list of tables), `probe.rs` (`pick_core`, incoherent impls), `stability.rs` (one function), bootstrap `session.rs` (`std_features`) and `compile.rs` (`std_cargo`), rust-analyzer `workspace.rs` (`sysroot_to_crate_graph`); ploke `mod.rs`, `names.rs`, `known.rs`, `given.rs`, `methods.rs`, `compare_rustc/standard.rs`. Capslock and Cackle: see the review of `design-outside-independent.md`.
- **Not read:** `hygiene.rs`, only searched. The row about it leans on the page and on what I know of rustc.
- `rust-src` is not installed on this machine. So "all files agree with the `.rmeta`" is the page's result and not mine.
