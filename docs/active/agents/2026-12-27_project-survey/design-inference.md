# Design: types inside a body

2026-12-30, last changed 2026-12-31. Built: the table of types, waiting questions, and most rules; section 7 has the state of each. It continues [design-types-in-code](design-types-in-code.md), whose rule of three kinds of types stays.
Signatures (`calls`, `std`), method lookup and the trait solver (`solver-judge`) belong to others; section 4 says where the border is.

**In short**
- The present pass goes over the tree once, and a hole is never filled afterwards. It does not carry inference. The part that types expressions has to be rebuilt; names, places and the comparison stay.
- rustc's rules fall into two kinds. **Consequences** must be true because the code compiles, so ploke may draw them at any time. **Choices** depend on what rustc knew *at that place*, so
  ploke may only repeat them where it knows as much. Section 3 is that distinction, applied.
- Types become small `Copy` keys into a table. The 2.4 million expressions of ploke have only 62,025 different types and parts of types.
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

A variable is **open** (rustc does not know it yet either) or **withheld** (rustc may know it, ploke does not), with the cause. *Withheld* is a mark on the variable, and passes to every variable that is made equal to it.
It is **not a type of its own**: in rustc's new solver the error type counts as `Copy` and `Sized` (`rustc_next_trait_solver/src/solve/assembly/structural_traits.rs:144`, `203`), so ploke would prove things about a type
that it does not know.

**Consequence or choice?** The final types of rustc satisfy every equality and every goal. What follows from these alone is true whenever ploke finds it. Everything else is a choice: rustc looks at what is known *now* and takes a
way. ploke may take the same way only if nothing that the choice looks at is withheld. It must not know *more* than rustc either, so goals are tried at the same places as in rows 7 to 10.

| | Statement | Certain if | Otherwise | Example | Checked by |
|---|---|---|---|---|---|
| R1 | **Contact.** What meets a withheld type can have been decided there | – | Each open variable in the value becomes withheld, with the same cause | `let n = 1; other::send(n);` `n` is not `i32` | Program: `send` takes a `u64` |
| R2 | **Equal** types fill each other, also withheld ones (a consequence) | rustc makes them equal whatever they are: type arguments of one item that cannot be converted, patterns, both sides of `==` in a goal | R3 | `same(a, b)` for `fn same<T>(a: Vec<T>, b: Vec<T>)`, with `a: Vec<withheld>` and `b: Vec<String>` | `--types` |
| R3 | **Converted** types say nothing about each other until it is sure what rustc does (a choice) | Both heads are known; or one side is open, *not* withheld, and the other known; or neither head can take part in a conversion (no `&`, pointer, `Box`, `Rc` and the like, `fn`, closure, `!`), which leads to R2 | The conversion waits until the heads are known. Until then contact as in R1; the step is unknown. A withheld source can be `!`, so its target is not made equal to it | `v.push(&name)` with `v: Vec<withheld>`: not a `Vec<&String>`. `w.push(stop()); same(w, names);` is right Rust for `stop() -> !` | Programs of both, run by rustc |
| R4 | **One impl fits**, so it is the one (a consequence) | The list of impls of the trait is complete for this build, bounds in scope are counted too, and exactly one fits | The goal waits. At the end: withheld, cause "maybe". Never a value | `let x: _ = name.into();`, one impl of ours, a macro call not expanded | Program: that macro makes a second impl |
| R5 | **A bound in scope goes before an impl** (a choice) | Nothing in the goal is withheld | As R4 | `T: From<u8>` in scope, goal `T: From<?n>` | Small body, from rustc |
| R6 | **Numbers at the end** become `i32` or `f64` (a choice) | The variable is not withheld, and no waiting goal or conversion links it to a withheld one | Withheld, cause "number" with the one that stopped it | `let n = 1; n.pow(k)` after a withheld call with `n` | `--types`, and program of R1 |
| R7 | **From `!` at the end** to `!` (a choice) | As R6, and the Rust release is known: from 1.100 always, before that by edition (`()` before 2024) | Withheld | `let x = match r { Ok(()) => panic!(), Err(_) => return };` | `--types`; bodies in both editions |
| R8 | **`x.name()`, `x.f`, `x[i]`** by what is known at this place (a choice) | The head of each deref step up to the one that is taken is known, and each step before it surely has no such name | Gap. Result and steps withheld. Arguments are read without expectation, contact as in R1 | `x: Outer<_>` whose `Deref` is unknown | `--bodies`: wrong is 0 |
| R9 | **The late round.** A gap of R8, or a conversion that waits, is asked again when its types have become known by R2 or R4. The result is then *equal* to what was withheld | The type is known as far as the lookup looks | The gap stays, with its cause | `v: Vec<withheld>`; `v[0].len(); same(v, names);` with `names: Vec<String>` | `--bodies` |
| R10 | **A closure's parameters** from the goals about its place (a choice) | The signature of the callee with all its bounds is read, and its goals are not withheld | Parameters withheld; they can still learn by R2 | `other::each(\|x\| x.run())` | Program: `run` of the type that `each` gives |
| R11 | **Not expanded, not read.** A macro call may use each name that is written in it, and may jump out | – | Those names: as R1. The end of the block, and the value of a loop around it: withheld | `let n = 1; send!(n);` | Program: the macro takes a `u64` |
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
| R1, R2, R4, R5, R8, R11, R12, R13 | Built. R8 asks more of `x` in `x[i]` than rustc does: see D7 below |
| R3 Conversions | Built if both heads are known. Nothing waits: see D5. What the compiler does with the value (*steps*) is not recorded |
| R6 Numbers | Built. Only waiting questions link a number to something withheld, conversions do not yet |
| R7 Values that never come | Not built: see D10 |
| R9 Late round | Only for `x.name()`, and its result fills nothing: see D9 |
| R10 Closures | Not built. It has a page of its own: `design-closures.md` |
| R14 Left over at the end | Counted by the tools, 733 in ploke, not yet explained |

The pass of section 2 is replaced (step 2 of section 5). The border to the solver is as in section 4.

## 8. Four boxes in detail

The names are those of the dependency graph. rustc files are in `compiler/rustc_hir_typeck/src/`. "Tried" means run with rustc 1.101.0.

### D5: a conversion that waits (R3)

```rust
let a = other::thing();   // ploke does not know the type
let s: &str = a;          // is `a` a `&str`, or a `&String` that is converted?
same(&a, &name);          // only this line says it
```
- **rustc** ([type coercions](https://doc.rust-lang.org/reference/type-coercions.html) in the Reference; `coercion.rs`, `coerce`). From `!`: always. From an *open* type to a known one: made equal, nothing is converted. Both open: it waits
  (`coerce_from_inference_variable`), and once one of them is known they are made **equal**, not converted (`coerce_predicate`, `rustc_infer/src/infer/mod.rs:866`). Tried: a `&String` that becomes known late does not turn into a `&str`.
- **Rule.** *Open* types do as rustc: equal, or wait and then equal. A *withheld* type was known to rustc, so there a real conversion can have happened. That conversion waits until ploke knows both heads, and is then done like any other. Until then the
  two types say nothing about each other, and what is open on the other side is withheld (R1).
- **Today** a conversion with a withheld side gives up at once (`unclear`, `infer.rs`). Two open types become equal at once instead of waiting; at the end that is the same.
- **Form.** One more kind in the list of what waits, beside the trait questions: `Convert { from, to, at }`. It is looked at again when the head of `from` or `to` is filled. What is left at the end is an unknown step, and a gap for "what runs here" (box F3).
- **First test.** The program above: `a` is `&String`, and the step at `s` is a `Deref`. With an `a` whose type nobody ever says: the step is a gap, and never "nothing runs".

### D7: `x[i]` while `x` is not fully known (R8)

```rust
let a = open();            // Own<?>
let i = &a[0];             // Own<u8> gives a bool, Own<u16> a char
same(&a, 1u16);            // so it is a char
```
- **rustc** ([array and index expressions](https://doc.rust-lang.org/reference/expressions/array-expr.html); `place_op.rs`, `lookup_indexing`, `try_index_step`). Only the **head** of `x` has to be known; tried: `a[0]` with an open `a` does not compile. For
  `x`, `*x`, .. it asks `Index<?>` with a **new open type** for the index, and takes the first step that can have an impl. The index is converted to it afterwards. The result is `Output` of that question, open for as long as the question is.
- Tried: the program compiles and gives a `char`, with `a[0]`, with an index that is itself open, and with `a[0] = v` through `IndexMut`.
- **Rule.** What an operator gives is a new unknown, tied to a waiting question. It does not matter which side is open. The same for `a + b` (`op.rs`, `lookup_method_for_operator`), `-a`, `*a` and `a += b`.
- **Today** the right side may be open and the left may not: `x` has to be known down to its last part (`known_deep`).
- **Form.** `operator()` in `types.rs` asks for the head only, adds the question `x: Index<?i>` and gives `?o` with `Output == ?o`. Both kinds of question exist already.
- **First test.** The program, with both forms of the index and with the assignment; and one for each other operator, with either side open.

### D9: a method that is found late passes its result on (R9)

```rust
let v = other::list();     // ploke does not know the type
let n = v.first();         // so no method, and no type for `n`
same(&v, &names);          // Vec<String>, said too late
n.unwrap().len();
```
- **rustc** has nothing like it: `x.name()` with an unknown `x` is error E0282 (`method/probe.rs:477`). So whenever ploke needs the late round, rustc had known the type before. There is no text on it, since it is no rule of Rust.
- **Rule.** A gap at `x.name()`, `x.name` or `x[i]` is asked again once the type of `x` is filled by a consequence. The method or field that is found then is the one that rustc chose, if each part of the type that the search looks at is known. Its result is made
  **equal** to the unknown that stood there, and its parameters take the arguments as conversions (D5). This goes on until nothing changes. Each gap is closed at most once, so it ends.
- A method that was already found is never replaced. If the late question gives another one, that is a fault (R13).
- **Today** the question is asked once at the end, only for methods, and the result stays unknown.
- **Form.** `Later { place, x, result, args }` in the list of what waits, tied to the head of `x`. It runs before numbers become `i32` (R6), since a late method can say which number it is.
- **First test.** The program above: `len` is the one of `String`. A second one in which only the first late method makes the second one possible.

### D10: a value that never comes (R7)

```rust
let n = match read() { Ok(n) => n, Err(_) => return };   // `return` has the type `!`
let f = || panic!();                                     // what does `f` return?
```
- **rustc** ([never type](https://doc.rust-lang.org/reference/types/never.html), and the [edition guide](https://doc.rust-lang.org/edition-guide/rust-2024/never-type-fallback.html) on the older rule). A `!` is converted to whatever is needed, and says nothing about it.
  If an open type is needed, that one is remembered (`fn_ctxt/_impl.rs:360`). If nothing else has filled it at the end, it becomes `!` (`fallback.rs`, `calculate_diverging_fallback`). `x.name()` on such a type makes it `!` at once (`method/probe.rs`).
- Tried with 1.101.0 in editions 2021 and 2024: `|| panic!()` returns `!` in both. Older releases are in section 1.
- **Rule.** As rustc, with the release of Rust of the build. If the release is not known, or the type is withheld or tied to something withheld by a conversion that waits, it stays withheld.
- **Today** the list of these types is there (`unknowns.never`), and all that are left at the end are withheld as "value that never comes".
- **Form.** At the end, after the numbers: each one that is still open becomes `!`. Links through waiting conversions come from D5, so D5 goes first.
- **First test.** `let x = if c { return } else { panic!() };`: `x` is `!`. A `match` with one arm that returns: the type is that of the other arm. Later, with closures: the result of `|| panic!()`.
