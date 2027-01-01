# Design: types inside a body

2026-12-30, last changed 2027-01-01. Built: the table of types, waiting questions, and most rules; section 7 has the state of each. It continues [design-types-in-code](design-types-in-code.md), whose rule of three kinds of types stays.
Signatures (`calls`, `std`), method lookup and the trait solver (`solver-judge`) belong to others; section 4 says where the border is.

**In short**
- The present pass goes over the tree once, and a hole is never filled afterwards. It does not carry inference. The part that types expressions has to be rebuilt; names, places and the comparison stay.
- rustc's rules fall into two kinds. **Consequences** must be true because the code compiles, so ploke may draw them at any time. **Choices** depend on what rustc knew *at that place*, so
  ploke may only repeat them where it knows as much. Section 3 is that distinction, applied.
- Types become small `Copy` keys into a table. The 2.4 million expressions of ploke have only 62,025 different types and parts of types.
- Most of the rules need the same few parts. Section 8 names these parts and says which rule, box and finding of the review each one serves. They are built before the rules that need them.
- By itself this brings ploke from 25.9% of method calls with a complete answer to **at most 32.9%**. The larger part waits for signatures of other packages (about 40%).

## 1. What rustc does

rustc 1.101.0 (`4fe83d837`, the release that `--types` was recorded with), all in `compiler/rustc_hir_typeck/src/` unless said otherwise. One run for each function, closures included (`lib.rs:108`).

| | What happens | Where |
|---|---|---|
| 1 | **One table of variables**: any type, integer, float. The last two fit only numbers | `rustc_infer/src/infer/mod.rs:905`, `948`, `954` |
| 2 | **Start.** The result type is the target of all `return`s and of the end. Each name in a pattern has a variable if no type is written | `check.rs:28`, `49`; `gather_locals.rs:107` |
| 3 | **Expected types go down, found types come up.** Four kinds: nothing; *has this type*; *is cast to it*; *is behind a `&` that becomes a `&[T]` or `&dyn`*. Only the second is a condition, the others are hints | `expectation.rs`; `expr.rs:226` |
| 4 | **Equal** (*unify*): both sides become one. For patterns, type arguments and results of operators on numbers | `demand.rs:200` |
| 5 | **Convert** (*coerce*): `let` with a type, arguments, fields, `return`, assignment. In this order: `!` to anything; from an open type only *equal*; unsize; to a pointer; to a reference by deref steps; function or closure to `fn`; else *equal* | `coercion.rs:242`, `373`, `566`, `422` |
| 6 | **Several into one** (`if`, `match`, arrays, `break`): each new one is converted to what is there so far. If that fails, those before are converted to the new one | `CoerceMany`, `coercion.rs:1703`, `1380` |
| 7 | **Open goals** (`?T: Into<u8>`) wait in a list. It is tried again each time a type must be known, and before closures are read. A goal is looked at again only if one of its variables has changed | `fn_ctxt/_impl.rs:757`, `116`; `rustc_trait_selection/src/traits/fulfill.rs:339` |
| 8 | **Arguments.** The expected result gives hints for the inputs and is then forgotten. All arguments but closures from left to right, the goals once more, then the closures | `fn_ctxt/checks.rs:192` |
| 9 | **A closure** takes its parameters from the open goals about its place (`?F: Fn(A) -> B`), from `dyn Fn`, `impl Fn` or `fn`. If there are none, they are variables | `closure.rs:48`, `290`, `335` |
| 10 | **`x.name()`** needs the head of the type of `x`, after one more try of the goals. If it is open, rustc stops with E0282. One exception: a variable that comes from `!` becomes `!` | `method/probe.rs:477`, `753`; `method/confirm.rs:112` |
| 11 | The same holds for `x.field`, `x[i]`, `*x`, and the call of a value | `structurally_resolve_type`, `fn_ctxt/_impl.rs:1596` |
| 12 | **Operators** are method calls. If both sides are numbers, or variables for numbers, the types are made equal at once, without an impl | `op.rs:88`, `155` |
| 13 | **What does not go on** is noted beside the types. A block without a last value is `!` if its end is not reached, else `()` | `expr.rs:255`, `fn_ctxt/checks.rs:1322` |
| 14 | **At the end**, in this order: goals once more; integers to `i32`, floats to `f64` (`f32` if a goal says `f32: From<?>`), variables from `!` to `!`; goals again; casts; what closures capture, which decides `Fn`, `FnMut` or `FnOnce` | `lib.rs:221` to `262`; `fallback.rs`; `upvar.rs:243` |
| 15 | **Writing back:** each variable is replaced by its type. If one is left, the code does not compile | `writeback.rs:41`, `834` |

Row 14 is new: up to Rust 1.99 a variable from `!` became `()` in editions before 2024. From 1.100 it is `!` in all.

**Row 10 is the most useful one for us:** in code that compiles, the head of the type of `x` is always known at `x.name()`. If ploke has an open type there that nothing withholds, ploke has a fault.

**rust-analyzer** (`crates/hir-ty/src/infer*`):
- It has the same steps, partly the same text (`fallback.rs`), and uses rustc's new trait solver. The reason: an editor should agree with the compiler.
- What it does not know becomes the error type, which fits everything and ends all questions about it. The reason: code in an editor is broken most of the time, and one fault should not hide the rest.
- Its types are keys into a shared table that is cleaned up now and then, because it runs for hours.

## 2. What is there

| Part | Verdict |
|---|---|
| `Code`, places, `Meant` (names, written types, traits in scope, before any type) | **Stays.** It is what rustc has before row 1 |
| `CodeTypes` with `Answer` and `TypeGap`; `compare-rustc --types` and `--bodies` | **Stays** as the result. What the compiler does with a value (*steps*) is added |
| `Expected` | **Stays**, with one kind more (cast), and the hint for unsized values made separate |
| Patterns, `through` for `&`, `Ends`, loops | **Stay as rules**, and move onto variables |
| `Typing`: `exprs: Vec<Option<Ty>>`, `hole()`, `joined()`, `same_number()` | **Rebuilt.** A hole has a number and a cause but no value that it could get later. `joined` stops at the first hole |
| `args()`: from left to right, inputs of methods not used, closures with an expected type `Open` | **Rebuilt** (rows 8 and 9) |
| Results given as `expected.clone()` where a type is expected | **Rebuilt.** The type before the conversion is lost, and with it every step |
| `Solver` in `impls/solve.rs`: variables, undo, goals with doubts, answers kept with numbered variables | **Stays for now, behind a border.** Each call makes a new `Solver` today, so nothing that it learns comes back |
| A gap for `x.name()` on an unknown type, instead of every candidate | **Stays.** The late round (R9) fills it in |

So: the present form does not carry it. About 1,000 of the 1,420 lines of `bodies/types.rs` are replaced.

## 3. What is certain, and when

A variable is **open** (rustc does not know it yet either) or **withheld** (rustc may know it, ploke does not), with the cause. *Withheld* means that something that can have decided it is still open (section 7), and holds for every variable that is made equal to it.
It is **not a type of its own**: in rustc's new solver the error type counts as `Copy` and `Sized` (`rustc_next_trait_solver/src/solve/assembly/structural_traits.rs:144`, `203`), so ploke would prove things about a type
that it does not know.

**Consequence or choice?** The final types of rustc satisfy every equality and every goal. What follows from these alone is true whenever ploke finds it. Everything else is a choice: rustc looks at what is known *now* and takes a
way. ploke may take the same way only if nothing that the choice looks at is withheld. What is *expected* counts as something that is looked at. To know more than rustc does no harm where types are chosen from types,
since the final types are true. It does harm for what is taken because nothing is known: numbers (R6), `!` (R7) and hints. Those need the same place as in rustc.

| | Statement | Certain if | Otherwise | Example | Checked by |
|---|---|---|---|---|---|
| R1 | **Contact.** What meets a withheld type can have been decided there | – | Each open variable in the value becomes withheld, with the same cause | `let n = 1; other::send(n);` `n` is not `i32` | Program: `send` takes a `u64` |
| R2 | **Equal** types fill each other, also withheld ones (a consequence) | rustc makes them equal whatever they are: type arguments of one item that cannot be converted, both sides of `==` in a goal. Not patterns: whether `Some(y)` looks through a `&` is a choice | R3 | `same(a, b)` for `fn same<T>(a: Vec<T>, b: Vec<T>)`, with `a: Vec<withheld>` and `b: Vec<String>` | `--types` |
| R3 | **Converted** types say nothing about each other until it is sure what rustc does (a choice) | Both heads are known, those behind a `&`, `Box` or `Pin` too, and each step of `*` up to the one taken; or one side is open, *not* withheld, and the other known; or neither head can take part in a conversion (no `&`, pointer, `Box`, `Rc` and the like, `fn`, closure, `!`), which leads to R2 | The conversion waits until the heads are known. Until then contact as in R1; the step is unknown. A withheld source can be `!`, so its target is not made equal to it | `v.push(&name)` with `v: Vec<withheld>`: not a `Vec<&String>`. `w.push(stop()); same(w, names);` is right Rust for `stop() -> !` | Programs of both, run by rustc |
| R4 | **One impl fits**, so it is the one (a consequence) | The list of impls of the trait is complete for this build, bounds in scope are counted too, and exactly one fits. The head of the subject is known too: `dyn Tr`, closures and `impl Tr` have a trait without an impl | The goal waits. At the end: withheld, cause "maybe". Never a value | `let x: _ = name.into();`, one impl of ours, a macro call not expanded | Program: that macro makes a second impl |
| R5 | **A bound in scope goes before an impl** (a choice) | Nothing in the goal is withheld, and the bound names a parameter of the function. One such as `Vec<u8>: Into<Color>` says nothing new | As R4 | `T: From<u8>` in scope, goal `T: From<?n>` | Small body, from rustc |
| R6 | **Numbers at the end** become `i32` or `f64`, or `f32` if a goal refuses `f64` (a choice) | The variable is not withheld, and no waiting goal or conversion links it to a withheld one | Withheld, cause "number" with the one that stopped it | `let n = 1; n.pow(k)` after a withheld call with `n` | `--types`, and program of R1 |
| R7 | **From `!` at the end** to `!` (a choice) | As R6, and the Rust release is known: from 1.100 always, before that by edition (`()` before 2024) | Withheld | `let x = match r { Ok(()) => panic!(), Err(_) => return };` | `--types`; bodies in both editions |
| R8 | **`x.name()`, `x.f`, `x[i]`** by what is known at this place (a choice) | Each part of the type that the search looks at is known, at each step of `*` up to the one taken, and each step before it surely has no such name | Gap. Result and steps withheld. Arguments are read with a *withheld* expectation, contact as in R1 | `x: Outer<_>` whose `Deref` is unknown | `--bodies`: wrong is 0 |
| R9 | **The late round.** A gap of R8, or a conversion that waits, is asked again when its types have become known by R2 or R4. The result is then *equal* to what was withheld | The type is known as far as the lookup looks | The gap stays, with its cause | `v: Vec<withheld>`; `v[0].len(); same(v, names);` with `names: Vec<String>` | `--bodies` |
| R10 | **A closure's parameters** from the goals about its place (a choice) | The signature of the callee with all its bounds is read, and its goals are not withheld | Parameters withheld; they can still learn by R2 | `other::each(\|x\| x.run())` | Program: `run` of the type that `each` gives |
| R11 | **Not expanded, not read.** A macro call may use each name that is written in it, and may jump out | – | Those names: as R1. The end of the block, and the value of everything that a `break` can leave, also of a block with a name: withheld | `let n = 1; send!(n);` | Program: the macro takes a `u64` |
| R12 | **Numbers with operators** are equal without an impl (a choice) | Both sides are numbers or open number variables; of `<<` only the left side counts | A withheld side: contact, and the result is withheld | `n + other::size()` | `--types` |
| R13 | **Two types contradict each other.** The code compiles, so ploke has a fault | – | All types of the body and what was chosen from them are withheld. Counted, and listed by `--types` | – | The number is 0 on the 13 packages |
| R14 | **A variable is left at the end** that is neither withheld nor from R6 or R7 | – | A fault of ploke, as R13, for this variable only | A goal that was lost | The number is 0 |

**The late round runs until nothing changes, and before R6 and R7.** It ends, since each gap is closed at most once. What was decided from a known type is never taken back.

**On what `calls` handed over:**
- *A withheld type learns nothing.* Too strict: by R2 it may learn by equality, since that is a consequence. It must not learn by conversion. This difference is what gives R9 work, but how much is not measured.
- *One possible impl while places are unread is "maybe".* Right, and R4 says when it is more: when the list is complete.
- *A contradiction withholds the body.* Right, R13, with the count that you added.
- *Ask each `x.name()` again at the end.* Right for gaps only. A method that was found is not asked again: rustc decided at that place too. The later type may only be used to check it, and a difference is R13.

## 4. The form

**A. Nested types as now** (`Box`, `Vec`, `String`), with the variables of `Solver`. The inference keeps one `Solver` for the whole body.
**B. A table of types.** `Ty` is a number of 4 bytes, `Copy`. The table has each type once, with its parts as numbers. Two tables: one for the package, without variables, and one for each body, which can have
variables and is dropped at the end. One bit of the number says which. Lists of arguments and names are kept once in the same way.

| | A | B |
|---|---|---|
| Is this the same type? | Compares whole trees | Compares two numbers, once variables are filled in |
| Memory for types, all of ploke | 107 MB without the overhead of the allocator (1.15 million types, each kept once for its body) | Estimate: under 5 MB for 62,025 entries |
| For each expression | 4 bytes, 10 MB in all | The same |
| Steps (about 0.4 for each expression in the 13 packages, so about a million) | A type of 64 bytes and more for each: over 60 MB | About 8 bytes for each: 8 MB |
| While a body is read | 64 bytes for each expression, and copies; at most a few MB (largest body: 8,379 expressions) | 4 bytes, and the table of the body |
| Changes | Little: `Solver` lives longer | New types, table, text form, conversion at the border. Later the 639 places in `impls` that take a `Ty` apart |
| rustc's new solver | Not usable: it needs `Ty: Copy` (`rustc_type_ir/src/interner.rs`) | Fits its form. `solver-judge` says whether the rest does |
| Danger | One `Solver` for a whole body mixes the state of inference with that of the solver, which is hard to replace later | The order in which types get numbers must not depend on threads: bodies run in parallel, and their types enter the table of the package afterwards, in the order of the bodies |

The types step takes 0.8 GB more in a first index (1.5 to 2.3 GB). Types themselves are about 0.1 GB of that. **B does not solve this alone**, and I have not measured where the rest is.

**My choice: B, with a border to the solver.** The inference never hands out its variables. It asks as rustc's new solver is asked: the goal with its variables numbered from 0, and gets back *holds, does not, or not known (why)*, and values
for these numbers.
```rust
fn ask(&self, scope: Scope, goal: Numbered<Goal>) -> Reply; // values for the numbers, goals that are left, doubts
```
- Today's `Solver` answers behind it. It already keeps its answers in this form (`Kept`), and types are converted at the border. Withheld variables are marked in the question, so that R4 and R5 can be kept inside.
- If `solver-judge` takes rustc's solver or changes ours, the inference does not change. If types in `impls` become keys too, the conversion goes away.
- `method`, `field` and `operation` get the same form. They take `&self` and a type already, so only the values for the numbers are new.

**What speaks against B:** converting at the border costs time until `impls` uses keys, and for that time there are two forms of a type. If the conversion takes more than a tenth of the types step, `impls` moves first.

**Not chosen:** all conditions first and one solver at the end (it loses the order that choices depend on), and rust-analyzer's error type (section 3).

## 5. Steps

Numbers: holes on the 13 packages, and the expressions and names that have them (one can have several, so this is not the gain). Method calls: ploke with its tests, 236,757 calls, 61,230 (25.9%) complete, the rest by first cause. **"At most"
assumes that everything else stays as it is.** Once other packages are read, more calls will wait for these steps, so their share grows.

| | Step | Closes | Method calls of ploke | After it |
|---|---|---|---|---|
| 1 | The table, the variables, the border, writing back. The present rules on top | Nothing. R13 and R14 are counted from here | 0 | `--types` and `--bodies` as before, no wrong one more; time and memory measured |
| 2 | Equal, expected types, generic calls, goals that wait, numbers (R1, R2, R4 to R6, R11, R12) | "Later code" 3,663 (6,008), numbers 702 (1,233) | 2,759, at most +1.2 points | Wrong 0. `n` of R1 is withheld |
| 3 | Conversions, several into one, what does not go on (R3, R7). **Steps compared**: a wrong one fails the command | Arms 33 (293), end of a block 791 (848); the wrong `!` types, and the 21 of a function's own `impl Trait`, which is a variable with bounds inside | 1,487, at most +0.6 | 26,531 steps: right, not known, wrong. Now all are not known |
| 4 | Closures last, their parameters, calls of values, functions as values (R10) | 1,771 (4,241), 319 (508), 328 (337) | 12,319, at most +5.2 | `--types`: closures from 0 known of 792 |
| 5 | The late round (R8, R9) | What the first four leave behind a gap | Not known before it is measured | `--bodies`: more the same, wrong 0 |

- **Together at most 77,795 of 236,757 (32.9%).** What is left then: other packages about 94,000 (40%, some of these paths are of `std`), "several candidates" 27,970 (12%, `solver-judge`), **items written inside a function 19,881 (8.4%)**.
- The last group is no matter of inference: such an item has no node in the graph, so nobody knows its fields and methods. As far as I know it is in no lane. In ploke these are mostly tests, I assume; not checked.
- The present pass is deleted at the end of step 2, not kept beside the new one.
- Each step has its programs from section 3 as files in `tests/rustc_reach/runs.txt`, run by rustc, and small bodies with the types of rustc.
- The stop rule of `design-types-in-code` stays: more than 60 microseconds for each expression, or a wrong type that no rule explains: stop and report.

## 6. To decide

1. **B with the border**, or A first and B later? B first costs step 1; A first means that steps 2 to 5 are written on types that are thrown away.
2. **May a withheld type learn by equality (R2)?** I say yes. Without it R9 has almost nothing to do. It can be left out of step 2 and measured in step 5.
3. Who takes items inside of functions?

## 7. What is built (2026-12-31)

Files: `types.rs` and `types/infer.rs` in `crates/ingest/syn_parser/src/resolve/type_resolution_v2/bodies/`.

| Rule | State |
|---|---|
| R1, R2, R4, R5, R6, R8, R11, R12, R13 | Built. R8 asks more of `x` in `x[i]` than rustc does (D7). Of R6, conversions do not yet link a number to something withheld |
| R1 as an edge (M1) | Built: `types/infer/waiting.rs` has the one list and the gaps. Goals, conversions, joins and, since M4, everything that needs a type at once are in it |
| R3 Conversions | Built, with `mut` and with several values in one place. They wait until both types are known (D5). A conversion that no rule allows is a contradiction and counted. What the compiler does with the value is known at each place (`Turned`), and compared by `--between` |
| R7 Values that never come | Not built (D10) |
| R9 Late round | Built (D9): what needs a type that is withheld is looked at again (`types/later.rs`), and its result is equal to what stood for it. At the end, `x.name()` and a call, value or const by the path of a trait are asked once more with all types. If a method is that of a trait, its arguments too can say which impl has it, as in `x.eq(&y)` (`any_impls`). That holds for an `x` of a type of `std` too, with the record of `std`: `1u16.eq(&own)` is our impl. Without the record it stays open ("std has more: u16"), since ploke does not know whether `u16` has an `eq` of its own, which would come before that of a trait. What is reached (`Ends`) stays as it was |
| R10 Closures | Built, with captures, kinds and async blocks. It has a page of its own: [design-closures](design-closures.md) |
| R14 Left over at the end | Counted by the tools, not explained |

The pass of section 2 is replaced (step 2 of section 5). The border to the solver is as in section 4.

**Two rules repaired after the judge ran over `xtask`.** An unknown inside a type that takes the place of a withheld one is
withheld too (R1, `a_number_in_a_call_that_is_not_known_has_no_default`). `(a, b) = value` is a `let` without a type, then one
assignment for each place (`lower_expr_assign`, `what_an_assignment_takes_apart_is_not_what_the_value_has_to_be`).

**What a closure takes of `x` in `x[i]` (2027-01-01).** `compare-rustc --between` found 10 wrong types, such as `|at| &self[at]`
with `&&List` where rustc takes `&List`. The cause was older than the commit that showed it. `Impls::index_step` gave the first type
that *can* have an `Index`, and dropped the doubt whether it has one. Since 6cd02281a ("Let an unknown macro make any impl") a derive
that nobody has read can make an `impl Index<usize> for &List`, so the doubt was there for each `&List` of the package, and `&List`
was taken as the answer. Now the doubt is the answer, unless the type has an `Index` whatever else there is. Before 6cd02281a the
answer was right because the derive was not counted. It stays open now: with such an impl rustc does take `&&List`
(`an_index_that_nobody_has_read_can_take_the_reference`). A conversion `&T` to `&U` had the same fault, where a step of `*` is not
known.

**When a closure takes `x` itself and not `*x` (2027-01-01).** Where a `&T` goes to a `&T`, rustc adds `&*x`, except if both are the
same type with the same lifetime (`coerce_to_ref`, `coercion.rs:519`). Without the `&*` the closure takes `&&T`. ploke always said
`&T`, which was wrong for `|e| Fault { phase, e }` with `phase: &'static str`. Types still have no lifetimes here. Instead each
place that a value is converted for knows where its type is declared (`Wanted`, `types/lives.rs`), and each name knows what lifetime
is written for it. What counts is how rustc compares the two as written, not how long the value lives:

| The type is from | Its lifetime |
|---|---|
| `&'static` of a parameter, field, `let`, closure output or `as` | `'static` |
| A lifetime of the called function, its impl or the struct, or none written | New at each use |
| `Self { .. }`, an alias, `Lamp::<'a> { .. }`, a call with a lifetime in `::<..>`, a method of a trait with its lifetime, a type parameter | Open |
| A function of `std` or a package | `'static` or new, since the records do not say |
| A name with a written `&'static`; with another or none; a `let` without a type, and each parameter of an `async fn` | `'static`; one of the function; new |
| A name from a pattern | Open |

`'static` to `'static` is the same if nothing behind the `&` has a lifetime of its own. A new one is never the same. Whatever
is left is open, and then the closure is read both ways: if it takes the same, the answer is certain. If not, what it takes is
open (`TypeGap::Lifetime`), and how it can be called is not. This is asked only where it changes something: from edition 2021,
without `move`, and for two `&`. A wrong answer here never made a function clear: only what a closure holds changes, `&T` or `&&T`.
Both are `Copy`, both are `Send` if `T` is `Sync`, and dropping them runs nothing (four programs named `closure_same_lifetime_*`).

**A trait's item by its path (2027-01-01).** rustc gives each parameter of the trait in `Clone::clone(&self.g)` a new unknown, `Self`
first, and asks for `Self: Clone` (`instantiate_value_path`, `rustc_hir_typeck/src/fn_ctxt/_impl.rs:1079` and `:1480`). So the type comes
from the arguments, what is expected, or later code, and never from a `*` that is added to `self`, as in `x.clone()`. Which impl it is
is asked with the known types when code is made. ploke does the same: `Meant::of_traits` has each path whose lead is "any impl", as
a call, a value or a const (`let g: G = Top::TOP`), and `lead_of_impl` asks with the types at the end. Arguments of the trait that
are written count (`Give::<u16>::give`). The answer is certain only if all types that choose the impl are known and one function with
code here is meant. It stays any impl for a type parameter, a `dyn`, an unknown, and where `std` or a package has the function, since
that can call ours in turn. **Still open:** `<_ as Clone>::clone(&g)`, where nothing but the trait is written, and such a const in a
pattern.

A doubt went that Rust rules out: a macro call that nobody has read was taken to make a second impl where one fits for
sure (E0119, and for `String` also E0117). So `<Lamp as Shine>::glow` and `Clone::clone(&name)` were open in each package with such a
call (`at_place` in `impls/methods.rs`; `Solver` had the rule already).

**What "0 wrong" does not cover.** `compare-rustc --types` does not compare code that a macro made. A fault there shows only as a contradiction, which is counted over whole bodies.

## 8. The parts that several rules share

Checked against `rustc_hir_typeck`. Each part is built once, in a form that closures fit into. The rules after it are then small.

**M1. One list of what waits.** rustc has six: open goals, `Coerce` goals between two open types, calls of closures, casts, repeated values, and variables from `!` (`lib.rs:221` to `284`, `fulfill.rs`). In ploke one list, with a kind for each: goal, conversion, join, method, field, index, pattern, call of a value, number, `!`.
- Each entry has the unknowns that it waits for, and is asked again when one of them changes. Each is also a **gap**, and closes when it is answered.
- **Contact is an edge from an unknown to a gap, not a mark.** "Withheld" means that an open gap can be reached. So a late answer releases by itself what it had touched. A gap without an entry never closes: a macro that is not expanded, code that is not read.
- An unknown that only follows from a withheld one needs an entry of its own. Otherwise it would count as open once the first gap closes.
- *Built (2027-01-01)* for goals, conversions and joins. What was added to the plan on the way:
  - **A gap is final unless somebody asks there again.** What was chosen by a withheld type, such as the type of a `1` in `1 as other::Size`, is no consequence of it. It has a final gap with the same cause, so it is not open once the type is known.
  - **A goal can only hand on.** If all its doubts are about withheld types, its gap is a link: it is open as long as one of these is withheld by something else than links. Otherwise two goals that name each other would stay open for ever. The same while
    a goal is asked: what comes only from its own gap, also through a link, counts as open. Otherwise a doubt of ploke itself would be taken for a link, and the circle would close on it.
  - **Order.** Goals are consequences, so all of them are asked until nothing more follows, and only then one choice is made again, the earliest first. A choice never sees a type that a goal could still say.
  - **Its own gap is no reason against an answer.** When an entry is asked, what it has touched itself counts as open.
  - **What a late answer cannot say:** if a `&mut T` was converted to a type that turns out to be `&mut T`, it was moved if rustc had the type open there, and is a new `&mut *x` if not. Both are right Rust. This is `Turned::Again`, a gap for what a closure takes.
  - Not built: two choices that wait only for each other. The earlier one could be made, as the later one came after it.

**M2. What is expected:** nothing, *is this*, *is cast to it*, *is behind a `&` that is made unsized*. The type in it is known, open or withheld like any other, so there is no third state to add.
- One function decides what goes on into a branch (`arms`), and each other expression says so at one place.
- *Today:* built (`Expected`, `arms`, `is_hint`). It stays.

**M3. One conversion, and one join on top of it.** The conversion answers yes, no, or not yet, and records its steps. The join is rustc's `CoerceMany`.
- `if`, `match`, arrays, `break`, `return` and closures that meet all use the join. They differ only in what each value is expected to be. In an array or for `break`, all share one unknown, so the first value fills it. For `if` and `match` an open type is dropped (M2).
- "Not yet" makes an entry of M1. It keeps whether the target was *open* at that place: then nothing but `!` is converted, and it waits for the source only. A join that waits keeps the values that are left, in their order.
- **Behind a pointer an open target needs no waiting:** `&x` for a `&_`, or a `Box<T>` for a `Box<_>`, makes both equal whatever `x` is. `T: Unsize<_>` is ambiguous, which ends the unsizing, and then the first step of `*` fits
  (`coerce_unsized_old_solver`, `coerce_to_ref`). Not for the number in `&1`, which only some of the steps fit. Tried with rustc.
- **Of several values, one of a type without conversions decides for all,** in every order: nothing but a `!` becomes a `u8`, a tuple or a struct without `CoerceUnsized`, and these become nothing else. Each value that is withheld
  stays an entry of its own, since it can say what is open in that type: `[x, 1]` is no `[i32; 2]` while nobody knows `x`.
- **A number whose kind is known waits for nothing:** it is no `!` and has no conversion, so it is made equal at once, withheld or not.
- *Built*, with "not yet". A value that goes into an open type and is withheld says nothing of itself later: it can be a `!`.

**M4. What needs a type at once is looked at again.** `x.name()`, `x.f`, `x[i]`, `f()`, `*x`, `a + b`, `for`, `?`, `.await` and patterns need the type of `x` where they stand (`structurally_resolve_type`). If it is withheld there, rustc knew it, and ploke can learn it later.
- *Built (2027-01-01)*, in `types/later.rs`. Each such place is an entry of M1, a `Look`. It has an unknown for what it gives, and a call one for each argument. The arguments are read at once, and converted to these unknowns by entries of their own. When the type is known, the same function looks again, and what it finds is made equal to the unknowns.
- **What the code around needs is a `Look` too:** for `&x`, `(x, y)`, `[x, y]`, `Pair(x, y)`, `Pair { .. }`, `x..y` and a closure. Otherwise a `1` in an argument of a late method would stay withheld.
- **It looks again only if the types in question changed**, and not because something else has touched their unknowns.
- **What stays withheld:** the parts of a list whose place asks for no list or for one of an open type, since there the parts say together what they are; and `x` in `&x` if the place needs a type without a size and `x` is a value, such as `&f()` for a `&dyn Shape`.
- The walk itself was to become one function. It is one for conversions, methods and fields (`steps_in`). Left apart are `index_step`, since it asks for an impl at each step, and the loop over `&` in `called`, which looks for a pointer to a function or a closure before a trait is asked.

**M5. The order of the walk.** It decides every choice, so it is written down:

| Expression | Order | rustc |
|---|---|---|
| `match` | the value; all patterns; then of each arm its condition and its code | `_match.rs`, `check_expr_match` |
| `if` | condition, then, else | `_match.rs`, `check_expr_if` |
| A call | what is called; hints from the expected result; all arguments but closures; goals; closures | `fn_ctxt/checks.rs`, `check_argument_types` |
| `a + b` | left; the question with an open right side; right | `op.rs`, `check_overloaded_binop` |
| `x[i]` | `x`; `i`; the step of `x`; `i` converted | `expr.rs`, `check_expr_index` |
| A struct | the expected type; fields as written; the rest | `expr.rs`, `check_expr_struct_fields` |
| The end | goals; repeated values; numbers and `!`; casts; what closures capture, inner ones first; goals | `lib.rs:221` |

What is reached (`Ends`) belongs to the walk. A late `!` does not change it afterwards: the end of such a block stays withheld.

**Order of building:** M1 with M3's "not yet" (they are one step: the conversion is the first entry that is no goal), then M4 with the late round, then `!`, then steps recorded and compared, then closures. M2 and M5 are there.

| Part | Rules, boxes | Findings of the review |
|---|---|---|
| M1 | R1, R9, R6, R7; D5, D9, D10 | 8, 9, 11, 17 |
| M2 | R3 | 1, 5 |
| M3 | R3, R13; D4, D14, F3, R23 | 2, 3, 6, 7, 10 |
| M4 | R8; D7 | 12, 16 |
| M5 | all choices | 4 |
| Stands alone, in the solver | R4, R5 | 13, 15 |
| Stands alone, a default | R6 | 14 |

**Closures** ([review](reviews/design-closures.md)): what the place asks after the hints is M2 (its finding 5), two that meet are M3 (4), a question that waits for the kind and the order of captures are M1 and M5 (9, 10, 11). Their own types, function values, editions and `AsyncFn` stand alone (1, 2, 3, 6, 7, 8, 12).

### First tests

"Tried" means run with rustc 1.101.0. Each program fails to be known today.

| Box | Program | Expected |
|---|---|---|
| D5, a conversion that waits (the function that says `a` must not convert: for `&name` a `&&str` would do too, so it takes a tuple with one) | `let a = other::thing(); let s: &str = a; same(&a, names);` | `a` is `&String`, and the step at `s` is a `Deref`. If nobody ever says `a`: a gap, never "nothing runs" |
| D5, into an open type | `let a = other::thing(); let mut v = Vec::new(); v.push(a); same(&a, names);` | `Vec<&String>` |
| D7, `x[i]` | `let a = open(); let i = &a[0]; same(&a, 1u16);` with `Index` for `Own<u8>` giving `bool` and for `Own<u16>` giving `char`. Tried, also with an open index and with `a[0] = v` | `char`. The same for `-a` and `a + b`, but not for `*a`: there rustc needs the type at once |
| D9, a late method | `let v = other::list(); let n = v.first(); same(&v, &names); n.unwrap().len();` | `len` is that of `String`. A second one where only the first late method makes the next one possible |
| D9, release | `let n = 1; bag.gap(n);` with `gap` found late | `n` is `i32` |
| D10, `!` | `let x = if c { return } else { panic!() };`. Tried in editions 2021 and 2024 | `!`. Up to Rust 1.99 it depends on the edition |

- A late method is *equal* to the one that rustc chose. One that was found before is never replaced; another answer later is a contradiction (R13).
- Two open types that are converted are made equal, never converted (`coerce_predicate`, `rustc_infer/src/infer/mod.rs:866`). Tried: a `&String` that becomes known late does not turn into a `&str`.
- Labels of a macro are not those of the code around it, also with the same text. The graph has to say which one a `break` means.

## 9. Review

Of [reviews/design-inference](reviews/design-inference.md). *Tests* are in `body_types.rs`.

| | Answer | Where |
|---|---|---|
| 1 | Right | Built: `an_open_type_waits_for_all_arms` |
| 2 | Right | Built: a failed conversion counts. Ploke had 8 failed conversions and 48 failed joins; with the record of `std` 5 bodies contradict now, all in files that are switched off |
| 3 | Right | Built: `a_conversion_never_makes_a_mut` |
| 4 | Right | Built: `the_condition_of_an_arm_comes_after_the_code_of_the_one_before`; table M5 |
| 5 | Right | Built: `a_cast_says_nothing_to_the_arms`, `an_expected_type_that_is_not_known_decides_nothing`; R8 |
| 6 | Right | Built: `into_an_open_type_only_a_never_is_converted` |
| 7 | Right | R3; the code did it |
| 8 | Right. It changes M1 and comes before R9 and closures | M1, built: `an_answer_gives_back_what_it_had_touched` |
| 9 | Partly: a late `!` goes on into joins and variables. What is reached stays withheld | M1, M5, not built |
| 10 | Right | Built: `a_macro_can_give_the_value_of_a_block`; R11. `return` of a closure comes with closures |
| 11 | Right | R2; M4, built: `a_late_method_gives_its_type` |
| 12 | Right | R8; the code did it |
| 13 | Right | R4; the code did it |
| 14 | Right | Built: `names_in_code_have_the_types_of_the_record` |
| 15 | Right. Stays open: a bound that names only a lifetime | Built: `a_bound_without_a_parameter_says_nothing_new` |
| 16 | Right | Table of first tests |
| 17 | Right. A new unknown for `x` alone lost 9 answers and won none that is counted, so it waits for M1 | Not built |
