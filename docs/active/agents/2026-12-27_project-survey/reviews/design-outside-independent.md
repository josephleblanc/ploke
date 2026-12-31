# Review: design-outside-independent.md (code inside of outside packages)

2026-12-31. Nothing of this page is built, so there was no code of ploke to check. "rustc ran it" means rustc 1.101.0 compiled and ran the program. The programs are in `/tmp/claude-1000/s/148249410440/scratchpad/reviews/work-std/` (`pairs.rs`, `pairs2.rs`, `steps.rs`, `hand.rs`). How ploke would answer is my reading of the page.

## 1. In short

The base is right: keep steps and not bodies, keep parameters open, join in memory, file named by a hash of its inputs, made by the parent.
**The form of an answer is not right.** A set of pairs (own parameter, item of a trait) misses code of ours in five ordinary cases. The page and `design-outside-compared.md` call it an upper bound. It is not one.
`design-parameters-by-caller.md` has repaired a part of this. Two of the five cases are still missed there.
Before building: fix the form of a question (finding 1), the rule for pointers (2), and code that the compiler makes (3). All three change the file format.

## 2. Findings, worst first

**1. The pair (own parameter, item) loses whose code runs.** Kind 1. rustc ran all five; each prints from code of ours.

| Program | What the page keeps | What is lost |
|---|---|---|
| a. `vec![Mine(1), Mine(2)].into_iter().max()` runs `Mine::cmp` | `(Self, Ord::cmp)`, because "an item asked of `T::Item` belongs to `T`" | At the call `Self` is `IntoIter<Mine>`, which has no `cmp`. The question was about `Item` |
| b. `Count(1).collect::<Vec<_>>()` runs our `next` | `(B, from_iter)` with `B = Vec<_>` | That `from_iter` got our iterator as its own type argument |
| c. `fn send<S: Put, T: Show>(s: &mut S, t: &T) { s.put::<T>(t) }` runs `Mine::show` in the impl of `Put` | `(S, put)` | That `put` got `T`. Every `Serializer` of `serde` has this form |
| d. `fn show_all<T>(v: Vec<T>) where Vec<T>: Show { v.show() }` runs our `impl Show for Vec<Other>` | `(T, show)` at best | `Other` has no `show`. The impl is for `Vec<Other>` |
| e. `It(0).max()`, where `It` is ours, has no type argument, and `type Item = Hidden` | `(Self, cmp)` | `Hidden` stands nowhere in the type `It` |

- `design-parameters-by-caller.md` adds a set of the types in the arguments. That finds b and c. For a it asks "each type that `T` brings along", which finds `Mine` in `IntoIter<Mine>`. **It does not find d and e:** in d the subject of the question is not a parameter, in e the type is not brought along but comes from an impl.
- **Rule:** a question is what rustc keeps: the item, and all its arguments, written in the own parameters. The subject is a type (`Vec<T>`, `<T as Iterator>::Item`), not a parameter. At the call the arguments are put in, projections are worked out, and then the impl is looked up. A projection that cannot be worked out is a gap.
- **Then it does not end by itself.** A function that calls itself with `Pair<T>` makes new questions for ever. Where a type grows past a limit, only that argument may be widened: to the set of `design-parameters-by-caller.md`, or to "every impl of this item". Dropping it is never allowed.

**2. Point 5 of the check misses a pointer that comes out of an asked item.** Kind 1. rustc ran it.
```rust
mod ext { pub trait Plug { fn get() -> fn(); }
          pub fn run<T: Plug>() { let f = T::get(); f() } }     // no argument, no static
struct P; impl ext::Plug for P { fn get() -> fn() { door } }
fn main() { ext::run::<P>() }                                   // runs door
```
- The page: if nothing below touches a static, "`Through` runs only what is in the arguments of this call". Here the call has no arguments. So nothing runs.
- The sentence before it names the type parameters as a way in, but the rule then forgets them. The same with `fn boxed(&self) -> Box<dyn Fn()>`, which also ran.
- **Rule:** a pointer can come from the arguments, from a static, or **from the result of anything that is asked** (methods, consts, `Deref`, `next`). If a function below asks an item whose result can hold code, the set is the one for the whole program, or what the bodies of the answering impls make.

**3. Code that the compiler makes has no record.** Kind 1 if a missing record is read as "no steps", kind 3 if it is a gap. rustc ran the case; the page is read.
- `Vec<(D, u8)>::clone` runs `D::clone`. Between them is `Clone` of a tuple. No source has this impl. The page says "the trait solver finds the impl, which is a function with a record". Here it finds none.
- rustc has a closed list of these: `InstanceKind` and the shims that `collector.rs` walks. Those that run our code: `Clone` of tuples, arrays and closures; drop glue; `Fn*` of functions and pointers; `FnOnce` of an `FnMut` closure; `dyn Trait: Trait`; `poll` of an `async` block; `next` of generators.
- **Rule:** the same closed list in the check, each with its steps ("`Clone` of a tuple asks `Clone` of each part"). An impl with neither a record nor a line in the list is a gap.

**4. Three ways to name a function are no step.** Kind 1. rustc ran the first and the last.
- `global_asm!(.. ".quad {f}" .., f = sym handler)` in `.init_array` runs `handler` before `main`. No call, no `as fn()`, no `link_section`. The list of starts (point 7) has only statics with `link_section`. The Reference shows this pattern (`items/external-blocks.md`, decentralized registration).
- `asm!` with `sym f` in a body: the page keeps `Assembly(Hash)`. A person reviews the text, but `f` is code of the program that may change later without a new hash.
- `const F: fn() = door;` in an impl, called as `(T::F)()`. The page has the ask for a const (`ext_const_that_is_code`), but no step says what a const *item* holds.
- **Rule:** a `sym` operand is a `Makes`. A `global_asm!` with one is a start of the program. A const or static item has a record like a function. rustc does the same: `mentioned_items.rs` takes `sym` operands, `collect_const_value` in `collector.rs` walks the memory of consts.

**5. A line in `reviewed.txt` must take away one door and nothing else.** Kind 1 if done otherwise. rustc ran it.
- `File::open(Name)` is the example of the page for a harmless function. With our `impl AsRef<Path> for Name` it runs our `as_ref`.
- The page does not say what a line removes. If a reviewed function counts as clear, `as_ref` is lost.
- **Rule:** a line names the function *and* the door that it excuses. Questions, drops, pointers and all other doors of the function stay. The hash has to cover every function on the way to that door, not only the text of the top one: `File::open` calls `OpenOptions`, and the mode is decided below.

**6. "A generic function can do with a `T` only what its bounds allow" is false for `std`.** Argument; I looked for a case that costs something and found none.
- This is the strongest reason for the choice, and the page itself takes it back in section 6. The fallback by signature leans on it.
- `std` has impls that ask for more than the bound (`default fn`). I went through the special traits in 58 files, for the most part by their names. Those I saw are markers or have no method that we can write. So it holds today, as far as I looked. Nothing checks it for the next release.
- `core::any::try_as_dyn` (unstable) does it in the middle of a body. Nothing in `std` 1.101 calls it.
- **Rule:** a test over the source of `std`: every trait named by a special impl and by no bound is on a list, "has no method that code outside can write". A new one is an error.

**7. A static is judged by its type, and an address can be stored as a number.** Kind 1, rare. Argument.
- "A static that can hold code" is one with `dyn`, a function pointer or a raw pointer in its type. An `AtomicUsize` holds the address of a function in several packages that choose code for the processor at run time.
- Point 4 covers the pointer that is turned into a number. Point 5 then ignores the static in which it lies.
- **Rule:** a call through a pointer that a body makes from a number or by `transmute` always takes the set of the whole program.

## 3. Contradictions

- **"Upper bound".** `design-outside-compared.md`, row "Questions that grow": arguments are "left out of the pair on purpose. That is an upper bound". `design-parameters-by-caller.md`, section "The rule": "Without the set a door is missed". The second is right. The first is still the text that a builder reads.
- **Form of a question.** `design-std-bodies.md`, "What is stored", kind 2: `<Vec<T> as SpecExtend<T, I>>::spec_extend`, the whole question. Here: a pair. `design-parameters-by-caller.md`: a triple. Three forms for one file format.
- **A pointer that is an own parameter.** This page: the set of its signature. `design-std-bodies.md`: a question to the caller. The comparison took the second; this page does not say so.
- **`design-from-theory.md`, 1.3 (Generics)** calls holes "the same exactness for direct type arguments". True for whole arguments, not for pairs.
- **Inside the page:** section 3 "a generic function can do with a `T` only what its bounds allow" against section 6 "does not hold there".

## 4. Departures from rustc

| What rustc does | What the page does | Chosen? | Gain | Cost | Verdict |
|---|---|---|---|---|---|
| Keeps for each body what it names: `MentionedItem::{Fn, Drop, UnsizeCast, Closure}` with whole types (`rustc_mir_transform/src/mentioned_items.rs`) | `Step`, much the same list | Happened. The page names the inliner and `UsageSummary` and not this, its nearest relative | rustc keeps this list in step with its collector, so it can be used to check ours | None | **Keep** the steps, and compare the two lists |
| A callee is `(DefId, GenericArgs)` | A pair without arguments | Chosen, for an end without a limit | No limit needed | Finding 1 | **Change** |
| One copy for each list of types (`collector.rs`) | One answer for each function | Chosen | 2,937 answers in place of 8,381 copies for `ploke` | Two uses of one parameter are mixed | **Keep** |
| Types that grow are an error (`check_recursion_limit`); the inliner gives up at limit / 8 | "Cannot happen" | Chosen | - | True only while questions are too small | **Change**: a limit that widens |
| Making a `dyn` uses all its methods at that place | One set for each `dyn`; `Through` runs it | Chosen | Says *who* runs it | One bad impl spoils all users of this `dyn` | **Keep** |
| A named function counts as used | Only `Through` runs it | Chosen | More exact | Every source of pointers has to be known (findings 2, 4, 7) | **Unclear**: count how many functions stay clear if naming counts as running, as in rustc. If few are lost, that is safer and simpler |
| Shims for made code (`InstanceKind`) | Not mentioned | Happened | - | Finding 3 | **Change** |
| Picks the most special impl (`specialization_graph::assoc_def`) | All forms count | Chosen | Simple, upper bound for code | A few questions too many | **Keep** |
| Skips code that another crate has compiled (`should_codegen_locally`) | Reads it | Chosen | It is the point of the page | Reading time | **Keep** |
| Loads other crates by the hash that was written down (`Svh`) | File named by the hash of its inputs | Chosen | An old file cannot be used | - | **Keep** |

Capslock and Cackle: Capslock gives whole packages of Go's library a capability by hand, then corrects single functions, and `CAPABILITY_SAFE` *ends* the analysis. That is the mistake of finding 5. Cackle judges by prefixes such as `std::fs` in the linked code, and puts generic code to the crate that filled in the type. Both say that they can be got around. The page asks more of itself, and rightly.

## 5. Sources

- **In full:** the page; `design-outside-compared.md`; `design-parameters-by-caller.md`; `design-package-records.md`; `design-std-independent.md`; rustc `mentioned_items.rs`, `inline/cycle.rs`; dev guide `backend/monomorph.md`, `traits/specialization.md`, `mir/optimizations.md`; Reference `items/external-blocks.md`, `linkage.md`, `inline-assembly.md`; unstable book `try-as-dyn`; Capslock `README.md`, `docs/caveats.md`; Cackle `HOW_IT_WORKS.md`, `FAQ.md`, `SECURITY.md`, `README.md`.
- **Only these parts:** `collector.rs` (lines 1-215, 380-640, 660-1330); `rmeta/encoder.rs` (`encode_source_map`, `should_encode_mir`, `encode_mir`); `deduce_param_attrs.rs` (only a search for `UsageSummary`); `Instance::try_resolve`; `design-from-theory.md` (parts of 1.3, 1.4 and 2.2 to 2.5); the program list of the page (headings and comments, not each program); Capslock `docs/capabilities.md` and `interesting.cm` (first parts); Cackle `CONFIG.md` (first 140 lines), `built_in.rs`.
- **Could not get it:** `resolve_associated_item`. The local copy has no `rustc_ty_utils`.
- **Not opened:** rust-analyzer `base-db` and `hir-ty/src/mir/lower.rs`, which the page cites. I say nothing about these two claims.
