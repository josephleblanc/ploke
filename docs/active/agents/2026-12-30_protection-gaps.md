# What the protection does not cover yet

Started 2026-12-30 at the owner's request. A living list: every step that closes, shrinks or finds a gap changes it here.

**First rule (the owner):** if a hypervisor could catch it, we should be catching it first.

## The aim

Some parts of the code are protected. Low-level functions, such as those that start processes or write files, may be present in or reachable from those parts only. This is checked before a child is compiled. Everything else may be edited by the
loop, over many generations, without a person watching. First with static analysis, then with proofs (Verus) where that ends.

This continues the target of June, `6114c8bd1:docs/workflow/evalnomicon/drafts/formal/detached-process-callgraph-proof-target.md` (not on this branch): no process outlives the runtime that started it, except through an admitted handoff.

For the agent this means no shell (the owner, 2026-12-30): neither a tool that takes a command line, which does not exist today, nor the way around it, where the agent writes code or a setting and `cargo test` or `cargo check` runs it (B1 to B3, E1, E2).

The test for each case, from the owner: "could this stop the loop?" The places that may need a low-level function are kept in the Claude doc "Ploke: what could stop the loop"; each needs a reason to exist.

A finished claim has this form: **"No child that passes the check can do X, provided that the things under 'Always trusted' work."** A child about which that cannot be shown is refused. So a limit of the check costs harmless edits, and lets nothing dangerous through.

**Forbidden depends on the place** (the owner, 2026-12-30): inside the protected part of the graph, reaching a low-level function is allowed. Where it cannot be told there what is reached, nothing is refused, but the owner sees it.

**Today no such claim can be made.** A first check measures how far away it is (`check-reach`, below) and blocks nothing. The call graph is on a branch, switched off, and knows calls by name only.

## How to read the tables

- **End:** how small the gap can become. *Closed*: nothing left. *Refused*: a child with it is not accepted. *Limited*: it can happen, and the core ends it. *Trusted*: named, not checked.
- A gap leaves the list only with a test or a proof that would fail if it came back.

## 1. What the code can reach

| # | Gap | Today | How it closes | End |
|---|---|---|---|---|
| R1 | **Method calls.** Which `x.run()` is meant depends on the type of `x` | 144,289 of 230,056 written calls in ploke with its tests (62.7%). First step of the types (`wren/m-calls`, 2026-12-30), whose types are never other ones than in rustc in 13 packages: of 233,300 calls of the form `x.name()` with those that macros make, 17,327 lead to a method (7.4%), 59,535 (25.5%) with the record of `std`. Most of the rest waits for signatures of other packages (57%) and for types that follow from later code or from closures (8%) | Types of expressions, trait resolution | Closed or refused |
| R2 | **Calls nobody writes:** `Drop`, `Deref`, operators, `?`, `for`, `.await` | Not recorded. By a text search in ploke, tests included: 11,600 `?`, 4,600 `.await`, 3,700 `for`; they can run 262 `From`, 44 `Drop`, 32 `Deref`, 51 iterators, 147 operators of ours | Added from the types, compared with rustc's MIR | Closed |
| R3 | **Function values:** function pointers, closures, `dyn Trait` | Not followed | Each function whose value is taken, and each impl of the trait, counts as called | Closed, with some harmless code refused |
| R4 | **Code of dependencies.** A harmless looking function of a crate can start a process, also through a trait or a closure we hand over | Not read by the app. Links to them stop at the name | Every package that is compiled in is read, indirect ones too, with the features and target of the build. "Only when needed" is for search, not for this check: a package that was not read counts as "may reach anything". A record of its calls is made once for each version, set of features and target | Closed for Rust, see U2 for C |
| R5 | **Macros that ploke cannot expand** | In ploke, by its own count: 1,748 of 24,782 functions reach code of a procedural attribute or `select!`, 11,747 with the derives of serde, thiserror, `clap` and our own (rough). Five macros and three families of derives are nearly all of it. No code from build scripts, but 15 of 560 packages include some. **How to know what they make is answered** ([research](2026-12-30_generated-code.md)): ask each macro once in a cage, check the answer like written code, and build from the recorded answers only. Tried on ploke with stand-ins in all 63 macro packages: 18,205 calls, none without an answer, no difference in the code of our packages. Not tried: a foreign macro in the cage, the check of the recorded code. Each call is recorded with its reason. Without a `Cargo.lock`, or if its version is not on disk, ploke takes the highest version that fits and marks the call. For the check such a call counts as not expanded | The record. Reading the output of a build is not enough: a macro can answer differently the next time, and a planted one did | Closed or refused |
| R6 | **Other build settings.** Features, targets and `cfg` change which code exists | One setting is stored. Since 2026-12-30 it is that of `cargo build --workspace`, and for tests that of `cargo test --workspace` (question 26, `merge-users.md`): each member has the features that the others ask for. Before, 185 functions, 723 methods and 811 impls of ploke were missing. The loop builds with `cargo build -p ploke-eval`: there `syn_parser` lacks the feature `test_tables`, and no code of ploke is for `not(feature = "test_tables")`. Nothing watches this. Other targets are not stored. Code under a flag that is off in this one setting, such as `#[cfg(not(debug_assertions))]`, is left out without a word: whole items are only counted, and statements will be a gap when `check-reach` reads the tree (`design-reach-tree.md`) | Check exactly the setting that is built | Closed |
| R7 | **Code that runs without a call:** functions placed in a start-up section (`link_section`), exported names (`no_mangle`) that replace others | Not looked at | Refused outside protected code | Refused |
| R9 | **Code outside that calls ours back:** `vec.sort()` runs our `cmp`, `to_string()` our `fmt`, and closures are handed over | "Outside" does not say that. Values put into a static and those that a caller hands over are open | The impls and closures that are handed over count as called | Closed, with some harmless code refused |
| R10 | **Panics.** Any `v[i]` or `unwrap` can panic; the default hook prints a backtrace, which opens files. Followed blindly, 1,539 of 3,352 compiled functions of `std` reach a process, a thread, an open or an unlink | Found 2026-12-30 by the independent design for `std` | Panic hook, allocator and allocation error are edges that a program has once, each checked once with every closure given to `set_hook`. Then 78 functions (2%) are left | Closed |
| R11 | **Code for tests only.** A method under `#[cfg(test)]` is in the graph as any other | In the code of its own package, calls outside of tests can be led to it. Other members see it no more since 2026-12-31: what stands under `cfg(test)` is not in the library that they are built with | As R6 | Closed |
| R12 | **A type in a signature with the name of a built-in type.** In a module with `use other::*`, the `u16` of `fn go(x: &u16)` is a struct of `other` if that has one | Closed 2026-12-30, in code and in signatures. Such a name keeps both meanings until the packages are linked: a type of the other package, or the built-in type if it is certain that it has none (a module with the name is none), or a gap if it was not read or takes in names that were not. Before, ploke took the built-in type and said nothing. Programs `struct_named_u16`, `module_named_str`, `trait_of_glob_import` and `signature_with_u16` in `tests/rustc_reach/fool.txt` | - | Closed |
| R16 | **`check-reach` decides by a name what only a type can say.** `let _: Ref = &OWN;` runs a `Deref` if `Ref` is a name for `&T` | Ten small programs were called `clear` and open a door; tried on two older states (`775d8caf8`, before the reading of the tree, and `356c05fd8`): both have it. Closed for: an alias under another name or from a glob import, `Self` and a type parameter that stand for a reference, a built-in number name that a glob can bring, `x as &T`, the ends of a range, `[x; 2]`, `break x`, and a package or crate called `core`, `alloc` or `std`. What a glob brings from code that was not read is `can't tell`. It took 153 functions from `clear`; rustc's MIR has a `Deref` in none of them. Programs `coercion_*`, `package_called_core`, `crate_called_alloc` in `tests/rustc_reach/fool.txt`. **The kind of rule stays**, so another such case is likely | The rules by name go when types decide ([design](2026-12-27_project-survey/design-unwritten-calls.md)) | Closed |
| R18 | **An `impl` inside of a function counts for the whole crate, and ploke did not look there.** `fn never_called() { impl L { pub fn go() { door() } } }` decides what `L::go()` runs | Five small programs were called `clear` and open a door. `Impls::with_local_methods` was made for it, and nobody called it. Now `Impls` reads the code itself (`resolve/impls/in_code.rs`), and there is no way to get one without it. Not looked at: a macro call that is not expanded in the place of a type, and what an attribute macro on an item in code makes. Programs `hidden_*` in `tests/rustc_reach/hidden.txt` | An impl in code gets a node, as in rustc: step 3 of `design-items-in-code.md`. Until then it is a doubt for its names, or for all impls of the package if it is one of a trait | Closed |
| R19 | **What a macro that ploke cannot run puts beside an item.** `#[ext::add] struct Z;` or `ext::make!{}` can bring `fn go()`, `fn Some(..)` or `type u8 = ..` into the module. Such a name goes before one from a glob import, the prelude or the built-in types, and ploke still takes that one | Seven small programs were called `clear` and open a door (2026-12-31), with the macro on a struct, on a function, and as a call. What the macro makes of the item itself is not trusted since then: fields, signatures, a `use`, a `macro_rules!`, also in a module with the attribute | In a module with such a macro, only names that the module itself defines or imports by name are certain. At most 224 of 2,820 clear functions of ploke would be lost (305 with derives of packages) | **Open** |
| R13 | **A module inside a function** does not say which names it surely lacks | `u8::MAX` beside an own `mod u8` in the same function is open | The module answers as one outside of code does | Closed |
| R14 | **Derives of `std`.** `#[derive(Clone)]` writes a `clone` that runs those of the fields | Their code is in the graph since 2026-12-30, word for word as rustc 1.101.0 writes it, after a build with that release. A gap in the row stays for: another compiler or no build; `fmt`, which hands the fields over as `&dyn Debug`; a derive beside one that is not known, which could be `Copy`; derives on items in functions. **No impl at all** has a derive whose name comes from a package that is not on disk: `object` and `gimli` (105 impls) write `use core::..` where `core` is also the name of an optional dependency, `rustc-std-workspace-core`. Cargo leaves it out, ploke cannot be sure of that, and the call of the derive says "the source of the package .. is not on disk". The step that reads all this for the check comes with `bodymacros` | `fmt`: with R3. In functions: with R5. `object`, `gimli`: the features of the build (R6) say that the dependency is not there, then the name leads to `std` | Closed |
| R17 | **Two things of one name, one for tests and one for the rest.** A module (`mod runtime` in `tokio` 1.52.3, whose tests turn on more features), or an import (`use super::mocks::JoinHandle` under `cfg(test)` and `use crate::blocking::JoinHandle` under `cfg(not(test))` in its `fs/file.rs`, seen with the feature `fs`) | The whole package is refused. The user sees "Parse failed for crate: <folder>. Reason: Duplicate definition path 'crate::runtime' found in module tree", and that the search and edit tools do not work until it is solved. Nobody can solve it, as the code is right. 1 of 945 packages when it is opened by itself; as a dependency it is read, without its tests. The two imports stop it later, with "multiple type candidates for `JoinHandle`". Known as F138 | (1) Each item and `mod` line says in which builds it is: without tests, with them, or both. (2) The tree of modules takes a second module of one path only if no build has both. (3) A lookup takes the item that is in the build of the code that asks; two that can be there together stay an error. Open: where else one path is expected to have one module (canonical paths, search, edits). It accepts more than today and is a part of the parked question of build targets (`test-targets.md`), so the owner decides when | Closed |
| R15 | **What is set once for the whole process and called from everywhere.** A global logger (`log::set_logger`) or subscriber (`tracing`) runs in protected code that logs, as a panic hook does in one that panics | The panic hook is on the list of `check-reach`. Loggers are not: they only looked like output. That ploke sets none where it should not is not proven, since `.try_init()` is a method and stays open | Each `trace!` or `log!` in protected code counts as a call of every logger that is handed over, or setting one is a protected entry point | Closed |
| R8 | **ploke misreads the code** | Compared with rustc for 12 packages: 6 items missing, 94 extra, 19 signatures differ | More packages, and the callees as well as the items | As small as measured, never zero by itself |
| R15 | **A trait of `std` with the name of another package.** `lazy_static` writes `impl lazy_static::__Deref for X`, which is `core::ops::Deref` | Until 2026-12-30 ploke said for sure that such an `X` has no `Deref`, since it took the names to be the same. The same held for a trait of `std` above one of another package (`T: other::Shape`). Now both are open, with the two paths. An impl whose items do not fit the trait of `std` is still told apart | The other package is read | Closed |
| R16 | **Items that a build script decides, if it never ran here.** `#[cfg(std_backtrace)]` counts as off then, and the package says so once, as a warning | Types under such a condition are open since 2026-12-30 (`anyhow`: its own `Backtrace` stood in for the one of `std` at 12 places). A function, method or impl under one is still named as if it were there for sure. In an impl whose header names such a type it is known, since the impl would not be there without it (2026-12-31). That looks at the two types of the header only: with `impl<T: Into<Cup>> Shape for Vec<T> {}` or `type Out = Cup;` it stays open | The check asks for a build with the same settings, and refuses without one. Until then the same rule for all items | Refused |
| R20 | **What is stored of the others gets old when one member is edited.** A new method in `base` changes what `x.go()` in `top` runs, also if `top` does not name `base` | Closed 2026-12-31 for `Database::store_member`: each member has a fingerprint of what others can see (`signatures`), and all that were read with another one are read again, over any number of members between. The edition of the library and what its build script set are part of it, the folders of this machine are not. If one cannot be read again, its types are open and not old. Tests for each kind of edit in `ploke-db/tests/unit/edited_member.rs`. Not covered: with `PLOKE_COMPILATION_UNION` a package is stored alone, a member that was removed is noticed at the next scan only, and without the feature `body_uses` a changed edition is not seen by macros between items | The same for these three | Closed |
| R21 | **`compare-rustc --between` leaves members out.** `ploke-eval`, `ploke-tree-egui`, `ploke-walk-ui` and `fixture_impls` are not compared: rustc runs out of memory for the first, two have no library, the last was not looked at | It says so in a line of its own, and its last line does not count them. So "0 wrong" says nothing about them | The last line names them; `ploke-eval` in parts, or a sample | Closed |

## 2. Code that runs while a child is built

A check of the finished program is too late for these.

| # | Gap | Today | How it closes | End |
|---|---|---|---|---|
| B1 | **`build.rs`** | 2 of our own, 102 locked for this platform. About 55 start other programs, so WebAssembly cannot hold them. 16 write Rust code, one of them (`pulp`) 117 KB with assembly; 6 build C code (U2) | Recorded once for each change of `Cargo.lock`, features, target or rustc, outside of the loop and looked at; children never run one. Our own two only hash sources: do that without a script | Closed, except for C |
| B2 | **Procedural macros** | 4 packages of our own, 59 locked | As R5: they run only in the cage, never in the build. Stand-ins, record and interpreter are protected code | Closed, still editable |
| B3 | **Settings that name programs to run:** `.cargo/config.toml` (linker, wrapper, runner), `rust-toolchain.toml` | Not looked at | Protected | Protected |
| B4 | **`Cargo.toml` and `Cargo.lock`:** a new dependency brings all of the above | Not looked at | Protected at first; later a new dependency passes R4, B1 and B2 like our own code | Closed |

## 3. Ways around Rust's rules

| # | Gap | Today | How it closes | End |
|---|---|---|---|---|
| U1 | **`unsafe`.** Wrong `unsafe` code can break every other statement here, since memory is no longer what the code says | About 60 places in our `src` folders; `forbid(unsafe_code)` in one file | None in editable code, `forbid` checked by rustc. In the core: a proof for each place | Closed for ours |
| U2 | **C code and other foreign code.** `Cargo.lock` names SQLite, OpenSSL, aws-lc, ring and onig, among others | Trusted without being named | Fewer of them; the rest in a process of its own with few rights | Limited or trusted, by name |
| U3 | **Inline assembly** | Not looked at | Refused outside the core | Refused |
| U4 | **Safe functions that break the rules:** writing to `/proc/self/mem` changes memory from safe Rust | Not looked at | Paths are part of the check, see E2 | Closed |
| U5 | **Unstable functions** can replace the output of the process or what a failed allocation does | `check-reach` has those that are known on its list. rustc 1.101 refuses `#![feature]`, so a child would also need `RUSTC_BOOTSTRAP` (a setting, or `set_var` before it starts Cargo) or a nightly | `#![feature]` is refused in children; the settings are B3 | Refused |

## 4. Too much of something allowed

No single call is wrong here, so a deny list does not help.

| # | Gap | Today | How it closes | End |
|---|---|---|---|---|
| Q1 | **Endless loops, waiting forever** | Single time limits | Proof that a loop ends where possible; a time limit by the core elsewhere | Limited |
| Q2 | **Memory** | No limit | An allocator of our own with a limit | Limited |
| Q3 | **Stack overflow** ends the process at once and cannot be caught | Not looked at | Recursion that the graph shows gets a limit of depth | Closed or limited |
| Q4 | **Number of processes, threads, open files** | No common limit | Protected entry points that count and refuse | Closed for processes, else limited |
| Q5 | **Disk space** | No limit | Writes through protected entry points with a budget | Closed |

## 5. Harm through an allowed door

| # | Gap | Today | How it closes | End |
|---|---|---|---|---|
| E1 | **A program we may start can do anything.** `git` and `cargo` run hooks, scripts and other programs | Called in several crates. By a text search at least 10 places outside `ploke-eval` start `cargo`, nearly all in tests; such a build goes around the record of R5, and one in a test of `ploke-db` did | Entry points with fixed programs and typed arguments, no free command lines | Closed for the call, the program is trusted |
| E2 | **Writing a file that something else runs or trusts:** git hooks, settings, the checker, another child's sources | 1,049 lines in 17 crates touch files (tests in `src` included) | Entry points with a folder for each purpose | Closed |
| E3 | **Network:** sending keys or data out, fetching code | The list of `check-reach` has what opens a connection and, since 2026-12-30, what looks up a host name: that sends text to a name server. 1,541 pieces of code reach a lookup in the compiled programs, all of them something else on the list too | Entry points for each service | Closed for the target, not for the content |

## 6. The check itself

| # | Gap | Today | How it closes | End |
|---|---|---|---|---|
| C1 | **A child changes the checker, the rules or the list of protected code** | Paths are protected by a policy in `ploke-eval` (by its documents, not checked for this list) | They are protected code. The parent's version checks, never the child's | Closed |
| C2 | **What is checked is not what is built** | For made code: the stand-ins (R5) can only return what was recorded, or stop the build | Build from the checked content, compared by hash | Closed |
| C3 | **The checker has a fault** | Tests | Planted violations it has to find; comparison with rustc; later proofs for its rules | As small as measured |
| C4 | **The core has a fault:** starting, limiting, ending and rolling back children | No separate core yet | Small, and proven with Verus | Closed, apart from what is trusted |

## Always trusted

These stay, whatever we do: rustc and LLVM, Verus and its solver Z3, the descriptions of `std` that proofs assume, the kernel, the hardware, and whoever runs the machine.

A limit set from outside (processes, memory, disk) is an **alarm and not a protection**. If it goes off, a gap was missing here: the child is ended, the gap is added, and the check gets a test for it.

## The numbers to watch

| | Now | Aim |
|---|---|---|
| Calls in ploke whose target is known, listed completely, or named outside | 33.3% of 230,056 (exactly one of ours 18.4%, one of a list 0.6%, outside with full path 14.3%), without calls inside 37,492 macro calls; 2026-12-30, branch `wren/m-calls`. It was 34.7% while a call with a doubt still counted as known | All, or the function counts as "not shown" |
| Pieces of ploke's code without tests (functions, closures, consts and so on) shown to reach no forbidden function | **`d79691885`, 2026-12-31, with type inference: 2,312 clear: 467 of 36,661 functions, methods and closures (1.3%), and 1,845 consts and statics.** Before: **`bee9b55fd`, 2026-12-31: 2,308 of 38,240 clear: 467 of 36,380 functions, methods and closures (1.3%), and 1,841 of 1,856 consts and statics. 34,333 cannot be told, 1,599 reach one (nothing taken as protected).** Before: **Merged with `356c05fd8`, after the repair of R16: 1,642 of 37,049 clear (259 functions, methods and closures; 412 before the repair), 34,064 cannot be told, 1,343 reach one. With the provisional list of protected places 587 are forbidden and 600 allowed.** State `8279e2241` (macros in code expanded, the types of `std` known): 1,299 of 34,849 clear (387 functions, methods and closures), 32,236 cannot be told, 1,314 reach one, 573 of these allowed by the provisional list. If only one thing is missing: the features of the build 644 more would be settled (question 26), unknown types 12,057, macros 453. Before: 1,866 of 32,250, of them 644 functions, methods and closures. **617 of 1,906 (later state) are not shown after all:** code under features that other members turn on is not read (R6), and two of four test programs were called clear wrongly. Since `33bd5cee6` they are "cannot tell": 1,290 of 33,846 clear, 31,421 cannot be told, 1,135 reach one, 557 of these allowed by the provisional list. 1,206 reach one, 584 of these from outside of the provisional protected places. 29,178 cannot be told; types would settle at most 16,572 of them. 2026-12-30, `cargo xtask check-reach` on branch `wren/m-check` | As many as possible: this is the surface open to edits |
| Functions that are `clear` and reach something on the list in the compiled programs `ploke` and `ploke-eval` (`cargo xtask check-reach --binary ploke-tui ploke-eval`, 2026-12-31) | 0 of 314 that could be compared; 153 are not in the programs, or not all of their code. Before: 0 of 167, 89 not there. Of the `can't tell` ones 11,414 of 25,853 reach nothing there: the most that could become clear, in this build. 3,815 reach the list only through `std::arch` (question 27) | 0, after each merge that lets something new be clear |
| Times an outer limit went off | Not measured | 0 |

## Order

1. R1 to R3, with the count above.
2. The list of doors, and a first check on ploke itself: who mentions them, `unsafe`, new dependencies.
3. R4, then entry points for processes and files (Q4, Q5, E1, E2).
4. B1, B2 and R5.
5. The core, with `ploke-eval`'s rewrite, and proofs for it.

## Repairs that are agreed and not built

Found with the table of names in `merge-users.md`. Each makes answers more exact; none of them may turn an open answer into a clear one without the test named here.

| | Repair | Condition |
|---|---|---|
| 1 | `check-reach` takes a gap that is only one of several possible targets for a certain one. `CodeGap` has to carry which of the two it is (`ploke-db/src/code_uses.rs`, `xtask/src/reach/stored.rs`). **Open, not started:** `Body::read` in `code_uses.rs` drops `Meant::OneOf`, so `outside()` in `stored.rs` guesses it from the number of ends (`is_alone`). `CodeGap` needs a field `how: Meant`; also used in `package_links.rs` and `ploke-tui`. `wren/m-calls` has changed `outside()` for steps that are not certain: look there first | Waits for types |
| 2 | `check-reach` doubts some links a second time, by their text (`is_doubtful`), though the graph now says itself what it doubts | As 1, and only if the programs of faults 1 and 2 of `review-call-graph.md` pass without it, also between packages. **Open, not started:** the cases are `a::L::go()` with a private `go`, `L::<u16>::go()` with `impl L<u8>`, `L::<String>::go()` with `impl<X: Copy> L<X>`, `{ use ext::*; run() }` below `use a::run`, and a macro in the block that makes `fn run`. 350 pieces have this reason, 1 has only this one. With types, method lookup answers it and `is_doubtful` can go |
| 3 | Items that stand inside code (`LeadTo::InCode`) have no row, so a name that leads to one stays open: 366 places | A change of the format, together with the next one |
| 4 | Built (`c8672bd6d`): the list is compared with where a function is defined, also in packages that were read. A line that leads to nothing is an error | - |
| 5 | A type named `str` or `bool` in one package makes these names doubtful in all packages (9 packages have one). **Open, not started:** `AllNames` in `stored.rs` has one set `taken` and one `aliases` for all packages; each package needs its own, with those of packages that a glob import of it reaches. `quiet_number_taken_elsewhere` then has to become `cleared`. It could give back part of the 153 functions of R16. With types, both sets go | Waits for types |
| 6 | With another release of Rust than 1.101, or an unknown one, every answer has the gap, also where `std` has no part in it, such as `T::glow` for a trait of ours. Too careful, not wrong. Only answers that asked the list of `std` need it | The solver has to say whether it asked. A program where only the other release has the door |
