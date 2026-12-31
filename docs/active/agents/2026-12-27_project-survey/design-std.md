# Design: the signatures of the standard library

2026-12-30, lane `std`, branch `wren/m-std`. Goal: for a type or trait of `core`, `alloc` or `std`, ploke says what its methods, fields, associated types, bounds and impls are, by the same functions that answer for our own code
(`resolve/impls`), exactly for the toolchain that builds the project. Everything measured here is from a throwaway probe on the source of 1.101.0.
Second version, after a design made independently (`design-std-independent.md` on `wren/m-std-second`) came to the same choice. Taken from it: bodies in the record from the start, three edges that a program has once, a closed list of `cfg` names, two witnesses.

## The idea

**The three packages, and `hashbrown` and `libc`, which are linked into `std`, are read once for each toolchain by ploke's own parser, and kept as one record. The solver reads that record in place of the hand-written `std_items.rs`. It has the same form as our own code after its names are resolved: nothing in it is an answer that was worked out without our types.**

The solver reaches `std` only through one struct, `Known` (`resolve/impls/known.rs`), with keys of its own (`StdId`). So what fills it can change without the solver noticing. Today it is a file of 1,593 lines written by hand: 80 of its types and traits are marked as not complete, and types have no methods of their own (`Vec::push`), no fields and no parameters of methods.

**What is read** (step 1 is built, `parser/std_source/`; release, 4 threads, 1.101.0 for x86-64 Linux):

| | Files | Read | Types | Traits | Impls | Methods in impls | Macro calls expanded |
|---|---|---|---|---|---|---|---|
| `core` | 388 | 2.7 to 3.0 s | 799 | 283 | 10,610 | 16,972 | 4,552 |
| `alloc` | 87 | 1.8 s | 159 | 48 | 1,658 | 2,845 | 171 |
| `std` | 235 | 2.3 s | 407 | 41 | 1,807 | 3,341 | 501 |

The files are exactly those that the installed libraries name, with the same content. `core` takes about 0.6 GB while it is read. `stdarch` and `portable-simd` are in it.
Not expanded: `assert` (55 calls, makes no item), `pattern_type` (31, an open type), `ConstParamTy` (2, an impl of an unstable private trait). One trait alias, `Thin`, stays open too. These stand in a closed list, and any other is an error.

**What the first probe showed**, before it was built, with six unstable forms blanked and the unstable `cfg` names answered:

| | Files | Read, 4 threads | Types | Traits | Impls | Methods in impls | Macro calls expanded | Not expanded |
|---|---|---|---|---|---|---|---|---|
| `core` | 294 | 1.3 s | 532 | 260 | 9,298 | 14,694 | 3,734 | 421 |
| `alloc` | 97 | 1.5 s | 161 | 48 | 1,651 | 2,834 | 181 | 31 |
| `std` | 654 | 1.9 s | 417 | 43 | 1,848 (tests included) | 3,336 | 469 | 262 |

With `cfg_select!` (`3048fe412`); without it `std` had 294 types and 1,437 impls. At most 0.3 GB for `core`. Not in that probe: 105 files of `stdarch` and `portable-simd` that `core` takes in with `#[path]` (`core::arch`), and 14 of `backtrace` and `std_float` in `std`; its counts of files are those of the folders. The impls of numbers, tuples and `NonZero` are made by macros of `std` itself, and ploke's expander makes them: 9,289 impls come from a source in which most are not written out.

## Which source, which version

- The folder `lib/rustlib/src/rust/library` of the toolchain that builds the project, found by the commit of the last build (`target/.rustc_info.json`) among the installed toolchains. Nothing is run that the project names. An edit of `rust-toolchain.toml` counts from the next build on; see [design-outside-signatures.md](design-outside-signatures.md), section 5. The reader itself takes a folder and the version that it is for, so another place is possible.
- The version is release **and** commit, from `rustc -vV`.
- **The folder is checked against the library that gets linked, not trusted.** rustc writes the MD5 of each source file into `lib<name>-<hash>.rmeta`, next to the `.rlib`. Its format is private, but 16 bytes can be looked for without reading it. Tried: of the files of `core`, `alloc` and `std` that are compiled for this target, all 283, 87 and 218 are found, and the other 392 are not even named there (with the files outside of the three folders it is 388, 87 and 235). So for each file that the reader takes, its MD5 has to be in the `.rmeta`, and each file that the `.rmeta` names has to be read. A changed file, a source of another version and a wrong `cfg` before a `mod` line are errors. If a later rustc writes another kind of hash, no file is found, and that is an error as well.
  - The SHA-256 in `multirust-channel-manifest.toml` is that of the archive. An unpacked folder cannot be compared with it, since the archive has no list of hashes. It is used where it helps: in the message that says which archive is missing.
  - **What stays trusted:** the installed `.rmeta` and `.rlib` belong together and are those that `rustup` checked. The check protects against a mix-up of versions and a changed file, not against somebody who builds an MD5 collision on purpose. That is enough as long as the toolchain itself is protected (B3). MD5 is about 50 lines of our own; no package for it is in the tree.
- **If it is missing** (built): nothing is downloaded and `rustup` is not started. The user is told once for each start of ploke which toolchain it is, with the command that installs the source (`rustup component add rust-src --toolchain ..`). Until then the hand-written table answers. It was checked against 1.101 only, and says "at least" and never "all".

## Syntax that `syn` does not know

121 of 1,045 files. In the text, tokens of these forms are overwritten with spaces, so all places stay the same. The same is done to what a macro makes (`$constness impl ..`, 10 calls):

| Form | Times | What it means, and what is kept |
|---|---|---|
| `const trait`, `const impl` | 631 | Usable in `const` code too. For the questions here it is a plain trait or impl. Kept as a mark |
| `[const] Tr`, `const Tr` as a bound | 580 | The bound holds in any case; in `const` code more is asked. Code that compiles has met that. Kept as the plain bound |
| `impl(self) trait` | 61 | Nobody else can implement it. Dropped; it can only make an answer more exact |
| `final fn` | 2 | No impl can replace this method. Kept: a call then runs exactly this one |
| `super let` | 2 | In a body: how long a value lives. Dropped |

The forms stand in one file, so that it can go when `syn` 3 comes, which reads all but two files (a new major version, for the owner).

**How a loss is seen.** The list is closed: a token is only overwritten as part of a named form. After that three things are errors for the whole record, not remarks: a file that does not parse; something that `syn` keeps as plain tokens (`Verbatim`) and that is not `pub macro` or `safe fn`; and a removed token without a form. A new Rust version with a new form therefore stops loudly. It does not read less.

## `cfg` and macros

- **`cfg`:** as `std` was built, not as the project is: no tests, no debug assertions, no overflow or `ub_checks`, features `backtrace` and `panic-unwind` (from its manifest; the list of files in the `.rmeta` is the check). What is set comes from `RUSTC_BOOTSTRAP=1 rustc --print cfg --target <triple>`, which only prints. One record for each target.
- **A name has to be declared, or it is an error.** rustc says which names exist (`--print check-cfg`, 34 of them), each manifest adds its own (`[lints.rust.unexpected_cfgs]` and `[features]`), and the build script of `std` five more, which are read from its text and decided in a small table. A declared name that is not set is false. An undeclared one stops the reading. `core` declares `feature` with any value, so an unknown feature there is false.
- **Not expanded, by cause.** Each has to be repaired or shown to make no impl. A test over the whole source asserts that no other is left, so the next version cannot bring one unseen:

| Cause | Calls | Repair |
|---|---|---|
| `#[lang]`, `#[lint::..]` and other attributes of rustc | about 350 | A closed list that says for each whether it matters to an answer. `rustc_skip_during_method_dispatch` does (`[1].into_iter()`). One that is not in the list is an error for the record |
| `pub macro` definitions (`marker_impls`, `float_impl`, `impl_tuples`) | about 40 | Read them as rules that are found by path. See below |
| `cfg_select!`, stable since 1.95 | 52 | Done for all code (`3048fe412`) |
| `#[derive_const(..)]` | 25 | As `#[derive(..)]` |
| `pattern_type!` | 29 | A type that nothing outside can name; its own kind of open type |
| `${concat(..)}`, `${ignore(..)}` | 35 | 33 are in tests. The two others make impls of tuples and `Display`: support both |
| `include!` of three files of documentation | 6 | They hold only documentation, on empty constants without a name |

**Hygiene of `pub macro`.** A name that such a macro writes itself is looked up where the macro is defined; one of `macro_rules!` where it is called. The expander has only the second. The result differs if the two places give the name another meaning, or if only the first has it. Built is a check by file: such a macro that makes items in another file than its own stops the reader, unless its names were looked at by hand and mean the same there. That list has one macro, `unsafe_impl_fd_asrefs` (`BorrowedFd`, `AsRef`). So nothing differs in the result today. Not checked: a call from another module of the same file.

**What derives leave out.** `StructuralPartialEq` and `TrivialClone` are missing with us too: `ploke-mbe` leaves them out on purpose. For `std` that is wrong: at least 11 impls in `core` and `alloc` choose their body by `T: TrivialClone`. For our own types it is the same question once bodies count, since `vec.extend_from_slice` runs `clone` or copies bytes. Both are added for the record of `std`. For our own types there are no new rows: rustc's derives make the two under fixed conditions, so it is a rule for the solver, built when bodies of `std` count. Until then the question whether a type of ours has one of them is open, never "no", or those impls would choose the wrong body without a sign. A test of the record asserts that.

A macro call that stays open and can make an impl leaves its *trait and type names* open, as today in our own code. The goal is that there is none.

## The record

For each type: parameters, fields with visibility (they decide `Send`), and its own methods. For each trait: parameters, supertraits, associated types with bounds, methods with their full signature and whether they have a body. For each impl: header, conditions, associated types, and which methods it has. For each method also `unsafe`, and `#[unstable]`: rustc looks for stable methods first and takes an unstable one only if there is none (`rustc_hir_typeck/src/method/probe.rs`, `pick_core`). Private items stay in, since fields lead to them.
Names are looked up by the parser as for any package. Paths between the three are followed in memory, through the list of exports that each package already has (`exports_of_library`), so `std::vec::Vec`, `alloc::vec::Vec` and `std::prelude::v1::Vec` are one item.

- **Where** (built, `known/file.rs`): one file for each toolchain and target in a folder that the caller names, which should be `ploke/std` in the user's cache folder: `<release>-<commit>-<target>-<hash of the reader>`, where the last is the hash of all code that reads (`READER`). The same four stand in the file, with the MD5 of the rest. A file with another one, or with a changed bit, is never used. The app names a damaged file and does not replace it; the user may delete it. A lock on the file `lock` in the folder lets only one process make a record, and it is written beside its place and then renamed. Each new reader makes a new file of 4.2 MB, and **nothing deletes the old ones yet**. Read once for each machine, not for each project. Nothing goes into the project's database, and **no stored table changes**.
- **IDs:** `StdId` stays a place in the record and never leaves the process. What goes out is the path where the item is defined, with the version of the record. No existing ID changes. Nodes for `std` in the database would need care: `derive_crate_namespace` leaves the version out on purpose, so `core` of two toolchains would share all IDs. Should they be stored one day, the namespace has to have release and commit in it.
- **Time and memory** (measured, release, x86-64 Linux, 1.101.0): the file has 4.2 MB without bodies, 0.9 MB of it for `libc`. Loaded in 48 ms, plus 13 ms for `rustc -vV`; the process grows by **6 MB**. An entry is made from its bytes when it is first asked for (`known/stored.rs`), as rustc does it with `LazyTable`. After every entry was read once the process has grown by 28 MB.
  Making it takes 10 to 19 s with four threads and 1.1 GB, once for each toolchain. That memory does not go back to the system while the process lives, so ploke makes the file in a process of its own: it starts itself with a hidden first argument (`std_source/maker.rs`). Measured on 2026-12-31 with a small package: first index 13.0 s, of it 12.3 s in the other process with 1.2 GB; second start 0.6 s. ploke itself has 132 MB after the first and 130 MB after the second. The rest is in [design-outside-signatures.md](design-outside-signatures.md), section 5.

**Two traps**, for whoever changes something here:

- **The small record alone does not notice each change of the form.** When the ID was taken out of `Ty::Outside`, it stayed the same, since nothing in `known/small` has such a type. That is why the text of `stored.rs` is in the sum. And when `libc` came in, the content of the real record changed and the sum did not. So `known/small` has to have each package that the reader takes in, which a test asks for. If the reader starts to make something else of the same source, `known/small` needs an example of it.
- **Macros of the compiler stand in the source with empty rules**: `macro_rules! assert { .. => {{ /* compiler built-in */ }}; }` under `#[rustc_builtin_macro]`. With these, `assert!(f())` would become nothing, and the call of `f` would be gone without a sign. `Definition::is_built_in` has to be asked wherever a definition is found, by its path or by textual scope (`expand/names.rs`, `expand/bodies.rs`).

**Bodies are part of the format from its first version.** For each function one of: *kept*, *not read* (open, never "calls nothing"), *has none* (foreign function, intrinsic). A kept body is the tree of lane `calls`, with each name in it already replaced by its item, since names do not depend on our types. A method call stays what it is: its name, its arguments and the traits in scope there. So `sort_by(f)` and `collect()` are solved at our call, by the solver that does it for our code. What a call in it can be:

1. a known function, with type arguments in terms of the parameters around it;
2. a call on a parameter, `dyn` or function pointer, and the `Drop` of a `T`: solved at our call;
3. an edge to one of three places that a program has once: **panic hook, allocator, allocation error**. The other design measured why: 1,539 of 3,352 compiled functions of `std` (46%) reach the start of a process or thread, an open or an unlink, since any `v[i]` can panic and the default hook prints a backtrace. With these edges it is 78 (2%). Each of the three is checked once for the whole program;
4. the ground: foreign functions, system calls by number, intrinsics, assembly. A closed list. One without a line there is open.

They are filled in after the signatures, first for the functions that ploke's own code calls. Nothing before has to be done again for it: the reader never drops a body, it only does not lower it yet, and each function has its place in the record, public or not.

**How code asks it.** `Member::impls_with(others, &record)` gives the same `Impls` as `Member::impls`, with the record in place of the hand-written table.
- `method`, `item`, `field`, `steps`, `normal`: as for our own types. A method of `std` is in `OutsideMethod.one` with its output, and `Method.of_std` says which one it is.
- `signature_of_std(solver, item, args, around)`: inputs, output and conditions, with an unknown for each parameter. For a body that finds these unknowns by its arguments.
- An answer from the record is one of three: found, "does not exist", or `AtLeast` with the reason. A trait of another package in scope is such a reason: `len(self)` in it would come before `Vec::len(&self)`. The answer then has `Vec::len` and that gap.

Rules that the source does not say and rustc has: methods behind a feature come last (`pick_core`); a method in no trait does not fit if its output has no value (`as_deref` of an `Option<u8>`, `consider_probe`); `T: PointeeSized` takes away `Sized`; the prelude is that of the edition; `into_iter` of arrays and boxed slices by edition. `StructuralPartialEq`, `TrivialClone`, `ConstParamTy_`, and `AsyncFn` of functions and closures have impls that nobody writes: always open, never "no".

**Checked by rustc** (75 types, each of the 2,895 method names in the record; `x.name((), ..)` with too many arguments, so that rustc names the impl): 3,483 methods found and all the same; 10,589 of the "does not exist" (one in 20) all right; 3 open (`AsyncFn` of a closure), where there is none; 2,811 outputs compared and all right, 672 calls that rustc could not judge for want of a type or `mut`. Another 1,927 answers ended in an error about the arguments or the feature before that; the method was there.

**Traits, checked by rustc** (236 types; each public trait of `std` with at most one parameter, that one filled in seven ways; 161,188 questions, asked of rustc as `fn a() where Vec<u8>: Clone {}`):

| | |
|---|---|
| Has the trait, rustc agrees | 6,729 |
| Does not have it, rustc agrees | 131,093 |
| Wrong | 0 |
| Open, and rustc says yes | 634 |
| Open, and rustc says no | 5,951 |
| No question that means anything (`From<str>`, `Fn<u8>`, a private path) | 16,781 |
| Associated types with the same value | 812, and 17 that cannot be written in a program |

Most of the open ones are about nine traits whose impls nobody writes (`Unsize`, `Pointee`, `DiscriminantKind`, `Field`, ..) or about `CoerceUnsized` and `DispatchFromDyn`, of which each has an impl for a `pattern_type!`. The rest fail at `Thin` (`*const T: Default`) and at `Default` of arrays. Traits with two parameters or more were not asked.
The first run found one fault: `PhantomData<T>` has no field in the source, but counts as one for `Send`, `UnwindSafe` and `Forget`. The solver has a rule for it now.

**The record against rustdoc** (`cargo xtask compare-rustc --std <folder>/library`, three minutes): the names of all traits, types, impls, methods, functions and consts of the five packages, private ones too. rustdoc has 34,836 of them; 170 differ, and each stands in `xtask/src/compare_rustc/standard.txt` below its cause. A new difference makes it fail, and so does a line there that is none any more. Two are gaps of the record (`ConstParamTy`), the rest is how rustdoc counts.
Values of generic associated types (`type Cast<T> = ..`) and `StructuralPartialEq` and `TrivialClone` from derives are left out by rule. Planted faults: an impl, a method and an impl too many (a test), and `target_has_atomic = "64"` taken away (by hand: ten lines). It compares names, not the types in signatures; for these, see the two tables above.
**The other witness, calls in the compiled `.rlib`, is not built:** it judges bodies, and no body has steps yet.

**Runs that belong to a change of the reader or the record**, with `rust-src` of the toolchain in the folder:

    PLOKE_RUST_LIBRARY=<folder>/library cargo test --locked -p syn_parser --lib std_source -- --include-ignored

The suite itself needs no source: `resolve/impls/known/small` has a few dozen items of the five packages, read like the real ones, and rustc judges the answers with the real library.

**Open:** a call of a private macro or function from another module of the *same* file is not told as a mistake of names; only another file is.

## Two ways, and why this one

| | **A. `std` as three more packages of the workspace** | **B. A record for each toolchain** (chosen) |
|---|---|---|
| How | `Member::read` for each; the solver finds `Vec` as one of our own types | The same reading, kept without what only the graph needs (docs, places in the text, hashes) |
| For it | No second form of an item | Read once for each machine. The solver keeps its keys and its rules about `Sized`, `Fn`, `Drop` |
| Against it | Every start of ploke reads 1,045 files again (5 s) or keeps a graph of some 100 MB. The rules of the language name traits by `StdId`; each would then have two identities, in about 40 places. IDs without a version | A second form of an item, to be kept in step with what the solver asks |

Also looked at: **rustdoc JSON** is exact, but needs the same source, an unstable option, a build of `std` of a minute or more, and its format changes with versions. It is the judge instead. **`libstd.rmeta`** is on every machine and has all of it, but only the same rustc can read it. **Growing the table by hand** has stopped paying: 45% of the questions between items of `std` are undecided.

**How others do it.** *rust-analyzer* does A: `project-model/src/sysroot.rs` finds the folder (`discover_rust_lib_src_dir`, or `RUST_SRC_PATH`), `load_workspace` runs `cargo metadata` in it or uses a fixed list of crates (`stitched`), and `sysroot_to_crate_graph` (`workspace.rs`) adds them as ordinary crates without `test`. If the folder is missing it runs `rustup component add rust-src` by itself (`discover_rust_lib_src_dir_or_add_component`), which ploke will not do. Its parser knows `const trait`, `impl(..) trait` and `final fn` (`parser/src/grammar/items.rs`).
It finds `Sized` and `Fn` by `#[lang]` (`hir-def/src/lang_item.rs`), and methods of `u8` or `[T]` by looking in the crates of the sysroot (`with_incoherent_inherent_impls`). It reads everything again at each start. *rustc* does B: each crate is reduced once to a table by item (`rustc_metadata/src/rmeta/mod.rs`: `fn_sig`, `generics_of`, `impl_trait_header`, `inherent_impls`, `lang_items`), and a program that uses it never reads its source.

## Required or shipped

**Decided by the owner on 2026-12-31: `rust-src` is required, and records are not shipped.** What was compared:

| | `rust-src` required | Records shipped with ploke |
|---|---|---|
| Size | 6 MB to download, 84 MB on disk for each toolchain | For each toolchain **and** target 3.2 MB without bodies; with bodies several times that, to be measured |
| What a user does | `rustup component add rust-src` once for each toolchain. Without `rustup`: a package of the distribution | Nothing |
| Another version | Works for any stable version, unless new syntax stops it loudly | Only versions that ploke was released with. A new Rust every six weeks needs a new file |
| Licence | Nothing is passed on | `std` is MIT or Apache 2.0. The record is made from it, so the notice goes along |
| Bodies | All | All that were kept when it was made. A shipped record can answer the question about bodies as well as the source can, if its version was made with them |
| Checked against the linked library | Yes, each file | Yes: it carries the MD5 of each file it was made from |

Both can be had together: shipped for some versions, and the source for the rest. The reader takes a folder and a version either way.

## Steps, each with the test that fails first

1. **Read.** The three packages go through with no file refused, all files agree with the `.rmeta`, and every macro call that is not expanded is on a list with its reason. An unknown `cfg` name or attribute stops with its place. A made-up new form (`frozen trait X`) stops with its place. Reading of our own packages stays the same: rows of all downloaded packages compared.
2. **Record.** Every line of `std_items.rs` follows from it. It was checked by rustc, so each difference is a fault of one of them.
3. **Solver.** `known()` takes the record. `compare-rustc --impls` and `--methods` on the 13 packages: wrong stays 0, and undecided falls from 45% for `std` alone.
4. **Judge, in `xtask` only: two witnesses.** Rustdoc JSON of the same source for signatures: 200 types and traits that ploke uses most, methods, impls and associated types, as resolved, open and missed. The calls in the compiled `.rlib` for bodies: a door that the compiled function reaches and the record does not is a fault. A planted fault (an impl, a `cfg`, a call taken away) has to make them fail. Then how many of ploke's method calls have a receiver from `std`, and for how many of them this gives the method.
5. **Bodies** of the functions of `std` that ploke calls, once the tree of lane `calls` is stable.

**What to expect.** Between impls, `std` settles at most 6% of the method questions that are open today. Signatures are needed for the types of expressions; the gain for the check is in the bodies.

**Not known yet:** whether special impls (`default fn`, 20 private traits) lead to "several fit" where rustc picks the narrower one; whether a record for one target is enough for a project that builds for two; the size of the record with bodies.
