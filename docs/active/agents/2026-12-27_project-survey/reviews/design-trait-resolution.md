# Review: design-trait-resolution.md (does this type have this trait; the interface for method calls)

The page is of commit 7398cf36a, the code of branch `wren/m-all` at 0385e37db. "rustc ran it" means rustc 1.101.0 ran the program. What ploke does was only read: no build and no test of ploke was run. Impls of other packages, lifetimes, two bounds and `Send` are in the review of design-traits-across-packages.md.

## 1. In short

The design is sound: candidates by outermost layer, unification, conditions as further questions, three answers, and a doubtful candidate that ends the lookup. Its order of the method lookup is that of `method/probe.rs`.
Two things have to change before more is built on it. A derive or attribute that is not expanded has to count for every item in the header, not only for the type (finding 1). "Bounds before impls" needs its exception (finding 2).
The page also mixes the plan with what is built, and in three places the plan is no longer true (section 3).

## 2. Findings, worst first

**1. An unread derive or attribute counts only on the type that gets the trait.** Kind 1. rustc ran the programs with the impl written out; ploke's side read.
```rust
#[derive(IntoPrimitive)] enum Number { .. }      // unread; writes: impl From<Number> for u8
trait Loud<T> { fn run(self, _: T); }   impl<T, U: From<T>> Loud<T> for Option<U> { .. }     // deletes
trait Quiet<T> { fn run(&self, _: T) {} }   impl<T, U> Quiet<T> for Option<U> {}
None::<u8>.run(Number);                          // rustc: Loud::run
```
- `places_unlisted` (`impls.rs`) ends with `macros_on(id)` for the type itself. For `u8: From<Number>` the type is `u8`, so nothing is asked, and the answer is "no". ploke takes `Quiet::run`.
- Same with an attribute on a trait: `#[auto_impl(&)] trait Glow` writes `impl<T: Glow> Glow for &T`. `&Lamp: Glow` is "no", and `(&Lamp).run()` goes to another trait (program `h4`). Same for the trait of a `dyn`.
- The page assumes "an attribute or derive that is not expanded is about its item only". Both programs keep to that assumption, and the answer is still wrong. So the code does less than the page assumes.
- The wide form (a derive can write *any* impl) is known: R28 in 2026-12-30_protection-gaps.md and `KNOWN_HOLES` in `xtask/src/reach/programs.rs`. This half is cheaper, as it opens only questions that name the item.
- **Rule:** each own item in the header (type, argument, trait, trait of a `dyn`, also behind `&`, `Box`, `Pin`) opens the question if it has an unread derive or attribute.

**2. "Bounds before impls" is wrong for a bound without parameters.** Kind 1. rustc ran it; ploke's side read.
- `fn f(l: &Lamp) where Lamp: Shape { l.make().run() }`: rustc uses the impl, so `Lamp`'s `Out` is known. ploke keeps `<Lamp as Shape>::Out` as a type of its own and takes the wrong `run`. The program and the exact rule are in finding 1 of the other review.

**3. The page's meaning of "fails" is too weak.** Kind 1 for whoever builds from it. Argument.
- "Conditions": "fails" means "the trait is in the workspace, and no impl fits". Unread macros, impls inside of functions, and the package of an argument are not mentioned. The rule that holds is C2 of the other page: no known impl fits *and* every package that may have one is read completely. The code follows C2, not this sentence.

**4. The type of a function's name is not a `fn` pointer.** No fault today: the code has a gap "function as a value" there. Kind 1 if box D14 uses `Ty::Function` for it. rustc ran it.
```rust
fn helper() {}
trait A { fn go(&self); } impl<F: Fn()> A for F { .. }     trait B { fn go(self); } impl B for fn() { .. }
helper.go();                 // A
let p: fn() = helper; p.go() // B
```
- The page lists `fn(1)` as an outermost layer and has none for a function item. design-closures.md (C1) gives each function a type of its own, which is right. This page should have that layer too: never equal to `fn(..)`, with `Fn*`, `Copy`, `Clone` and the auto traits by rule, and only blanket impls.

**5. What was measured does not cover what the page is used for.** Kind 4. Argument from the page's own text.
- "0 wrong" is for types without parameters, made up from names, in one package. Findings 1 and 2 and all of box C2 are outside of that. The page says part of this. The table should name what it did not ask: functions with `where`, unread derives on arguments, traits with attributes, types of other packages.
- Cheapest check for finding 1: take a derive that ploke *can* expand, mark it as unread, and ask the same questions. Every "no" that was "yes" before is a hole.

**6. `*mut T` to `*const T` is missing in the lookup.** Kind 3. rustc ran it (`g7`); ploke's side read.
- After `&mut`, rustc tries `*const T` for a `*mut T` (`pick_const_ptr_method`). The page's list of steps does not have it. It is the last try of its step, so leaving it out finds no wrong method; it only finds none.

**Checked and sound, one line each**
- Order by value, `&`, `&mut`; inherent before traits; private methods do not count; the type of `self` is compared: as in `probe.rs`.
- Stable methods before unstable ones, and `into_iter` of arrays and boxed slices by edition: in the code, not on the page.
- "The code compiles, so no unread trait gives the same place a second method" (`at_place`): holds. The one exception, a subtrait that hides its supertrait, needs the feature `supertrait_item_shadowing`. Without it rustc reports E0034 (`g8`).
- I1 (`x[i]`): matches `try_index_step` and `check_expr_index`. A fresh unknown is asked for, the first step with an impl wins, and the conversion comes after.
- Circles: "yes" for auto traits, "no" otherwise: as in rustc's present solver.

## 3. Contradictions

| Here | There |
|---|---|
| "Specialization": both impls are given, the narrower first, and the answer is marked | `among_impls` in `solve.rs` gives one, the first sure one by its place. design-std-independent.md says "all that fit count". Three different rules |
| "Conditions": "fails" if the trait is in the workspace and no impl fits | design-traits-across-packages.md, C2: only if every package that may have one is read completely |
| "Assumed": a derive or attribute is about its item | `places_unlisted`: only if that item is the type itself |
| "Other packages": a type of another package is compared by name until then | Built since: numbers with the package (`StdId`), and `can_name` |
| "Design": the stored row `impl_head`, and step 3 with its test | "State": no impl is stored and none is proposed. If that is decided, step 3 should be struck |

## 4. Departures from rustc

| rustc | ploke | Chosen? | Gain | Cost | Verdict |
|---|---|---|---|---|---|
| Two answers and "ambiguous" | Yes, no, or open with its cause | Chosen | Unread code cannot become "clear" | 9% of trait questions and 22% of method questions open in the measurement | keep |
| Every macro is expanded | Unread derives and attributes count for the type only | Happened; the wide form was put off | Fewer open answers | Finding 1 | **change** |
| Global bounds after impls (`winnow_candidates`) | All bounds first | Happened | None | Finding 2 | **change** |
| An open condition counts as fitting, the lookup goes on (`consider_probe`) | A candidate that is open for a gap ends the search; one that waits for an unknown counts as fitting | Chosen | No guess from missing code | Calls stay open | keep |
| Two traits fit at one place: E0034 | Same; an unread second one is ruled out, as the code compiles | Chosen | Settles calls | None on stable | keep; look again if `supertrait_item_shadowing` becomes stable |
| `*const T` step for `*mut T` | Not there | Happened | None | A few calls open | **change**, small |
| Step for `Pin<&mut T>`, `Receiver` chain | Not there | Happened | – | None: both need features that are not stable | keep |
| Function item, closure and `async` block are types of their own | Gaps today | Chosen order of work | – | Calls stay open | keep, as design-closures.md plans |
| Table of impls for each crate, joined (`trait_impls_of`) | `Impls` for each target; the library's part is made again for each | Happened | Simple | 260 to 469 ms for packages with many targets | **change** as the page says: share the library's part |
| Most special impl | First sure one | Happened | Simple | Wrong impl possible in bodies of `std` | unclear: count them |
| Answers kept with their dependencies, for incremental builds | Kept for one run, never stored | Chosen | No stale answers | Asked again in each run | keep |

## 5. Sources

- **In full:** the page; Reference: implementations, trait bounds, special types and traits, method calls, closure types; dev guide: all chapters of `traits/` and `solve/`, and `hir-typeck/method-lookup.md`; RFC 1023, RFC 2451.
- **Only these parts:** `method/probe.rs` (250–2600); `method/confirm.rs` (60–760); `place_op.rs` (95–250); `check_expr_index` in `expr.rs` (its first 62 lines); `select/mod.rs`, `candidate_assembly.rs` and `project.rs` as listed in the other review; rust-analyzer `method_resolution.rs` (430–960) and `method_resolution/probe.rs` (560–1560, 1765–1785, 1870–1900).
- **Not read:** rust-analyzer `method_resolution/confirm.rs`.
- **Neighbour pages, only the parts named above:** design-closures.md, design-std-independent.md, 2026-12-30_protection-gaps.md.
- **ploke, `resolve/impls`:** in full `impls.rs`, `solve.rs`, `in_code.rs`; in part `methods.rs`, `known.rs`, `lower.rs`. In `type_resolution_v2/bodies/types.rs` only the places about functions. `operation.rs` was not read, so only the *rule* I1 was checked, not its code.
- The programs are in `/tmp/claude-1000/s/148249410440/scratchpad/reviews/traits/run/`: 1 `m1 h4`, 2 `g1 h1 h2 m2`, 4 `g4`, 6 `g7`, shadowing `g8`.
