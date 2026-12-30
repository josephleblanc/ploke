# Review of the call graph before it is merged

2026-12-30, by an agent that did not build it. Code read and measured at `06f494c62`; `c499d6b7a`, which turns it on by default, leaves the lookup, the tables and the queries as they are. Traits: `4746570b9`, read and not run. "Tried" means run; "read" means only seen in the source.
References: rustc `ff5f3eb0b`, rust-analyzer `fbe781720`, Clippy as in rustc 1.90, cargo-scan and Cackle `main`. rustc 1.101 is the judge.

**Verdict: merge after named changes.** The shape (no node for a call; owner, target, kind, places) is right and is what rust-analyzer returns. But it has links that are wrong, it is silent where it must say "not known", and three things about the tables should be settled before saved databases depend on them. As a base for the protection it is **not sound today**, and no query over it can be.

## Faults, the heaviest first

| # | Fault | Evidence (tried, unless marked) | Change |
|---|---|---|---|
| 1 | **Wrong links from `Type::name`.** `BodyResolver::member` takes the only inherent item of that name. It does not look at whether the code may see it, nor at the arguments and bounds of the impl | `a::L::go()` with a private `go`; `L::<u16>::go()` with `impl L<u8>`; `L::<String>::go()` with `impl<X: Copy> L<X>`: rustc takes the item of a trait each time, ploke links the other one and shows no gap. The second was also tried between two packages. rustc: `probe.rs`, `push_candidate` (`is_accessible`) and `consider_probe` | Now: a gap in these three cases. Then use `Impls::item` of the traits lane, which checks all three, and delete the second lookup |
| 2 | **Wrong links inside blocks.** A glob import whose package is elsewhere does not stop the search (`in_code`: `may_be_outside = true`, then on to the next scope). A macro in the block that makes `fn run` is not considered | `{ use ext::*; run() }` inside `use a::run` links `a::run`; rustc takes `ext::run` (`resolve_ident_in_lexical_scope` stops at the first scope that has it). In the case with the macro, the row at least has a gap for the macro call | A gap, as names in modules already have |
| 3 | **A gap in one target is hidden by a link in another** (`BodyReport::add_build`) | A file shared by library and binary calls `crate::go`. In the binary that is `std::process::exit`. Only the library's `go` is stored | Keep both |
| 4 | **"Nothing found" and "not read" look the same.** `body_gap` says that without a row all names have a link | 15,767 methods of derived impls in ploke have no row at all. A function under an attribute macro is recorded as written, not as the macro leaves it. Foreign functions have no code and no mark | A row with the cause for each item with code that was not read, or was changed by a macro |
| 5 | **A link to an item of a trait ends there**, and `count-calls` counts it as "exactly one" | `T::go(&L)`, `<L as T>::go()`, `Self::hook()` in a default method: nothing after the declaration. In ploke only 59 such calls, but they are easy to write | Mark it in the table, see "Decide now" |
| 6 | **Calls through `Default::default()` and the like count as "outside, known"** | They run our impls. At least 177 of the 35,191 in ploke are `Default::default` alone | Not known, until the type is |
| 7 | "Who uses this" reads whole tables | 200 ms; all that can reach one item: 0.6 s in the real database | A table by target: 0.3 ms and 3 ms |

"None is wrong" in the design is true for the packages compared (4,832 links), so 1 and 2 are rare in ordinary code. A child that is not trusted can write them on purpose.

## 1. How the references do it

| | Where | What it does | ploke |
|---|---|---|---|
| Names in code | rustc `late.rs` `resolve_block`, `try_resolve_as_non_binding`; `ident.rs` `resolve_ident_in_lexical_scope` | One stack of scopes; a block with items is a small module | The same idea, but as two mechanisms (`local` and `in_code`), and fault 2 is where they part |
| Methods | rustc `typeck_results.rs` `type_dependent_defs`, `adjustments`; rust-analyzer `infer.rs` `InferenceResult::method_resolutions` | One entry for each expression, kept for each function, not for the whole program | Not there yet |
| Who calls | rust-analyzer `call_hierarchy.rs` `incoming_calls` | Text search (`search.rs` `FindUsages`), then types only for the places found. Result: target and list of places (`CallItem`) | Same result, stored. `outgoing_calls` drops what it cannot resolve without a word; ploke's gaps are better |
| What is reachable | rustc `collector.rs` `collect_items_rec`, `UsageMap` | Edges in **both** directions (`used_map`, `user_map`). A function that is only named counts as used | `Value` does this. The second direction is missing |
| Deny lists | Clippy `disallowed_methods.rs` `check_expr`; Cackle; cargo-scan `effect.rs`, `scanner.rs` `scan_trait_method` | All look at **where the forbidden thing is named**. Clippy also counts a mention without a call. cargo-scan counts making a function pointer or closure as an effect of its own, and gives a trait item an edge to each impl | See 4 |

RUPTA builds call graphs from rustc's MIR by following pointers. Its README suggests 128 GB for large projects, so it is no model for the speed.

## 2. The shape, against alternatives

Same names, ploke with tests, bytes allocated by Cozo in memory, without the tables between packages. Times are medians of 7 runs:

| | Rows | MB | Users of | All that reach | Unknown by cause |
|---|---|---|---|---|---|
| **A. As built** (3 tables) | 90,952 | 26.6 | 121 ms | 774 ms | names only: no number, no place, no kind |
| **B. A row for each place**, as rustc keeps it for one function | 320,657 | 67.1 | 440 ms | 3,126 ms | 276 ms |
| **C. A, and each gap with kind, cause and start** | 90,952 | 33.1 | as A | as A | about 460 ms |
| **C and a table by target** | 148,388 | 41.6 | 0.3 ms | 3 ms | about 460 ms |
| **D. Nothing stored**, as rust-analyzer | 0 | 0 | needs the parsed code in memory; not measured | one search for each step | no |

"What an item uses" is below 0.1 ms in A and B. **Take the fourth: 15 MB more than now, 4.5% of the database.** It is not too many tables: links between packages belong to another pass and have to be replaced alone. What could go is the split of `body_gap` into `methods`, `macros` and `others`: one list with the shape of `body_outside.names` replaces it. Causes are spelled in two ways (`of a trait`, `OfTrait`); one is enough.

## 3. Will it carry the rest? Decide now

| To come | Fits? | Needed |
|---|---|---|
| `Lookup::One` | Half. It says what is *declared* and what *runs*; a row has one target | One more word in the key of `body_link`, `how`: **Runs**, **Names** (the declaration, for navigation), **AnyImpl** (an item of a trait, some impl runs), **OneOf** |
| `OneOf`, and `several` today | No. `Several` has the list and `transform_gaps` throws it away | Rows with `OneOf` |
| `Runs::Open`, `dyn`, `T: Tr` | As `AnyImpl`. **Do not store the impls with the caller**: a new impl would change the rows of every caller, also in other packages | One table, item of a trait to items of impls, joined when asked |
| `Lookup::Outside(types, traits)` | Yes: `body_outside.names` already takes several paths | |
| `Lookup::Unknown(because)` | No: `methods` is a list of bare names | Alternative C |
| Calls nobody writes, calls in macros | Yes, as new kinds. The place is the operator, or the macro call | |

**One type for the answer is not shared.** There are four: `Lookup`, `BodyCause` with `Found`, `Outcome` in `count-calls` and `Unlinked` in `ploke-db`. `Lamp::new` is worked out twice, by `member` and by `Impls::item`, and only the second is right. `item` still lacks consts and variants.

**The library's impls made again for each target (46 to 469 ms): the references avoid it.** rustc compiles a test as a crate of its own and reads the library's impls from its metadata (`CrateRoot::impls`), joined for each trait in `trait_impls_of_provider`. rust-analyzer keeps `TraitImpls::for_crate` and `InherentImpls::for_crate` for each crate and puts references together in `for_crate_and_deps`. So: one `Impls` for the library, shared, and a small one for each target that asks it next. `BodyResolver` does just that with its `library` field. The names should also be looked up once, for types, code and impls together.
At 40 us for a question, 138,458 method calls are 5.5 s of processor time, more than all of `body_uses` costs now. The cache by type, name and site is a condition, not an extra.

## 4. Protection

54 small sources, each with a function that is meant to stay hidden. They were compiled and run; ploke was asked for all that `start` reaches:

| Result | Number | Which |
|---|---|---|
| Found | 19 | aliases, re-exports, globs, nested items, closures, function pointers, tables of them, lazy statics, `#[path]`, `include!`, `cfg` pairs, `extern crate std as s` |
| Gap shown | 8 | `T: Tr`, `dyn`, `x.name()`, macros, modules in code, `.await`, an alias of a foreign type (its path is lost: `users_of_path` does not find it) |
| Rightly nothing, or a harmless gap | 2 | shadowing by a closure, a statement behind a `cfg` |
| Only a harmless name of `std` | 5 | `drop(g)`, `?`, `Clone::clone(&o)`, `Default::default()`, `std::cmp::max(a, b)` |
| **Nothing, no sign** | **20** | wrong links 5 (faults 1, 2); trait items 5; `Drop`, `+`, `for`, `*x`, `x[i]`, `==`, an `impl Drop` in another function 7; attribute macro, shared file, foreign function 1 each |

In ploke 19,086 of 40,192 functions reach neither `std::process` nor a gap. That looks like "safe". 15,767 methods were never read.

**rustc's way.** The coordinator's summary is right (`visit_rvalue`: a cast to `dyn` uses all methods of the vtable, a cast to a pointer uses the function; `visit_terminator`: `Drop`; `Instance::resolve` puts the types in). Three additions:
- Metadata has MIR only for generic, inlinable and `const` functions and coroutines (`should_encode_mir`). For all others rustc trusts that their own crate is complete, and the collector stops there (`should_codegen_locally`). It stores no list of who calls whom.
- Where rustc does not know the types, it takes **all** impls: `reachable_set` "conservatively mark[s] all trait impl items as reachable", because "we have no idea where that call goes". A wide rule is what rustc does itself.
- A call through a pointer or `dyn` adds nothing at the place of the call (`visit_fn_use` acts on `FnDef` only, `InstanceKind::Virtual` is skipped).

**A wide rule without types.** "Who names a type in code counts as reaching the impls of all traits for it." Functions that reach a door (`std::process::Command`, `std::fs`, the same of tokio), derived code left out:

| | Functions | By links | + impls of types made | + every method of that name |
|---|---|---|---|---|
| ploke | 24,087 | 4,791 | 5,110 | 16,920 |
| tempfile | 206 | 42 | 47 | 122 |
| which | 83 | 23 | 43 | 47 |
| cc | 230 | 18 | 18 | 46 |
| tokio, reqwest, cargo_metadata | 2,448 | 27 | 27 | 38 |

So it refuses about 1.3% more of ploke's functions, against 50% for "every method of that name". Measured only for values made by name. To be safe it has to count every type that is *named*, also in signatures and in `g::<L>()`, and **types in code are not recorded** (`visit_type` is empty). It needs that, macro calls, and the impls for all types (`impl<T> Tr for T`).

**"Who can reach it" is another question than rustc's.** The place where the value is made tells who is responsible, not who can run it:
- *Unprotected code makes the closure, protected code calls it:* right. The code stands in unprotected text, and is refused there.
- *Protected code makes it, unprotected code calls it:* **wrong if only the maker counts.** `|path| fs::write(path, ..)` handed out gives the door away, and the check stays silent.

What decides is where the door is named and what leaves the protected code. So I propose two rules in place of one search: (1) unprotected code names no door, nor a function outside that reaches one; (2) each protected function, closure or impl that reaches a door and can be called from outside the protected code (called by name, handed over as a value, or an item of a trait) is on a list of entry points that the owner approves. This needs no answer to "which impl runs" in unprotected code. It still needs types for methods of doors (`command.spawn()`); by name, 160 of 79,640 pairs of function and method name in ploke are `spawn`, `output`, `status` or `exec`.

**`-Zprint-mono-items` as the judge: yes, for binaries.** Tried on the 48 sources of one package (`-Zmir-opt-level=0`): the hidden function is in the list exactly where it ran. Limits: it is a list without edges, so one root for each run; a library has all its public functions as roots; functions of other crates that are not generic are missing, so each crate has to be printed.

**All packages that are compiled in.** ploke for Linux, without tests, has 758 outside packages on the machine; 757 were read, with their default features:

| | Rows | MB |
|---|---|---|
| As built | 540,536 | 144 |
| With C and the table by target | 825,741 | 218 |
| Their items, for comparison (`design-dependencies.md`, 869 packages) | 8.1 million | 2,478 |

The tables carry it. Parsing took 109 s, once. A record for each version, set of features and target can be made alone and joined later, if it keeps apart what is **finished** (written calls with a known end) and what is **open**:

| Crosses the border | rustc | The record needs |
|---|---|---|
| A generic function calls our impl | keeps its MIR, the user puts the types in | `AnyImpl` rows, and the list of impls of each package |
| A closure or pointer is handed over | counts where it is made | gap "a value" there, `Value` here |
| `dyn` | the vtable counts where it is made | the same as for impls |
| `Drop` of a `T` | drop glue for each type | a row "drops its parameter" |
| Code that runs without a call | `has_custom_linkage` is always a root | a list of roots for each package |

**What blocks it today:** `derive_crate_namespace` ignores the version, so two versions have the same IDs. 92 names among the 758 are there more than once. And packages are read with their own default features, not those of the build.

## 5. Speed and memory

| ploke, 4 cores | Without | With |
|---|---|---|
| Parse | 9.0 and 9.4 s | 9.3, 9.4 and 9.7 s |
| Store, with all lookups | 4.9 and 4.9 s | 6.2, 6.4 and 6.2 s |

So nearly all of the cost is in the second part, about 1.4 s: 0.43 s to look names up (0.51 to 0.94 s with types), the rest to make and store rows and to link packages. That is where to look, not in the parser. Done twice: the lookup of the same path in the same module (`link_code` has a cache, `use_in` has none), and files shared by targets. The references store nothing of this kind for the whole program, so there is no number to compare; rust-analyzer was not run.

## 6. The code

Readable, with exact comments, and in the style around it; the tests compare with text and places. I would send back:
- `in_code`: a loop, a recursion and a flag in one function of about 100 lines. Fault 2 hides there. Make a block a small module, as rustc and rust-analyzer do.
- `HolderIndex`, `member` and `through_self`: a second lookup of impl items, see fault 1.
- What is skipped without a trace: modules in code ("nobody writes one"), and any syntax that `syn` keeps as raw tokens (read, not tried). Both should be gaps. `extern crate` in a block ignores its `cfg` (read).
- `unlinked` in `code_uses.rs` turns causes from text into types, and every text that it does not know becomes `Other`. An unknown one should be an error.

## Not checked

`compare-rustc --bodies` was not run again. Trait code was read, not run. No test suite was run, since no code changed. The closure examples for "who can reach it" are reasoned from the source of the collector. The wide rule was not compared with rustc. Not tried: Windows, other features, edition 2015, build scripts, time travel after edits, memory of the whole process. Numbers for dependencies leave out the links between them. One more run with the feature gave 13.6 and 7.6 s; I left it out as disturbed, without knowing the cause.
