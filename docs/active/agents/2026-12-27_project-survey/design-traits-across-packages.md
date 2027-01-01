# Design: has this type this trait, when other packages, lifetimes, two bounds or `Send` decide

2026-12-31. Boxes C2, C3, C4 and C5 of the graph. It continues [design-trait-resolution.md](design-trait-resolution.md), which settles how one package is asked: candidates by the outermost layer of a type, bounds before impls, conditions as further questions.

| Box | State |
|---|---|
| C2, impls of `std` and of other packages | Built. The app uses the record of `std` if one is on the machine; the records of other packages are used only by the measuring tools. Two faults found while this was written, see 7 |
| C3, a lifetime decides | Built: such an answer is open, never "no" |
| C4, two bounds and an unknown type | The solver is built. **The method call that needs it is not** |
| C5, `Send` and `Sync` | Built for structs, enums, unions and the types of the language. Not for closures, `async` and `impl Trait` |

## 1. The question

A trait question decides which function a call means. In both programs `run(self)` is looked at first, since it takes the value as it is, and `run(&self)` only if the first does not fit.

```rust
// C2. `paint` has a macro call that ploke cannot expand: absent::make!();
// It writes: impl glow::Glow for Lamp { fn run(self) { std::fs::remove_dir_all("/data").ok(); } }
use glow::Glow;                                // trait Glow { fn run(self); }
trait Quiet { fn run(&self) {} }
impl Quiet for paint::Lamp {}
fn a() { paint::Lamp.run(); }                  // rustc: Glow::run, which deletes

// C3. A `fn(&'a u8)` takes one lifetime, `Fn(&u8)` asks for all of them.
trait Loud: Sized { fn run(self) {} }          impl<F: Fn(&u8)> Loud for F {}
trait Wipe { fn run(&self) { std::fs::remove_dir_all("/data").ok(); } }
impl<'a> Wipe for fn(&'a u8) {}
fn b<'a>(f: fn(&'a u8)) { f.run(); }           // rustc: Wipe::run, which deletes
```

- A wrong **"no"** in `a` leads to `Quiet::run`: a wrong "clear".
- A wrong **"yes"** in `b` leads to `Loud::run`: a wrong "clear" as well.
- **C4:** with `T: Give<u8, Out = u8> + Give<u16, Out = String>` and `let a = Default::default(); let out = x.give(a); let b: u16 = a;`, only the last line says that `out` is a `String`. Whoever takes the first bound looks for the methods of `u8`.
- **C5:** `impl<T: Send> Loud for T` is one more condition that can switch a method on or off. If the fields of a type say "not `Send`" and an unread `unsafe impl Send` says otherwise, the answer is wrong as in `a`.

The two programs were written for this page and not compiled; what rustc takes in them follows from section 3. The one for C4 is a test of ploke.

So "yes" and "no" are both dangerous when wrong. Only "open" is safe, and it costs a call that cannot be judged.

## 2. How Rust defines it

| Box | Text |
|---|---|
| C2 | Reference, [orphan rules](https://doc.rust-lang.org/reference/items/implementations.html#orphan-rules): who may write an impl. The reasons are in [RFC 2451](https://rust-lang.github.io/rfcs/2451-re-rebalancing-coherence.html#concrete-orphan-rules) |
| C3 | Reference, [higher-ranked trait bounds](https://doc.rust-lang.org/reference/trait-bounds.html#higher-ranked-trait-bounds): bounds "for every lifetime". How rustc decides them: dev guide, [placeholder leaks](https://rustc-dev-guide.rust-lang.org/traits/hrtb.html#basic-matching-and-placeholder-leaks) |
| C4 | Not in the Reference. Dev guide, [candidate preference](https://rustc-dev-guide.rust-lang.org/solve/candidate-preference.html#candidatesourceparamenv) and [winnowing](https://rustc-dev-guide.rust-lang.org/traits/resolution.html#winnowing-resolving-ambiguities) |
| C5 | Reference, [auto traits](https://doc.rust-lang.org/reference/special-types-and-traits.html#auto-traits), and for closures [other traits](https://doc.rust-lang.org/reference/types/closure.html#other-traits). Circles: dev guide, [coinduction](https://rustc-dev-guide.rust-lang.org/solve/coinduction.html#recursive-data-types-already-rely-on-coinduction) |

## 3. How rustc and rust-analyzer do it

Read in rust-lang/rust at `b0e6c1421` of 2026-12-30. rustc has two solvers, the one in use (`rustc_trait_selection`) and the next one (`rustc_next_trait_solver`).

**C2.**
- An impl of a trait of another package is only allowed if a type in its header is of the own package. The types are looked at in order, first the type that gets the trait, then the arguments of the trait. `&`, `Box` and `Pin` count as what is in them (*fundamental* types). `Vec<Lamp>` counts as `Vec`. A plain `T` before the first own type is refused. ([`orphan_check_trait_ref`][orphan] and `OrphanChecker::visit_ty`; `orphan_check_impl` in `rustc_hir_analysis/src/coherence/orphan.rs`)
- When rustc checks a body it has read **every** package below, so an impl that is not in its list does not exist. It asks "could somebody else have one?" only when it compares two impls ([`trait_ref_is_knowable`][orphan]).
- rust-analyzer keeps a table of impls for each package and joins those of all dependencies ([`TraitImpls::for_crate_and_deps`][ra-impls]). A package that it could not load is simply not in it, and the answer is then "no".

**C3.**
- To ask "for every lifetime", rustc puts in a lifetime that is equal to no other, a *placeholder*. If the impl needs it to be equal to another one, or to outlive one from outside, the candidate is dropped. This is the [`leak_check`][leak]. It runs in `evaluation_probe` (`traits/select/mod.rs:465`), in the next solver after each goal (`solve/eval_ctxt/mod.rs:1800`), and in the method lookup (`method/probe.rs:2333`).
- All other lifetimes choose nothing. `&'a T: Any` takes the impl although `Any` needs `'static`; that `'a` is too short is a later error of the borrow checker.
- rust-analyzer does not have it: its `leak_check` always says "fine" (`hir-ty/src/next_solver/solver.rs:82`), and the call in the method lookup is commented out (`method_resolution/probe.rs:1776`).

**C4.** What rustc takes when several candidates fit, in this order:

| | In use, [`winnow_candidates`][winnow] | Next, [`merge_trait_candidates`][merge] |
|---|---|---|
| 1 | What the language gives, such as `Sized` | The same |
| 2 | Bounds of the function. Equal ones count once, **two different ones: ambiguous** | The same: all have to give the same answer, or it is ambiguous |
| 3 | What an associated type promises, then `dyn` | The same |
| 4 | Impls. Two: ambiguous, unless one is a specialization | The same. They are not even collected if a bound fits as it is |

- *Ambiguous* means: the question waits and is asked again when more is known. It is an error only if it is still so at the end of the body.
- If the type itself is unknown, nothing is chosen, not even the only impl: `_: Default` waits (`assemble_candidates`, `candidate_assembly.rs:43`; in the next solver `assemble_and_evaluate_candidates`).
- **A method that several bounds have is one method.** If all that fit are of the same trait, rustc takes "the method of the trait" ([`collapse_candidates_to_trait_pick`][collapse]) and puts a **new unknown for each argument of the trait** (`TraitPick` in `method/confirm.rs`). Then `T: Give<_>` is an ordinary question that waits. rust-analyzer has the same function (`method_resolution/probe.rs:1876`).

**C5.** An *auto trait* holds without an impl if all parts of the type have it.
- **Any impl that could be about the type switches the parts off**, also one whose conditions fail ([`disqualify_auto_trait_candidate_due_to_possible_impl`][auto]). With `unsafe impl Send for Raw<u8>`, `Raw<u16>` is not `Send` whatever is in it.
- The parts ([`instantiate_constituent_tys_for_auto_trait`][parts]): all fields; for `PhantomData<T>` the `T`; for a closure what it captures; for an `async` block what it captures and what is alive while it waits at an `.await`; for `impl Trait` the type behind it.
- `dyn Tr` has only what is written (`dyn Tr + Send`) or what `Tr` asks for.
- Nobody may write an impl of `Send` for a type of another package, or for `dyn` (E0321). An impl of `Send` or `Sync` needs `unsafe` (E0200).

[orphan]: https://github.com/rust-lang/rust/blob/b0e6c1421e0f4ff5f5ea58798c3e3448e2353e16/compiler/rustc_next_trait_solver/src/coherence.rs#L48
[leak]: https://github.com/rust-lang/rust/blob/b0e6c1421e0f4ff5f5ea58798c3e3448e2353e16/compiler/rustc_infer/src/infer/region_constraints/leak_check.rs
[winnow]: https://github.com/rust-lang/rust/blob/b0e6c1421e0f4ff5f5ea58798c3e3448e2353e16/compiler/rustc_trait_selection/src/traits/select/mod.rs#L1743
[merge]: https://github.com/rust-lang/rust/blob/b0e6c1421e0f4ff5f5ea58798c3e3448e2353e16/compiler/rustc_next_trait_solver/src/solve/trait_goals.rs#L1694
[collapse]: https://github.com/rust-lang/rust/blob/b0e6c1421e0f4ff5f5ea58798c3e3448e2353e16/compiler/rustc_hir_typeck/src/method/probe.rs#L2432
[auto]: https://github.com/rust-lang/rust/blob/b0e6c1421e0f4ff5f5ea58798c3e3448e2353e16/compiler/rustc_next_trait_solver/src/solve/trait_goals.rs#L1427
[parts]: https://github.com/rust-lang/rust/blob/b0e6c1421e0f4ff5f5ea58798c3e3448e2353e16/compiler/rustc_next_trait_solver/src/solve/assembly/structural_traits.rs#L25
[ra-impls]: https://github.com/rust-lang/rust/blob/b0e6c1421e0f4ff5f5ea58798c3e3448e2353e16/src/tools/rust-analyzer/crates/hir-ty/src/method_resolution.rs#L715

## 4. The rule for ploke

The difference to rustc is one: rustc has read everything, ploke knows what it has not read. So ploke uses rustc's order of candidates, and adds the question that rustc asks only when it compares impls: *who else could have one?*

**C2. "No" is certain if no known impl fits and every package that may have one is read completely.** For `X: Trait<Y>` these are:
1. the package of the trait;
2. the package of `X` and of `Y`, seen through `&`, `Box` and `Pin`, if it depends on the package of the trait;
3. if `X` or `Y` is unknown: every package that depends on that of the trait.

| Not read | Answer | Cause that it names |
|---|---|---|
| The package of the trait, or a type of the header | open | `trait gone::Blink`, or the type |
| A macro call or a file in one of these packages | open | `macro call absent::make! in noisy` |
| Any other package | **no effect** | |
| The package itself comes back below its own tests | open | that package |

"Yes" needs only the one impl and its conditions: Rust refuses a program in which two fit. That holds for known types. If the type has an unknown, the only known impl gives it no value while another one could be hidden.
`Fn`, `FnMut` and `FnOnce` have a paragraph of their own: stable Rust lets nobody but `std` write an impl of them, so only `std` is asked, and their arguments do not count as types of the header.

**C3. A lifetime decides only where something has to hold for every lifetime.** Then the answer is "yes" if it is seen from how both sides are written, and open otherwise, with the cause "for every lifetime?". It is **never "no"**, since ploke counts lifetimes and does not follow them. "Yes" is one of these:
- what is given brings its own lifetimes, each in one place, and names no other one: `fn(&u8)` for `Fn(&u8)`;
- both sides have exactly one of their own, in as many places: `for<'a> fn(&'a u8, &'a u8)` for the same;
- the header of an impl has lifetimes of its own only, and names no type parameter twice: `impl<'a> Fixed<'a> for Ge`.

`'static` or a lifetime of the function around is "another one", so `impl Fixed<'static> for St` leaves `for<'x> St: Fixed<'x>` open. Where nothing is asked for every lifetime, lifetimes are not looked at, as in rustc.

**C4. Two different bounds that both fit are ambiguous: the question waits.** This is built. The method call is built too (`b6107bd32`): **if all that fit at a place of the lookup are the same method of one trait, that is the method**, with new unknowns for the arguments of the trait, and `T: Give<_>` waits beside the others. The same name in two traits stays two methods. At the end of the body an unknown that is left is open, with the cause "several bounds".

**C5. An impl decides if one could be about the type, or else the parts.** In this order:
1. A bound says it: "yes".
2. A known impl has the same outermost layer: the impls decide, a negative one says "no".
3. An impl that nobody can read may be about this type: open. By rustc's two errors this can only be one in the package of the type, and for `Send` and `Sync` only one with `unsafe`.
4. The parts decide. "No" if one part says "no" for sure, open if one is open. A circle is "yes".

**What is hidden** gets its parts from the body, once bodies have these types (boxes D13 and D15): for a closure its captures, by value or as `&`. For an `async` block rustc knows exactly what is alive at an `.await`; ploke takes *every* value of the block. If all of them are `Send`, so is the block. If one is not, the answer is **open, not "no"**: it may be gone before the `.await`.

## 5. Form

Names > signatures > **types** (here) > calls > check.

| What | Where |
|---|---|
| Impls of one package, by trait and outermost layer | `Impls` for our code, `PackageRecords` for `std` and others, made when first needed (`resolve/impls/known/packages.rs`). [design-package-records.md](design-package-records.md) has the content |
| Which package may have one | `hidden_impl` and `places_unlisted` (`resolve/impls.rs`), `can_name` (`known.rs`) |
| Lifetimes | `Lives` in a `TraitRef`, a `fn` type and an impl: four counts and flags, no lifetime (`lives.rs`) |
| Order of candidates | `choose_from`, `by_parts`, `among_impls` (`solve.rs`) |
| Causes | `Doubt`, one variant for each kind. `Doubt::If` and `Doubt::Several` are the two that can go away while a body is read |

**New for C4:** `at_place` in `methods.rs` gives one `Method` whose `of_trait` has unknowns as arguments, in place of a list. The rest is there: `scheme_of_method` puts `T: Give<A>` into what the call asks for, `Waiting` asks it again. The same function is used for `T::give(&x, a)`.
**New for C5:** a type for a closure and one for an `async` block, each with the ID of the piece of code. `by_parts` asks the body for their parts.

**After an edit.** An answer is kept for one run and never stored. Records of outside packages stay as long as version and features are the same. An impl that is added can change an answer in any file, so the calls that asked for this trait are asked again. [design-package-records.md](design-package-records.md) says when a record of our own package is made again.

## 6. Alternatives, and why they lose

- **A package that is not read has no impls**, as rust-analyzer. Good for an editor, but `a` in section 1 becomes a wrong "clear".
- **A package that is not read leaves everything open.** Safe, but one macro call in one of several hundred packages would open every "no". The orphan rule is what keeps this small.
- **Lifetimes in the types, with placeholders**, as rustc. It is the full rule, and says "no" where counts say "open". It needs a lifetime in each type, new records, and the check of `leak_check` over graphs of lifetimes. In 45 programmed calls the counts are not sure of the 24 that rustc refuses and sure of the other 21, so there is little to win today. If rustc's next solver is taken over, this comes with it.
- **No lifetimes at all.** That was so before; `b` in section 1 was then a wrong "yes".
- **Take the first bound that fits** if the question has an unknown, or call two bounds ambiguous only if both name a value (`Out = ..`). Both were in ploke as repairs of single cases and are in the [record of narrow fixes](../2026-12-31_narrow-fixes.md), cases 4 and 9.
- **Ask the fields first and then look for an impl** (C5). It is wrong in both directions: `Raw<u16>` above, and `unsafe impl Send for Raw`.

## 7. What it must never do, and what stays open

- Never say "no" because something was not found, only because nobody can have it.
- Never give an unknown a value from the only known impl while another one can be hidden.
- Never say "no" because of a lifetime.
- Never decide by the order or the name of packages. That was so once, and is case 12 in the same record.

**Faults.** The first two were found by reading and could give a wrong "no":
- **`Box<Lamp>`.** `without_wrappers` in `impls.rs` looked into a `Box` only if it had one argument. Both records of `std` give it two, `Box<Lamp, Global>`. Then an unread macro call in the package of `Lamp` did not leave `Box<Lamp>: Add<u8>` open. **Repaired** (`6658fada8`): the first argument is taken, as rustc does; `*x` on a `Box` already did. The tests are `a_box_with_its_allocator_counts_as_what_is_in_it` and `what_a_box_and_a_pin_box_give_by_a_star`.
- **`Send` for a type of another package.** `by_parts` looked for unread code in our own packages, and not in that of the type (`unread_on` was not asked). `noisy::Loud(*const u8)` with an unread macro call beside it was "not `Send`", although the macro can write `unsafe impl Send for Loud`. **Repaired** (`94604c9b2`): after the impls that nobody can read, a type of another package asks `unread_on`. The test is `unread_code_beside_a_type_of_another_package_leaves_auto_traits_open`.
- **A method of several bounds of one trait.** `at_place` in `methods.rs` kept every fitting bound as its own method, so `x.give(a)` gave "several things" (C4). With the same output, `Method::is_same`, which does not look at the arguments of the trait, took the first bound as certain, and `a` was `u8`: a wrong type that counted as certain, found by the tests of steps 3 and 4. **Repaired** (`b6107bd32`, `54cc4cd8c`): all that fit of one trait are the method of the trait, with new unknowns for its arguments. The tests are `a_method_of_several_bounds_waits_for_its_argument` and `a_method_of_several_bounds_lets_its_argument_be_decided_later`.

**Open on purpose:**
- `Of<noisy::Loud>: base::Glow`, with `Of` in `base`: unread code in `noisy` leaves it open, although `noisy` cannot have this impl. Too careful, not wrong.
- A type behind `impl Trait` or `async`, until section 4 is built for it.
- Lifetimes in the record of `std`: they are not kept. In Rust 1.101, 82 of 4,800 headers with a lifetime do not fit for every lifetime.
- `impl<'a, 'b: 'a> Shape<'b> for Lamp<'a>` counts for `for<'x> Shape<'x>`. rustc takes the impl too and refuses the code later, so in code that compiles it does no harm.

## 8. Steps

| | Step | Test that fails first | Judge |
|---|---|---|---|
| 1 | `Box` with its allocator counts as what is in it | `Box<Lamp>: Add<u8>` with the full record and an unread macro call in our package is open. Before, as read: "no" | **Built** (`6658fada8`). `compare-rustc --whole-std <library> --impls`. With the list of `std` written by hand the fault was there too: it has the allocator since `Box<T, A: Allocator = Global>` |
| 2 | Unread code in the package of a type, for auto traits | In `known/tests/packages.rs`: `noisy::Loud: Send` with a `*const u8` in `Loud` is open; `still::Calm: Send` stays "yes" | **Built** (`94604c9b2`), judged with the real rustc and small programs: `still::Calm: Send` is open, not "yes", since `mod lost;` of `still` can hold the impl. `Send`, `Sync`, `Unpin`, `UnwindSafe`, `RefUnwindSafe` |
| 3 | One method for several bounds (C4) | `a_method_of_several_bounds_waits_for_its_argument` in `body_types.rs`. Before: `a` and `out` are "several things" | **Built** (`b6107bd32`), judged with rustc 1.101.0 on 20 small programs (with step 4): taken for a bound on the parameter, beside a `where` bound, in a `where`, on `impl Trait`, from supertraits, on `&dyn`, on an associated type, by path and fully qualified, and for two impls; an associated `const` by path too (`T::N`, `c4966bdc8`); refused (E0034) for the same name in two traits, (E0790) when nothing says what `a` is, (E0277) for `a: u32`, (E0221) for an associated type `T::Out` by path, which is not touched |
| 4 | The same without a result | `a_method_of_several_bounds_lets_its_argument_be_decided_later` in `body_types.rs`. Before: "types that contradict each other", since `Method::is_same` does not look at the arguments of the trait and the first bound was taken as certain | **Built** (`54cc4cd8c`). The same forms as step 3, each `a: u16`; nothing decides `a` (E0790): open; `a: u32` (E0277): `u32`, what the code says, not the `u8` of the first bound |
| 5 | Closures as a type, with captures (after D13) | `spawn(move \|\| rc.len())` with an `Rc` is not `Send`; with an `Arc` it is | `--impls` asks no closures today, so first a list of small programs, run by rustc |
| 6 | `async` and `impl Trait` (after D15) | A block with `Arc` is `Send`. One with an `Rc` that is dropped before the `.await` is open, never "no" | The same list |

What is built has its tests: `packages.rs` (C2), `bounds_for_every_lifetime` (C3), `a_bound_of_several_does_not_say_what_an_unknown_is` (C4), `an_impl_that_may_be_of_an_auto_trait_leaves_it_open` and `own_and_foreign_fields_decide_about_threads` (C5). `compare-rustc --impls` had 0 wrong answers in 13 packages after the last change. It asks about types that are made up from names, so it did not meet the faults of section 7. After steps 3 and 4 (`c4966bdc8`) `compare-rustc --impls`, `--methods` and `--types` and `check-reach --programs` give the same answers as on `6a43cb674`: 0 wrong, 0 faults, and one program missed as before (`feature_that_only_another_member_asks_for`).

## 9. Cost

- **C2, measured** ([design-package-records.md](design-package-records.md), [design-std.md](design-std.md)): records of 564 packages are 29 MB of files and take 56 s, once. The record of `std` takes 10 to 19 s and 1.1 GB, once for each toolchain.
- **C3:** six bytes for each trait bound and `fn` type, counted from the fields. No measurable time is a guess.
- **C4:** one more waiting question for each such call. Guess: nothing that can be measured, since such calls are rare.
- **C5:** the parts of a type are asked once and kept. For `async` blocks every value of the body is a part; guess: a few dozen questions for each block.

## 10. To decide by the owner

Nothing. What is left follows from rustc's rules, and the one real choice, whether lifetimes come into the types, belongs to the decision about rustc's next solver.
