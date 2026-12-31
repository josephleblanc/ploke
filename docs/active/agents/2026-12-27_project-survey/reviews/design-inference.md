# Review of design-inference.md

rustc runs are with 1.101.0. What ploke does was **read** in `wren/m-all` (`926048849`: `types.rs`, `infer.rs`), not run.

## 1. In short
The idea is sound: *open* / *withheld*, and *consequence* / *choice*, are the right two distinctions, and I found no program in which a type that is **marked** withheld turns into a wrong certain answer through R1 to R14 as built.
The danger is beside the idea: choices that have no rule (joins, hints, `mut`, order of guards), marks that are not set, and a contradiction that the code swallows.
Before building further: findings 1 to 5. Before D5 is built: finding 6, or it closes few gaps. Before D9: finding 9.

## 2. Findings

**1. `if` and `match` whose expected type is open. Wrong type, can become a wrong "clear". rustc ran it; ploke read in the code.**
```rust
let o = Some(if c { &s } else { "lit" });   // s: String
Run::run(&o);                               // one impl for Option<&String>, one for Option<&str>
```
rustc: `Option<&str>`, and the impl for `&str` runs. ploke: the parameter of `Some` is open, `arms()` hands it to the first arm, which fills it with `&String`. The type is certain, no fault is counted (finding 2), and the other impl is reported. The same with `match`, `v.push(if ..)` and `let a; a = if ..`.
rustc drops an expected type that is still open before it reads the arms (`try_structurally_resolve_and_adjust_for_branches`, `expectation.rs`), and starts the join with a new variable. The dev guide gives the reason in `hir-typeck/coercions.md`; rust-analyzer does the same (`adjust_for_branches`). For `loop` with `break` rustc does **not** drop it: the same program with `loop` is an error.
*Rule, missing on the page:* for `if` and `match`, an open expected type is no expectation, and the joined type meets it afterwards. A withheld one stays a withheld expectation. `loop` and labelled blocks keep it.

**2. A failed conversion is not counted as a contradiction. R13 is not met, and it hides findings 1, 3 and 4. Read in the code.**
`coerce()`: if the conversion fails and the source is a reference, pointer, `Box` or the like, it calls `withhold_both`. That marks only what is *open*. Two known types that contradict each other stay certain. So "the number is 0 on the 13 packages" does not cover conversions, where most order effects show.
*Rule:* both heads known, all steps read, no way fits: that is R13. Count it first, before anything else is built; the number says how often findings 1, 3 and 4 occur.

**3. `mut` is not looked at in a conversion. Wrong type. rustc ran it; ploke read in the code.**
`let r = if c { &mut x } else { &y };` is `&u8` in rustc, and `r.got()` takes the impl for `&u8`. ploke keeps `&mut u8`: `convert` matches `(Reference(_), Reference(_))` and accepts `&T` to `&mut T`. rustc refuses that (`coerce_mutbls`) and then converts the first arm to the second.
*Rule for R3:* `&mut` to `&` and `*mut` to `*const` go, the other way never. A join depends on this "no".

**4. Order: guards. Wrong type. rustc ran it; ploke read in the code.**
```rust
match n { 0 => v.push("a"), k if { v.push(&s); k > 1 } => {}, _ => {} }   // rustc: Vec<&str>
```
rustc checks all patterns, then for each arm its guard and its body (`_match.rs`). ploke checks all guards before the first body, so `v` becomes `Vec<&String>`. Rare, but the page rests on "at the same places as rustc", and says nothing on `match`.
*Rule:* the order of the walk is part of the design. It needs a list for each kind of expression, with the function of rustc. I compared the others that I read and found no second difference.

**5. A hint is something that a choice looks at. No rule says so. Wrong type. rustc ran the hints; ploke read in the code.**
- *A cast through branches.* `(if c { 1 } else { 2 }) as u8`: rustc makes `i32` and casts, ploke hands the hint into the arms and gets `u8`. Same function as in finding 1: only *has this type* passes a branch.
- *A withheld cast hint.* `1 as other::Size`: rustc knew that it is `u8`, so the literal is `u8`. ploke has an open number, later a certain `i32`.
- *A hint that is "maybe".* `tried()` gives the same answer for "cannot be" and for "not known". `let x: other::List = vec_of(&s);` with `type List = Vec<&str>` not read: the hint is dropped, and `T = &String` is certain.
- *The text of R8:* "Arguments are read without expectation" would be wrong. `g([&s, &s])` for `fn g(_: [&str; 2])` compiles only because the hint converts each element; without it the array is `[&String; 2]`, a known type that contact does not mark. The code is right here: it passes a **withheld** expectation.

*Rule:* an expectation has three states, as a variable has: none, known, withheld. What is chosen under a withheld one is withheld, also if it looks complete.

**6. D5 loses what it knows when the target was open. Stays open, in the most common case. rustc ran it; the rest is an argument.**
```rust
let a = other::thing(); let mut v = Vec::new(); v.push(a); same(&a, &name);   // rustc: Vec<&String>
```
At `v.push(a)` the target is open and the source withheld. R1 then marks the target, D5 waits "until ploke knows both heads", and the head of the target is never said. So `v` stays unknown although `a` becomes known. The same for `Some(a)` and each generic call.
But an open target means that rustc did not know it either, and into an open type rustc converts nothing but `!` (`coerce_unsized` leaves at once if the target is a variable, and the other ways need a known target).
*Rule:* withheld to **open** is "equal, unless the source is `!`": it waits for the head of the source only. withheld to known, or known to withheld, waits as the page says. The state of the target *at its place* has to be stored in `Convert`, before R1 changes it.

**7. "Both heads are known" is not enough for a conversion. Wrong type if built as written. Argument, from `coercion.rs`.**
`&String` to `&withheld`: both heads are `&`. Done "like any other", the first deref step fits and the hole becomes `String`; rustc may have had `str`. The code is right today (`unsize` looks behind the pointer), but `Convert` "is looked at again when the head of `from` or `to` is filled" would also never wake for it.
*Rule:* known are both heads, the heads behind a pointer (also in `Box`, `Pin`), and each deref step up to the one taken.

**8. A mark is never taken back. Stays open. rustc ran the program; ploke read in the code.**
`let n = 1; bag.gap(n);` with `gap` found in the late round as `fn gap<T: Debug>(&self, _: T)`: rustc says `i32`. ploke's `n` stays withheld for ever, though the only cause is closed. So each gap that R9 closes leaves its marks, and "what the first four leave" (step 5) will gain less than hoped.
*Simpler and stronger form:* contact is an **edge** from a variable to a gap, not a state. "Withheld" means: a gap that is still open can be reached. Then R9 releases by itself, R6's "links it to a withheld one" and D10's links are the same question, over any number of links, and the first cause is not lost.
For a choice that was already refused because of the mark (a conversion, a method), the list of what waits is the place, as D5 and D9 plan.

**9. A late result can be `!`. Wrong or open. Argument.**
D9 makes the result equal to the unknown and passes arguments on. It does not say that a late `!` changes three more things: whether the end of the block is reached, the join in which the value stood, and variables that become `!` (D10). The same for any function that is not read: R7 and R11 speak of macros only. The code already sets "maybe reached" for each withheld value; the page should say so, and D9 should ask these again.

**10. Labelled blocks and macros. Wrong type. rustc ran it; ploke read in the code.**
`let v = 'a: { if c { brk!('a) } 5 };` with a macro that does `break 'a 7u8`: `u8` in rustc. If the macro is not expanded, ploke says `i32`: `has_macro` is looked at for `loop`, not for `BlockKind::Labeled`. R11 says "the value of a loop around it". *Rule:* of everything that a `break` can leave, and for `return` of a closure.

**11. R2 calls patterns "equal whatever they are". Wrong if someone builds by the text. rustc ran it.**
`match w { Some(y) => .. }` with `w: &Option<u8>` gives `y: &u8`. Whether a pattern looks through `&` depends on the head of `w` (`check_pat_inner`, `AdjustMode::Peel`), so it is a **choice**. The code does it right. But then a pattern on a withheld type is a gap as well, and R9 and D9 do not list it: `for`, `let (a, b) = w` and `Some(y)` stay unknown when `w` becomes known. Often, I think; not counted.

**12. R8's condition is too weak, D9's is right.** `Own<u8>` has an inherent `run`, `Own<u16>` one by a trait: rustc ran both. The *head* `Own` is known, and the method is not. D9 says it: "each part of the type that the search looks at". Take that for R8. The code asks the solver, which doubts, so nothing is wrong today.

**13. R4 is a consequence only if the subject is known. Argument; the code is careful.**
"Exactly one impl fits" does not count what implements a trait without an impl: `dyn Tr`, closures, function types, `impl Tr` given by a function that is not read, and bounds of an associated type (`S::Out: Give<u16>`). For a withheld subject each of these can be the answer. The code doubts then. *Rule:* one impl fits, **and** the head of the subject is known, or the goal is about an argument of the trait only.

**14. Floats: R6 forgets `f32`. Stays open. rustc ran it; ploke read in the code.**
`fn foo<T: Into<f32>>(_: T)`, `foo(1.0)`: `f32`. Row 14 of the page has it, R6 and `close()` do not. ploke takes `f64`, the goal fails, and R13 withholds the whole body. rust-analyzer has the same gap as a FIXME.

**15. R5 lacks an exception. Wrong type or a fault, rare. rustc ran it.**
`fn f() where Vec<u8>: Into<Color>`: `let x = v.into();` can still be an `Rc<[u8]>`. A bound without parameters of the function does not go before impls (`solve/candidate-preference.md`). In `impls/solve.rs` every bound goes first.

**16. D7: "`*a`" does not belong in the list. Contradiction, small.** `let b = *a;` with an open `a` is E0282 (rustc ran it); `-a`, `a + 1` and `z[k]` with an open `k` compile. Row 11 says it right. If `*a` waits, a fault of ploke is hidden, which row 10 calls "the most useful" signal.

**17. `let x = w;` makes both one unknown. Wrong type of an expression that never gives a value; small. Read in the code.** If `w` is `!`, `x` is another type. R3 says it, the code for `let` does not do it.

**What I tried to break and could not**
- *"It must not know more than rustc."* Too strict, and against "at any time". Final types are true. If a choice is repeated with **more true facts**, it gives the same: a conversion between equal types does nothing, a method that rustc found with less knowledge has to hold in the end. So D5 may treat a wrongly withheld type like any other. Only *defaults* (R6, R7) and *hints* depend on not knowing, and these need the place.
- Withheld as "not a type of its own": right. The solver gets no number for it and chooses nothing because of it.
- A goal that holds a withheld part marks its other unknowns, so chains of goals are covered for R6.

## 3. Contradictions
| One place | Other place |
|---|---|
| Section 3: consequences "at any time" | Section 3: "must not know *more* than rustc either" |
| R2: patterns are equal "whatever they are" | `types.rs`: a pattern on a withheld type gives a gap |
| Row 11: `*x` needs the head | D7: `*a` waits, "it does not matter which side is open" |
| R8: the *head* of each step | D9: "each part of the type that the search looks at" |
| Row 14: `f32` if a goal says so | R6 and `close()`: always `f64` |
| R13: a contradiction withholds the body | `coerce()`: not for references, pointers, `Box` |
| R8: arguments "without expectation" | `args()`: a withheld expectation (right) |
| Section 7: the pass is replaced, unknowns are built | `design-types-in-code`, "Where it stands": "has no unknowns yet" |

## 4. Departures from rustc
| rustc | ploke | Chosen? Why | Gain | Cost | Verdict |
|---|---|---|---|---|---|
| Each type is known or open | A third state, *withheld* | Chosen: not all is read | Never a guess | Finding 8 | **keep**, as an edge to a gap |
| No late round (`probe.rs`: E0282) | R9 | Chosen: signatures come late | Closes gaps | Patterns, `!`, marks | **keep**, widen (8, 9, 11) |
| Error type for a failure | Whole body withheld (R13) | Chosen: the code compiles | Faults are seen | One fault hides a body | **keep**, and count conversions |
| Open expectation dropped for arms (`expectation.rs`) | Kept | Happened | None | Wrong impl | **change** (1) |
| Cast hint not passed to arms (same) | Passed | Happened | None | Wrong number type | **change** (5) |
| `coerce_mutbls` | `mut` ignored | Happened | None | `&mut` for `&` | **change** (3) |
| Guard and body arm by arm (`_match.rs`) | All guards first | Happened | None | Wrong type, rare | **change** (4) |
| `calculate_fallback_to_f32` (`fallback.rs`) | `f64` | Happened; the page knows it | None | Body lost | **change** (14) |
| Global bounds do not go first | Every bound first | Happened | Shorter | Rare fault | **change** (15) |
| `Index<?>` with only the head of `x` known (`place_op.rs`) | `x` known to its last part | Happened; D7 mends it | None | Gaps | **change**, as D7 |
| Steps written down (`apply_adjustments`) | Not recorded | Planned | None | `Deref` that runs is unseen | **change** before anything says "clear" |
| Two open types wait as `Coerce`, then are equal | Equal at once | Chosen | Simpler | None found | **keep** |
| All numbers set, then goals (`fallback.rs`) | One by one, goals between | Happened | None | None found; a goal could link two | **unclear**: count bodies where the order matters |
| Goals tried if any part is open (`deeply_resolve_.._with_obligations`) | In `known()` only if the head is | Happened | Fewer questions | None found | **keep** |
| One solver state for a body | Numbered question, new `Solver` for each | Chosen; rustc's new solver is asked so too | Border | Time | **keep**; measure, limit is in section 4 |
| Impls of the crates that a crate sees | Impls of the build | Chosen | One list | More "maybe", never wrong | **unclear**: count goals with two impls, one not visible |
| Types with lifetimes | Without | Chosen | Fewer types | "Maybe" where only a lifetime differs | **keep** |
| Closures last, by goals (`closure.rs`) | Withheld (R10) | Planned | – | 12,319 calls | see the review of closures |

## 5. Sources
- *Ours:* `design-inference.md`, `design-types-in-code.md`, `types.rs`, `infer.rs`, `impls/ask.rs` in full. `impls/solve.rs`, `impls/methods.rs` only parts. The numbers of sections 4 and 5 of the page were not checked.
- *Dev guide:* `hir-typeck/` (coercions, method-lookup, summary), `traits/resolution.md`, `solve/` the-solver, caching, opaque-types, invariants, trait-solving in full. `type-inference.md`, `candidate-preference.md`, `significant-changes.md` all but some lines. Not read: `solve/` canonicalization, coinduction, proof-trees, sharing-crates.
- *Reference:* type coercions, never type, divergence, method calls in full. Literals: integers only. Arrays: from repeat expressions on.
- *Edition guide on `!`:* could not get it, the folder is empty in the local copy.
- *`rustc_hir_typeck`:* `expectation.rs` in full. Only parts of `coercion.rs` (most), `_match.rs`, `fallback.rs`, `op.rs`, `place_op.rs` (most), `expr.rs`, `fn_ctxt/checks.rs`, `fn_ctxt/_impl.rs`, `method/probe.rs`, `lib.rs`, `pat.rs`, `writeback.rs`. Not read: `method/confirm.rs`, `closure.rs`, `cast.rs`, `callee.rs`, `upvar.rs`, `gather_locals.rs`.
- *`rustc_infer/src/infer/mod.rs`:* lines 790 to 900. *`solve/fulfill.rs`:* lines 200 to 420.
- *rust-analyzer:* `fallback.rs` in full, `expr.rs` for `if`, `adjust_for_branches`. The rest was not read.
- The local source is newer (1.103) than the rustc that ran the programs. Programs: `/tmp/claude-1000/s/148249410440/scratchpad/reviews/work-inference/t/`.
