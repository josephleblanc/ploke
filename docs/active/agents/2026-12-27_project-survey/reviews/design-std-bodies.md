# Review: design-std-bodies.md (what the functions of the standard library run)

2026-12-31. Nothing of this page is built. Two parts of ploke that it leans on were read on `wren/m-all` and not run: the search for methods, and the reader of `std`. "rustc ran it" means rustc 1.101.0 ran the program; they are in `/tmp/claude-1000/s/148249410440/scratchpad/reviews/work-std/`.

## 1. In short

The plan is sound: steps, questions left open, the bottom judged by hand, two witnesses. The measurements are honest about what they do not show, and the sums add up.
**The list of steps is not complete.** "A value becomes a `dyn`" is missing, and the page's own rule for `dyn` needs it. Statics, starts besides `main`, and code made by the compiler are missing too.
These have to be in the format before the first record is written.
Its form of a question (whole types) is better than the pairs that the comparison took. Keep it, and add a limit.

## 2. Findings, worst first

**1. No step says that a value becomes a `dyn`.** Kind 1. rustc ran the case; the page is read.
```rust
struct Mine;                                    // with Display, Error, and a Drop that opens a door
let e = std::io::Error::other(Mine);            // our code never writes `dyn`
e.to_string();                                  // runs our Display
drop(e);                                        // runs our Drop
```
- The page: a `dyn` runs "every type that is turned into this `dyn` in the program", and "it is needed inside `std` too". But none of the 8 kinds records such a turn. Kind 7 is only a *function* that is handed on.
- Here `std` makes the `Box<dyn Error + Send + Sync>`. A list made from our own code does not have `Mine` in it. So the drop of an `io::Error` is "clear". The page counts 58 functions of `std` that drop one.
- The same in `Box<dyn Error>: From<E>` (each `?` in a function that returns `Box<dyn Error>`), `thread::spawn`, `Waker::from`, `write!` (the adapter in `io::Write::write_fmt`).
- The other design has the step (`Makes(Pointer, Ty)`). `design-outside-compared.md` does not list this difference, so nobody took it over.
- **Rule:** a step "type `X` becomes `dyn Tr`", with `X` in the own parameters. At a call its types are filled in, as in a question. rustc has the same: `MentionedItem::UnsizeCast { source_ty, target_ty }`.

**2. Statics, and starts besides `main`, are not steps.** Kind 1. Argument; the other design has programs for both, run by rustc.
- `std` stores code of ours and runs it later: the panic hook, the destructors of thread-locals, `Once`, the table of a `Waker`. The page has only the hook, as an edge.
- The end of a thread runs our drops. No function calls it. The other design lists the starts (its point 7), this page none.
- **Rule:** a step "touches this static", and a closed list of starts for `std`: `main`, a new thread, the end of a thread, the panic hook, the allocator, functions given to C (`atexit`, signal handlers).

**3. Code that the compiler makes has neither steps nor a line.** Kind 1 if it is read as nothing. rustc ran the case.
- `Vec<(D, u8)>::clone` runs `D::clone`, through a `Clone` of the tuple that no source has. The question `<(D, u8) as Clone>::clone` finds no function in the record.
- The page has "has none (foreign, intrinsic)". This is a third kind.
- **Rule:** a closed list as in rustc (`InstanceKind`): `Clone` of tuples, arrays and closures, drop glue, `Fn*` of functions, `dyn Trait: Trait`, `poll`. What is in neither list is a gap. The witness from MIR sees only calls in bodies, so it does not find this by itself. A small program for each line does.

**4. Whether `std` can panic is decided by our build and not by its own.** Kind 1 when the hook of a panic is a door. rustc ran it.
- `[255u8, 1].iter().sum::<u8>()` panics inside of `core` in a debug build and wraps with `-O`. The library is the same file.
- 60 places in `core`, `alloc` and `std` have `#[rustc_inherit_overflow_checks]`. `intrinsics::ub_checks()` and `overflow_checks()` work alike. The record is made with these checks off (`OF_PROGRAM` in `std_source`), which is right for `cfg` and wrong for these.
- **Rule:** arithmetic in a function with this attribute "can panic", unless the build is known to turn it off. These intrinsics count as "both branches". The page's rule for `if` on a const should name them.

**5. An exception must take away a door and not the function.** Kind 1 if done otherwise. rustc ran it.
- `File::open(Name)` runs our `impl AsRef<Path> for Name`. The page excuses functions such as `HashMap::new` and `Mutex::lock`, and says only "a reviewed exception".
- **Rule:** an exception names a function and *one* line of the ground. Questions, drops and other ground stay.

**6. The search for methods is wrong inside of `std`'s own bodies.** Kind 2, and from there 1. Read in the code of both sides.
- ploke tries stable methods first, and those behind a feature only if nothing else fits (`or_unstable`, `is_offered` in `methods.rs`: "As in rustc"). It asks whether the crate names the feature.
- rustc first asks whether the item is of the **same crate**, and then allows it at once (`eval_stability_allow_unstable` in `rustc_middle/src/middle/stability.rs`: `if !cross_crate { return Allow }`). It also allows what a macro with `allow_internal_unstable` writes, and features that are `implied_by` another.
- `core` names only 15 of its own library features (`core/src/lib.rs`). So in a body of `core`, an unstable method that rustc takes loses to a stable one that comes later.
- For our own code this has no effect. It matters from step 1 of this page on, which measures types in these bodies.
- **Rule:** an item of the own crate is always offered. Then features. Then the span of the macro.

**7. Questions with whole types need a limit that is written down.** Kind 3 or 4. Argument.
- The page says "the answer is a gap" if questions grow without end. It does not say where that is noticed. *Inside* `std` groups are joined once, before any call of ours. A function that calls itself with a larger type then grows there, not at our call.
- **Rule:** the limit belongs to the joining of a group. rustc's inliner has this exact case (`process` in `inline/cycle.rs`, recursion limit / 8). Over the limit, widen the argument to "every impl of this item". That can still be an answer; a gap cannot.

**8. The answers of `std` alone are not enough for circles through our code.** Kind 1 if done in one pass. Argument.
- `v.sort()` runs our `cmp`, which calls `other.sort()`, which asks another type. "Inside `std` once" is right for steps without questions. The rest has to run to a fixed point over `std`, packages and our code together, together with the sets for each `dyn`: a new type in a set gives new steps, and these give new types.
- The page describes two stages and no return from the second to the first. One sentence is missing, and the order in `check-reach` depends on it.

**9. What is trusted at the bottom is not all named.** Kind 3 as information; no wrong answer known. Read in rustc's source.
- Not in the source, but in the program: calls that LLVM adds (`memcpy`, `__udivti3`), and C code from `compiler-rt` in the official builds (`optimized_compiler_builtins`, `src/bootstrap/src/core/build_steps/compile.rs`, `std_cargo`).
- 75 of the 279 intrinsics have a body. rustc may use it or the backend's own version. The page counts them and does not say which counts. If the body is read, both have to be harmless.
- **Rule:** one paragraph "trusted", with these two.

**Sound, one line each:** panic and allocator as edges of the program (683 to 40); `#[track_caller]` changes nothing that runs, only an argument and a small shim; weak symbols, `dlsym` and system calls by number are covered; keeping a trait question open even if only one impl exists today is right and easy to forget; no doors at the bottom.

## 3. Contradictions

- **Steps or tree.** This page: "Steps and not the tree". `design-std.md`, "Bodies are part of the format from its first version": "A kept body is the tree of lane `calls`". This page says that it changes its mind; the other was edited later (31 December) and still has the old text.
- **Form of a question.** Kind 2 here: whole types. `design-outside-compared.md`: pairs, arguments left out. This page is right (see the review of `design-outside-independent.md`, finding 1).
- **Growing questions.** Here a gap. In `design-outside-compared.md` "cannot happen".
- **`dyn`.** Here the rule needs what the list of steps does not have (finding 1).
- **Version of the form.** Here "goes to version 2". The code has no version number any more, but a hash of the reader (`READER_HASH`, `known/file.rs`). Better than the page.
- **What is ahead.** Step 1 here says: measure before the format is fixed. `design-std.md` step 5 begins with the functions that ploke calls. The first is right.

## 4. Departures from rustc

| What rustc does | What the page does | Chosen? | Gain | Cost | Verdict |
|---|---|---|---|---|---|
| Stores for each body what it names, generic (`mentioned_items.rs`) | Its own list of 8 kinds | Happened. The page names the inliner as nearest; this one is nearer | A list that has been thought through for the same purpose | Findings 1 and 2 | **Change**: add `UnsizeCast` and statics. Use it as witness: it is in the MIR body |
| Stores MIR (`encode_mir`) only of generic and inlinable functions | Steps of all functions | Chosen | Non-generic functions hold the doors | Reading `std` once, 10 to 19 s | **Keep** |
| Walks from `main` with all types (`collect_items_of_instance`) | Answers for groups, questions at the call | Chosen | 5,897 functions instead of 171,006 | Less exact, needs a limit | **Keep** |
| Shims for code without source | Not mentioned | Happened | - | Finding 3 | **Change** |
| Same crate: stability is not asked | Asked | Happened; the comment says "As in rustc" | None | Finding 6 | **Change** |
| Overflow and `ub_checks` follow the final program | Off | Happened | - | Finding 4 | **Change** |
| Picks the most special impl once types are known (`specialization_graph::assoc_def`) | The question stays; both branches kept | Chosen | Right with our types | Needs the order of special impls at our call, or takes all that fit | **Keep**, all that fit is enough here |
| Panic is a call like any other | An edge, checked once | Chosen | 683 to 40 functions | A bad hook has to spoil the program as a whole | **Keep** |
| Lang items by attribute, symbols by linking | The same attribute, and a closed list | Chosen | A new one is an error | A look at each release | **Keep** |
| Macros of the compiler are expanded in `rustc_builtin_macros` | `assert!` and others still not read (13% of bodies) | Known gap | - | 4,092 bodies open | **Keep** until step 1, which begins with it |

Capslock works from the top: names of Go's library with a capability, by hand. Cackle too, with five short lists (`fs`, `net`, `process`, ..). Both judge the interface of the library and not what is below. The page proves the list from the bottom. That costs a list of a few hundred lines and finds what a list by hand forgets. It is the better way for this goal.

## 5. Sources

- **In full:** the page; `design-std-independent.md`; `design-outside-compared.md`; dev guide `implicit-caller-location.md`, `panic-implementation.md`, `lang-items.md`, `backend/monomorph.md`, `mir/optimizations.md`, `traits/specialization.md`; Reference `panic.md`, `runtime.md`, `special-types-and-traits.md`, `items/external-blocks.md`, `inline-assembly.md`; unstable book `core-intrinsics`, `rt`, `intrinsics`, `lang-items`, `compiler-builtins`, `libstd-sys-internals`; rustc `mentioned_items.rs`, `inline/cycle.rs`; `std/build.rs`, `std/src/sys/mod.rs`.
- **Only these parts:** `collector.rs` (lines 1-215, 380-640, 660-1330); `Instance::try_resolve`; `stability.rs` (`eval_stability_allow_unstable`); `probe.rs` (`pick_core`, incoherent impls); `bootstrap/.../compile.rs` (`std_cargo`); ploke `methods.rs` (the functions named). Capslock and Cackle: see the review of `design-outside-independent.md`.
- **Could not get it:** `resolve_associated_item` (`rustc_ty_utils` is not in the local copy).
- **Not opened:** rust-analyzer `hir-ty/src/mir/eval/shim.rs`, `design-check-reach.md`, and `std-open-steps.tsv`. The numbers of the page were only checked for their sums.
