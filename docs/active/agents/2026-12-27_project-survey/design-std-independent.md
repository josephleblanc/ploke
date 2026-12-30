# How ploke knows the standard library: an independent design

2026-12-30, for Rust 1.101.0 (`4fe83d837`), x86-64 Linux. Written without reading the other design. **M** = measured today with throwaway code, **G** = guess.

## Choice

**ploke reads the source of `core`, `alloc`, `std` and the packages linked with them like any other dependency, and keeps the result as one record for each toolchain.** Doors are named where their meaning is visible (`File::create`), and a walk up from the foreign functions at the bottom shows that none is missing. Rustdoc and the compiled library are witnesses against the reading, never a source of answers.

**What decides it:** most of `std` is generic, and what a generic function runs is known only at our call. `v.sort_by(f)` runs `f`; `x.iter().map(f).collect()` runs `next` of one type and `from_iter` of another. That needs `std` in the same form as our own code, solved by the same solver. No other way gives bodies with open type parameters.

## The ways compared

| | A. Source, read by ploke | B. What the compiler says (rustdoc JSON, `.rmeta`) | C. Table by hand (today, `std_items.rs`) | D. Calls in the compiled library (`.rlib`) |
|---|---|---|---|---|
| Signatures | All | All | 101 types, 86 traits; no `Vec::len`, no `Path::exists` | None |
| Bodies | All | JSON: none. `.rmeta`: only generic and inlinable ones | A person's claim | Only functions compiled in `std`: 3,352 |
| Is it the `std` that is linked? | Text of the same commit | JSON: no, see below | No | **Yes, exactly** |
| Without rustc, on stable | Yes | No, both need unstable flags or rustc's own decoder | Yes | Yes, ELF is stable |
| Next version | Loud: syntax, attributes | Format changes | Silent, until rustc is asked | Nothing |

**B loses** although it is right by construction. rustc stores tables per item (`fn_sig`, `generics_of`, `explicit_clauses_of`, `optimized_mir`, in `rmeta/mod.rs`) behind `METADATA_VERSION` and its own version string, and refuses any other compiler's file (`locator.rs`). `should_encode_mir` (`encoder.rs`) keeps optimized MIR only for functions that are generic or inlinable elsewhere. JSON has no bodies, needs the source anyway, and is built with `cfg(doc)`: for x86-64 it listed vector types of Arm and PowerPC (M).

**C loses** since each version has to be read again by a person, and a wrong line says "clear".

**D loses as the only source:** `Path::exists` is not in it, since it is inlined, and neither is any generic function until we use it. As a witness it is the best there is.

**rust-analyzer** does A (`project-model/src/sysroot.rs`): it runs `cargo metadata` on `library/Cargo.toml` posing as nightly, puts the real crates in place of `rustc-std-workspace-*`, and treats the result as normal crates. Taken. Not taken: it runs `rustup component add rust-src` by itself, and falls back to a fixed list of crates if metadata fails.

## What was measured

| Question | Result (M) |
|---|---|
| ploke's parser on `core`, `alloc`, `std` today | No graph for any. First causes: `const impl`, `const trait`, `cfg(target_thread_local)` |
| Files that `syn` can read, of 687 | `syn` 2 (ours): 571. `syn` 3.0.10: 685. `syn` 2 after dropping these `const`s: 685 |
| Impls of traits in `core` made by macros | 7,010 of 8,836 (79%). Without expansion the reading is worthless |
| Macro calls that `ploke-mbe` expands | 3,447 of 3,543 (97%). The rest: mostly `macro` definitions with `,` between rules, and one matcher |
| Against rustdoc, public methods written on types | `alloc` 699 of 699. `core` 3,536 of 3,570; the 25 missing I looked at are `Atomic<u8>` under its alias |
| Against rustdoc, impls of traits | `alloc` 868 of 888, none extra. `core` without SIMD 3,850 of 4,275: 198 missing are by-products of derives (`StructuralPartialEq`, `TrivialClone`), the others fit the calls not expanded, not all checked. 225 extra, those I saw are SIMD |
| Time and memory of the throwaway reader | About 4 s for all three on one thread; 247 MB peak for `core` |
| Compiled functions that reach a start of a process or thread, an open or an unlink | **1,539 of 3,352 (46%). With panics and allocation errors as edges of their own: 78 (2%)** |
| The same over the source, by names only, with the same cut | 15,369 of 29,506 (52%): names do not do, types are needed |
| Other versions, same reader | 1.95, 1.100, 1.102 beta, 1.103 nightly: the same two unreadable files (with `syn` 2 and the `const`s dropped). From 1.100 to 1.101: 143 methods and impls new, 28 gone, of 11,859 |

## The design

**Which `std`.** The commit from `lib/rustlib/multirust-channel-manifest.toml`, which also has the SHA-256 of the matching `rust-src` archive: it equals that of the official download (M). So the source can be checked without network. The record's key is commit, target, `cfg` of `std` and version of the reader. It also holds hashes of the `.rlib` and `.rmeta` files, checked before each build: otherwise harmless source could stand beside another library.

**The `cfg` is that of `std`'s own build, not the project's:** release, features `backtrace` and `panic-unwind` (G, from its manifest; D would show an error). Names only nightly prints, such as `target_thread_local`, go in a table for each target. A name in neither is an error, never "false".

**What is stored:** the rows of any dependency (items, signatures, bounds, impls), and for each function its calls, by kind:

1. a known function, with type arguments in terms of its own parameters;
2. a call on a parameter, `dyn` or function pointer (`T: Ord` runs `cmp`), and `Drop` of a `T`: solved at our call;
3. an edge to one of the few places a program has once: **panic hook, allocator, allocation error**. Functions carry "can panic", "can allocate"; each place is checked once for the whole program, with every closure given to `set_hook`;
4. the ground: foreign functions, system calls by number, intrinsics, assembly. A closed list; without a line there it is open.

The answer is one of three types: `Reaches(doors)`, `Clear`, `Open(reasons)`.

**Doors** are paths in `std`. The proof that the list is whole: every way up from a dangerous ground function must meet a door or a reviewed exception. An exception holds for the hash of the bodies it covers, so a changed body opens it again.

**Record, not rows in each project:** `std` has more functions than ploke (29,506 against 24,782) and never changes. One read-only file, shared by projects.

## Cases that would break it

| Case | Answer |
|---|---|
| `v[i]` can panic, the default hook prints a backtrace, which opens files. So half of `std` "opens files" | Edge of kind 3. The one cut that makes the rest usable |
| `HashMap::new()` can open `/dev/urandom`; `available_parallelism` reads cgroup files | Reviewed exceptions, from the 78 |
| `File::open` and `File::create` end in the same `open64` | Why doors are not at the bottom |
| `Command::spawn` can use `pidfd_spawnp`, a weak symbol that a list of plain imports misses; `syscall(n, ..)` can be anything | Weak names and constant numbers are ground; a number that is not constant is open |
| 280 intrinsics have no body, and `const_eval_select` and `catch_unwind` run what they are given | A line for each by hand |
| Specialization: 132 `default fn`; which one runs depends on the type | All that fit count |
| `[1].into_iter()` depends on edition, by `rustc_skip_during_method_dispatch`; `impl str` stands in `alloc` | Each `rustc_*` attribute is known as "matters" or "does not", else an error |
| Our `Drop`, `Ord`, `Hash`, closures, also stored and run later (`thread_local`, hooks) | Kind 2; a value that is handed over counts as called (R3) |
| `unsafe` in `std` that hides a call (`transmute` to a function pointer) | Open. That `std`'s `unsafe` is right stays trusted |

**Source missing:** ploke says which archive with which hash is needed, and stops. For the check, all of `std` is then open, so edits that use it are refused. For search, signatures are missing and marked. ploke may ship the record of the toolchain it is pinned to; that is a file it brings, not a download.

**Another version:** no record, no answer; never that of a neighbour. Making one takes seconds, and doors and exceptions are matched again. A door whose path is gone is an error. The toolchain itself is protected (B3).

**Several targets:** the text is parsed once, `cfg` is decided for each target, one record each. The linked packages come from the names of the `.rmeta` files (27 here), so a target that needs `dlmalloc` shows it.

**Noticing a wrong reading:** (1) what is not understood is stored as open with its place, and an unexpanded macro makes "this trait can have more impls" true; (2) `xtask` compares with rustdoc JSON, aim 0 missing and 0 extra, each exception named; (3) `xtask` compares with D: a door that the compiled function reaches and the source does not is a fault; (4) `compare-rustc --methods` on types of `std`; (5) planted faults: remove an impl, a `cfg`, a call, and see that (2) or (3) fail. All when a record is made, not in the check.

**What the next version breaks:** new syntax (fails to parse), new attributes and intrinsics (error or open), moved private functions (doors, exceptions). All refuse more; none lets something through, as long as (1) is kept.

## Weakest points

- **The bodies depend on ploke's trait resolution working inside `std`**: 26,664 method names called, counted once per function. What share stays open is not measured. If it is large, D can clear compiled functions that take no `dyn` or function pointer, as its own kind of proof.
- **Signatures alone gain little:** by the trait design's own count `std` settles at most 6% of the open method questions there. The gain is in bodies.
- The list of ground functions and exceptions is made by hand: short, but trusted.

## Order

1. Signatures. Needs `syn` 3 (**the owner decides**, a new major version; dropping `const` before parsing also works, but loses which impls are `const`), `macro` definitions, the `cfg` table. `std_items.rs` goes when the comparisons are at least as good.
2. Ground list, doors and exceptions, from D's 78 functions. Does not wait for bodies.
3. Bodies, first those of functions that ploke's own code calls, ranked by how many of our functions each keeps from being cleared. `hashbrown` and `libc` come here.
