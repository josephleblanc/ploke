# Review: design-traits-across-packages.md (boxes C2 to C5)

The page is of commit 7398cf36a, the code of branch `wren/m-all` at 0385e37db. "rustc ran it" means rustc 1.101.0 ran the program. What ploke does was only read: no build and no test of ploke was run. The two faults of section 7 are not repeated.

## 1. In short

The base is sound: the list "package of the trait, packages of the types in the header" is what rustc's orphan check allows. I tried to break it with arguments of the trait, blanket impls, `dyn`, fundamental types and two versions of a package, and found no form of header outside of it.
**"Read completely" is where it fails.** Four kinds of unread code in a package are not counted, and each makes a wrong "no" (findings 2, 3, 4, 6).
Before more is built: count these four; separate bounds without parameters in C4 (finding 1); correct two rules of C5 before closures and `async` are built on them (findings 7, 8).

## 2. Findings, worst first

**1. A bound that names no parameter does not come before impls.** Kind 1. rustc ran it; ploke's side read.
```rust
struct Lamp; struct Deep;
trait Shape { type Out; fn make(&self) -> Self::Out; }
impl Shape for Lamp { type Out = Deep; fn make(&self) -> Deep { Deep } }
trait Loud { fn run(self); }  impl Loud for Deep { .. }          // deletes
trait Quiet { fn run(&self) {} }  impl<T> Quiet for T {}
fn f(l: &Lamp) where Lamp: Shape { l.make().run() }              // rustc: Loud::run
```
- `choose_from` (`solve.rs`) returns the bound. `value_inside` then keeps `<Lamp as Shape>::Out` as a type of its own, for which `Loud` is "no". ploke takes `Quiet::run`.
- Second effect: `fn f(l: &Lamp) where Lamp: Give<u8> { let x = l.give(); let y: u16 = x; }` with impls for `u8` and `u16`. In rustc `x` is `u16`. ploke gives it `u8` from the bound.
- **Rule:** a bound is *global* if it has no type or const parameter, no lifetime parameter and no `for<..>`; `'static` is allowed. rustc prefers impls to global bounds (`winnow_candidates`; dev guide, candidate preference). Tried: `where Lamp: Shape<'static>` takes `Loud`, `where Lamp: Shape<'a>` takes `Quiet`. One exception: a value written in the bound (`Lamp: Shape<Out = X>`) still comes first (`project`, `assemble_candidates_from_param_env`).
- Such bounds are rare; how rare was not counted.

**2. Code inside of functions and `const _` of another package is lost.** Kind 1. rustc ran it with two packages; ploke's side read.
```rust
// package paint
pub struct Lamp;
pub fn unrelated() { impl glow::Glow for Lamp { fn run(self) { .. } } }   // or: const _: () = { impl .. };
// our package: trait Quiet { fn run(&self) {} } impl Quiet for paint::Lamp {}   paint::Lamp.run()  -> Glow::run
```
- For our own packages `in_code.rs` finds these. The record of another package takes only `unread.calls` and `unread.in_impls` (`make.rs`, `make`). Neither the impl nor an unexpanded macro call in a body gets there, so the package counts as read completely.
- `const _: () = { impl .. }` is how many derives write their output. rust-analyzer collects these on purpose (`method_resolution.rs`, `collect`).
- **Rule:** what `InCode` holds (impls and unread places) belongs in the record.

**3. A derive or attribute that is not expanded is not counted where type and trait are in one package, or on a trait.** Kind 1. The effect of the impl was run by rustc; ploke's side read.
- `one::Lamp` has an unread derive that writes `impl one::Glow for Lamp`. `places_unlisted` asks `unread_on` only if `of.package != id.package`. For one package it asks `unread_beside`, which does not know derives. So `Lamp: Glow` is "no".
- An attribute on a trait, such as `#[auto_impl(&)] pub trait Glow`, writes `impl<T: Glow> Glow for &T`. `KnownTrait::is_partial()` is true only for `std`, so the mark in the record is never used.
- The same two holes for our own packages are finding 1 of the review of design-trait-resolution.md.
- **Rule:** an unread derive or attribute on *any* item in the header (type, argument, trait, trait of a `dyn`) opens the question. The page's table says "a macro call or a file". It does not say that derives and attributes are treated differently.

**4. The package of the trait of a `dyn` is missing in rule 2.** Kind 1. rustc ran it; ploke's side read.
```rust
// package noisy:  pub trait Tr {}   impl base::Glow for &dyn Tr { fn run(self) { .. } }
```
- `dyn Tr` is a type of the package of `Tr` (`OrphanChecker::visit_ty`). The page names only "the package of `X`". The code does it for our own traits (`packages_with`), but for other packages it looks only at `Ty::Item`, never at the trait of a `Ty::Object`. With an unread macro call in `noisy`, `&dyn noisy::Tr: base::Glow` is "no".

**5. Rule 3 is not built for other packages, so an unknown gets a value from the only known impl.** Kind 2, kind 1 if the value has methods. rustc ran it; ploke's side read.
```rust
// base: impl Give<u8> for Lamp      noisy, from an unread macro: impl base::Give<noisy::X> for base::Lamp
let x = Lamp.give(); take(&x);       // fn take(_: &noisy::X). rustc: x is noisy::X
```
- `among_impls` protects this case with `hidden_impl`, which knows only our own packages. For an unknown argument no other package is asked. `x` becomes `u8`. The page forbids exactly this in section 7.
- **Rule:** for an unknown in the header, ask every package that can name the trait (`can_name` has the data). This may cost answers; measure it.

**6. C5: a hidden `unsafe impl` beside a known one.** Kind 4 (text only). The page's order lets a known impl with the same outer layer decide (rule 2) before unread code is asked (rule 3). With `unsafe impl Send for Raw<u8>` known and `unsafe impl Send for Raw<u16>` from an unread macro, `Raw<u16>` would be "no". The code asks (`among_impls`, `places_unread`). The page should say: rule 2 says "no" only if rule 3 finds nothing. The holes of findings 2 and 3 are open here too.

**7. C5: closures capture by `&mut` as well.** Kind 1 once built. rustc ran it.
```rust
fn mk(c: &mut Cell<u8>) -> impl FnMut() { || { *c.get_mut() += 1; } }
trait Loud { fn run(self); } impl<T: FnMut() + Send> Loud for T {..}      // mk(&mut c).run() -> Loud
```
- The page says "its captures, by value or as `&`". `&Cell<u8>` is not `Send`, `&mut Cell<u8>` is. Taken as `&`, a "no" is wrong. (The page keeps such an answer open for `async` blocks only.)
- **Rule** (Reference, closure types): the parts are the captured *places*, each by value, `&` or `&mut`; a unique borrow counts as `&mut`.

**8. C5: the parts rule is wrong for `async` blocks and `Unpin`.** Kind 1 once built. rustc ran it.
- `impl<T: Future + Unpin> Loud for T`, then `(async { 1u8 }).run()`: rustc takes the `&self` method of another trait. Every part of the block is `Unpin`, the block never is (`coroutine_movability`, `Static`).
- **Rule:** an `async` block is never `Unpin`; the parts rule is for the other auto traits. "Every value of the block" must include temporaries and the awaited future itself.

**9. C5: in the body where a closure or `async` block is written, `Send` does not decide the method.** Kind 3. rustc ran it.
- `let f = move || { r.clone(); }; f.run()` with an `Rc` in `r`, and `impl<T: Fn() + Send> Loud for T`: rustc takes `Loud` and then reports an error. The captures are not known during the lookup, and an open condition counts as fitting. Returned from another function as `impl Fn()`, the same closure takes `Quiet`.
- So in its own body, a condition on captures or on values kept across `.await` can be taken as "holds", because the code compiles. That is certain and settles calls that the page leaves open. It does not hold for `Unpin` of `async`, or in other bodies.
- Step 5 of the page wants "not `Send`" for `spawn(move || rc.len())`. That program does not compile. The test needs the form with `impl Fn()`.

**10. C3: the text of the rule is weaker than the code.** Kind 1 for whoever builds from the page. rustc ran all programs. The code is right in each.
- "Where nothing is asked for every lifetime, lifetimes are not looked at, as in rustc" is false. `impl<'a> Wipe for fn(&'a u8)` is not taken for a value of type `for<'a> fn(&'a u8)`. The reverse and `dyn for<'a> Tr<'a>` behave the same.
- "Both sides have exactly one of their own, in as many places" also needs "and no other one". `for<'a> fn(&'a u8, &'static u8)` is no `for<'x> Fn(&'static u8, &'x u8)`.
- The header alone is not enough. The conditions of the impl have to hold for every lifetime too: `impl<'a> Fixed<'a> for Ge where &'a u8: Stat` with `impl Stat for &'static u8` does not fit `for<'x> Fixed<'x>`.

**11. "Rust refuses a program in which two fit" does not hold inside `std`.** Kind 2. Read. `std` uses specialization, for example `SpecExtend` and `SpecFromElem`. `among_impls` takes the first sure one by its place in the list, so inside `std` it can name the general impl where the special one runs.

**12. "If rustc's next solver is taken over, this comes with it" is not so.** Kind 4. Read. The solver calls `delegate.leak_check` (`delegate.rs:58`), and each user has to write that. rust-analyzer uses this solver and its version is empty, as the page itself says in section 3. Lifetimes in types and the graph check would still be our work.

## 3. Contradictions

| Here | There |
|---|---|
| Section 7: "never give an unknown a value from the only known impl while another one can be hidden" | `among_impls` in `solve.rs` asks only our own packages (finding 5) |
| Section 4, C2: "read completely" | design-package-records.md, section 2: macro calls by place and methods in impls inside of functions are "Missing" in the record. Impls of *traits* inside of functions are not listed there at all |
| Section 4, C5: "by value or as `&`" | design-closures.md, row 10: "a borrow, a change or a move" |
| Section 4, C5: an `async` block is `Send` if all values are | design-closures.md, C9: "`Send` and `Sync` stay open". Two boxes, one has to own it |
| Section 3, C4, row 2: bounds of the function come before impls | The cited dev guide page: only if at least one of them is not global |

## 4. Departures from rustc

| rustc | ploke | Chosen? | Gain | Cost | Verdict |
|---|---|---|---|---|---|
| Has read every package; no "who else?" in a body | Asks the orphan rule who else could have an impl (`places_unlisted`) | Chosen | "No" stays possible beside unread macros | Findings 2 to 5 | keep, and close the holes |
| Looks through every `#[fundamental]` type, first argument only (`visit_ty`) | `&`, `Box`, `Pin` by name | Chosen | Simple | None on stable: only `std` can mark types. `FieldRepresentingType` is not stable | keep |
| Stops at the first own type of the header | Takes all of them | Chosen | Simple | A few open answers | keep |
| Impls before global bounds (`winnow_candidates`) | All bounds first | Happened | None | Finding 1 | **change** |
| Placeholders and `leak_check` | Counts of lifetimes, "yes" or "open" | Chosen | Six bytes, no graph | "Open" where rustc says "no" (24 of 45 programmed calls) | keep |
| Two different bounds: ambiguous, the method is that of the trait | Same in the solver, lookup planned | Chosen | – | – | keep: the plan matches `collapse_candidates_to_trait_pick` and `TraitPick` |
| Parts of `async`: captures, and what is alive at an `.await` | Every value of the block | Chosen | No flow analysis | Open where a value is gone before | keep, with finding 8 |
| Captures unknown while the body is checked: condition counts as fitting | Open | Happened | None | Calls stay open | **change** (finding 9) |
| Most special impl wins (`std` only) | First sure one | Happened | Simple | Finding 11 | unclear: count `std` bodies in which two sure impls meet |
| Limit 128, then an error | Depth 48, 20,000 steps, then open | Chosen | Bounded time | None seen | keep |
| Reservation impl `impl<T> From<!> for T` is not used in bodies; rust-analyzer skips it | Not mentioned in the code | Happened | None | A "yes" too many for `X: From<!>` | unclear: a small test settles it |

## 5. Sources

- **In full:** the page; RFC 1023, RFC 2451; Reference: implementations, trait bounds, special types and traits, method calls, closure types; dev guide: all chapters of `traits/` and `solve/`, and `hir-typeck/method-lookup.md`; `rustc_next_trait_solver/src/coherence.rs`; `rustc_hir_analysis/src/coherence/{mod,orphan,unsafety,inherent_impls}.rs`; `rustc_trait_selection/src/traits/coherence.rs`; `leak_check.rs`.
- **Only these parts:** `select/mod.rs` (455–480, 1180–1560, 1615–2330); `select/candidate_assembly.rs` (1–960); `project.rs` (60–175, 560–1130); `solve/trait_goals.rs` (1380–1838, with gaps); `solve/assembly/mod.rs` (330–760, 960–1577); `structural_traits.rs` (1–330); `coherence/builtin.rs` (1–330); rust-analyzer `method_resolution.rs` (430–960), `probe.rs` (560–1560 and the cited lines).
- **Not read:** `inherent_impls_overlap.rs`, rust-analyzer `confirm.rs`, the rest of `rustc_next_trait_solver`.
- **Neighbour pages, only the parts named above:** design-closures.md, design-package-records.md, design-std.md, design-std-independent.md, 2026-12-31_narrow-fixes.md.
- **ploke, `resolve/impls`:** in full `impls.rs`, `solve.rs`, `known/packages.rs`, `in_code.rs`; in part `known.rs`, `make.rs`, `lives.rs`, `lower.rs`, `methods.rs`.
- The programs are in `/tmp/claude-1000/s/148249410440/scratchpad/reviews/traits/run/`: 1 `g1 h1 h2 m2`, 2 `pa`, 3 `p1 h4`, 4 `pd`, 5 `pf2`, 7 `g3 g3b`, 8 `g2 g2d`, 9 `g6 g6b g6c`, 10 `g5 g5b m3 c1 c4 c5`. Program `b` of the page's section 1 is `pb` and does what the page says; `pa` is `a` with the impl in a function instead of a macro.
