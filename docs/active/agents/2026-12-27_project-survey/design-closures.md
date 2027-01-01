# Design: types of closures, functions as values, and async blocks

2026-12-31. Boxes **D11** (types of a closure's parameters), **D12** (what it returns, and a closure in a variable), **D13** (what it captures, so `Fn`, `FnMut` or `FnOnce`), **D14** (a function used as a value), **D15** (an async block).

**State, 1 Jan: all five steps of section 8 are built** (D11 to D15). Still open: `async` closures; `Send` and `Sync` of an async block that can wait; types written as `dyn Fn(..)` or `fn(..)` in code, which are a gap of their own ("written type"). The form in section 5 came out a little different, see there.

It continues rule R10 of [design-inference](design-inference.md). Words from there: an unknown type is *open* if rustc does not know it at that place either, and *withheld* if rustc may know it and ploke does not. A *consequence* must be true because the code compiles. A *choice* depends on what rustc knew at that place.

**In short**
- A closure gets its own type, with its parameters, its result, its kind and its captures as parts. Each part can be unknown at first and is filled on its own. This is rustc's form.
- The parameters come from what the place asks of it, before its code is read. The result comes from its code. The kind and the captures come last, and no other type waits for them.
- A function used as a value also has a type of its own, not that of a pointer. So a call through a variable still leads to one function.
- 93% of our closures are written directly as an argument of a call. That is the first step.

## 1. The question

```rust
struct Safe; impl Safe { fn run(&self) {} }
struct Shell; impl Shell { fn run(&self) { std::process::Command::new("sh").spawn(); } }

fn start(all: &[Shell]) { all.iter().for_each(|x| x.run()); }
```
Nothing at `|x|` says what `x` is. The bound of `for_each` says it: `F: FnMut(Self::Item)`. Without that answer `x.run()` can be any method called `run`, and everything after a `map` or `filter` is unknown as well.

**How much it is.** In our packages with their tests:

| | |
|---|---|
| `x.name()` whose first missing link is a closure | 22,234, with the records of `std` and of all packages |
| ... a function as a value; an async block | about 1,675; about 190 |
| Expressions without a type for this reason | 122,731 of 2,513,146 (4.9%), with the record of `std` only |
| Closures written | 22,383. Directly an argument: 20,712 (93%). In a variable: 1,480 (7%) |
| ... with all types of the parameters written | 1,335. Without parameters: 2,817 |
| ... that name nothing from around them | 13,311 (59%) |
| Async blocks, async closures | 274, 27 |

Most are given to `map` (5,808), `map_err` (2,328), `filter` (2,250), `unwrap_or_else` (1,301), `and_then` (997), `any` (985). So the signatures of `std` (box B2) decide the gain.

**When a mistake would be a wrong "clear":**
- A wrong type of a parameter: `x.run()` leads to the harmless `run`.
- A wrong kind: an impl for `F: Fn()` is ruled out, or taken, by mistake.
- A capture that is missed: `move || { let _g = &guard; }` drops `guard` with the closure, and nobody counts what that runs.

## 2. How Rust defines it

| Boxes | Text |
|---|---|
| D11, D12 | Reference, [closure expressions](https://doc.rust-lang.org/reference/expressions/closure-expr.html). It does **not** say how the types of parameters are found; I found no text that does. The source: [`closure.rs`](https://github.com/rust-lang/rust/blob/master/compiler/rustc_hir_typeck/src/closure.rs) |
| D12 | Reference, [type coercions](https://doc.rust-lang.org/reference/type-coercions.html), "Least upper bound coercions": several `return`s of one closure |
| D13 | Reference, [closure types](https://doc.rust-lang.org/reference/types/closure.html): capture modes, precision, call traits. Also the [rustc dev guide](https://rustc-dev-guide.rust-lang.org/closure.html) and [RFC 2229](https://rust-lang.github.io/rfcs/2229-capture-disjoint-fields.html) |
| D14 | Reference, [function item types](https://doc.rust-lang.org/reference/types/function-item.html) |
| D15 | Reference, [`async` blocks](https://doc.rust-lang.org/reference/expressions/block-expr.html#async-blocks). Async closures: [RFC 3668](https://rust-lang.github.io/rfcs/3668-async-closures.html) |

## 3. How rustc and rust-analyzer do it

In `compiler/rustc_hir_typeck/src/`, unless said otherwise. "Tried" means a small program run with rustc 1.101.0; there are 25, and all did what the source says.

| | What rustc does | Where |
|---|---|---|
| 1 | **Closures last.** All other arguments first, then the waiting questions once more, then the closures. Only for a closure written directly there, also in parentheses. Tried: `two(\|x\| x.len(), "a")` compiles, `two({ \|x\| x.len() }, "a")` does not. An async block is no closure here | `fn_ctxt/checks.rs:428`, `check_argument_types` |
| 2 | **What the place asks.** From `dyn Fn(A) -> B`, `impl Fn(A) -> B` or `fn(A) -> B`; or, if the place has an open type, from the questions that wait for it (`?F: FnMut(A) -> B`), with the traits above them (`trait Handler: Fn(A)`). An impl such as `impl<T: Fn(A)> Handler for T` says nothing; tried | `closure.rs`, `deduce_closure_signature`, `.._from_predicates` |
| 3 | **Written types** are made equal to those that are asked. Without either, each parameter is an open type | `closure.rs`, `sig_of_closure_with_expectation`, `supplied_sig_of_closure` |
| 4 | **The code of the closure** is read at once, with the same unknowns as the function around it, and with its own `return` | `closure.rs`, end of `check_expr_closure` |
| 5 | **The kind** is taken from the place if that asks for one, and is not looked up again. Tried: a closure given to `F: FnOnce()` is never `Fn`, even if it does nothing | `closure.rs`, `expected_kind`; `upvar.rs`, `infer_kind` |
| 6 | **A question about a closure of open kind:** `FnOnce` holds at once, and with it the types of parameters and result. `Fn` and `FnMut` wait. Tried: `let f = \|x: u8\| x.to_string(); it.map(f).next().unwrap().len()` compiles | `rustc_trait_selection`, `assemble_closure_candidates` |
| 7 | **`f()`** for such a closure takes its signature. Which of `call`, `call_mut`, `call_once` runs is decided at the end | `callee.rs`, `DeferredCallResolution` |
| 8 | **To a pointer:** a closure becomes a `fn(A) -> B` only if it names nothing from around it. That needs names, not types | `coercion.rs`, `sig_for_closure_coercion` |
| 9 | **A function** has a type of its own, with its type arguments. It becomes a pointer where one is expected, or where two different ones meet in an `if`, `match` or array. It has `Fn` unless it is `unsafe`, variadic, or has target features | `coercion.rs`, `coerce_from_fn_item`, `try_find_coercion_lub`; `assemble_fn_pointer_candidates` |
| 10 | **Captures, at the end**, after numbers have become `i32`: each use of an outer name is a borrow, a change or a move. A move of a `Copy` value counts as a borrow. The strongest one gives the kind, and `move` is applied only afterwards, so `move \|\| s.len()` is `Fn`; tried. Inner closures first | `upvar.rs`, `analyze_closure`; `expr_use_visitor.rs`, `consume_or_copy` |
| 11 | **`Clone`, `Copy`, `Send`, `Sync`** of a closure hold if they hold for all captures. For an async block `Send` also asks for each value that is kept across an `.await`, and it is never `Clone` | `rustc_next_trait_solver`, `structural_traits.rs:82, 237` |
| 12 | **An async block** has a type of its own too, which has `Future`. Its result comes only from its code: what the place asks is **not** handed in. Tried: with `Output = fn(&str) -> usize`, `async { \|x\| x.len() }` does not compile, and the same with `\|\|` does | `closure.rs`, `deduce_sig_from_projection`, last arm |

**Why row 10 can come last:** captures "don't constrain other type variables", says the comment at the call (`lib.rs:275`).

**rust-analyzer** has the same functions with the same names in `crates/hir-ty/src/infer/closure.rs` and `closure/analysis.rs`, and the same two rounds of arguments (`infer/expr.rs:2107`). Its comments are partly those of rustc. I found no simpler way there.

## 4. The rule for ploke

rustc's rules, with one question added for each: what if ploke knows less than rustc?

| | Rule | Certain if | Otherwise |
|---|---|---|---|
| **C1** | Each closure, function and async block that is written has a type of its own. Two of them are never equal | always | – |
| **C2** | Closures written directly as arguments are read after the other arguments, and after waiting questions were tried again | always | – |
| **C3** | **Parameters** are what the place asks (row 2), made equal to what is written | The place is known, and it is a `dyn`, `impl`, `fn`, or an open type with a waiting question of the `Fn` family | *Open* if everything that the place asks is read and none of it is of the `Fn` family. *Withheld* if something there is not read. The cause is **that** thing: "bound of `each` in package `x`", never just "closure" |
| **C4** | **Result:** the type of the code and of each `return`, converted to what is asked | As for the end of a function | The unknown type that is left, with its cause |
| **C5** | **Kind** as asked by the place. If it asks for several: `Fn` before `FnMut` before `FnOnce` | All bounds at the place are read | If none is of the `Fn` family: from C7, at the end. If one is not read: open for good |
| **C6** | **Questions about a closure.** `FnOnce` and its result: at once. `Fn`, `FnMut`: once the kind is known. `Clone`, `Copy` and the auto traits: once the captures are known. All others: as for any type, by impls | – | "Waits for the kind" or "waits for the captures" |
| **C7** | **Captures** by rows 10 and 11, after all types are final | The type of each captured value is known as far as "is it `Copy`?" needs, and no macro in the closure is left unexpanded | Captures and kind (unless asked) are open, with the name of the variable |
| **C8** | **A function as a value** keeps which function it is. It becomes a pointer by row 9 | The name leads to one item | The cause of the name |
| **C9** | **An async block** has `Future` with the type of its code as result. The place hands nothing in | The code of the block | The cause inside of it. `Send` and `Sync` stay open: they need to know what is kept across each `.await` |

**Consequence or choice?** That `FnMut(A) -> B` holds for the closure is a condition of the code. So "its parameter is `A`" is a consequence, and may be used whenever ploke finds it, also late. What `x.run()` means is a choice, made when the closure is read. If `A` becomes known only later, the call is asked again by the late round (R9).

**Two bounds of the `Fn` family, one unread.** `F: Unread + Fn(u8)`: the parameter is certain, since one closure cannot have two signatures. The kind is not: `Unread` could ask for more.

**No rule here is about one name.** The six methods in section 1 are the most frequent ones, but only their signatures count.

**What it says for calls:** `f()` with a closure or function as the type of `f` leads to that code and to nothing else. With `F`, `dyn Fn` or a pointer it leads to several; that is boxes G2 and G4.

## 5. Form

```rust
// in the table of types (`impls/table.rs`), beside `Item`, `Reference`, ..
Kind::Closure(ExprId)  // parts: parameters of the function around it, kind, captures, result, inputs
Kind::Named(ItemKey)   // parts: type arguments. Its signature is asked for when needed
Kind::Async(ExprId)    // parts: parameters of the function around it, captures, result
```
- **The kind is a part like a type**: an unknown first, then one of three marks. rustc does the same with `i8`, `i16`, `i32` (`from_closure_kind`). So filling, withholding and undoing need no second mechanism, and a question that waits for the kind waits as all others do.
- The captures are one part, a tuple, unknown until the end.
- **Which places are captured** (`self.lamp`, by borrow) goes into a list beside the types of the body, one for each closure. Drops (box F5) read it.
- The trait solver gets the same three forms in `Ty`, next to `Ty::Function`, which stays for pointers.

**As built:** closures, functions and async blocks are one form, `Kind::Code(CodeId)` and `Ty::Code`, since they answer the same questions. `CodeId` says which one it is, and of an async block also whether there can be an `.await` in it. Its parts are the arguments (of a closure: kind and captures; of an async block: captures; of a function: what it is used with), the result and the inputs. Captures are found in `bodies/types/captures.rs`, whose functions have the names of those in rustc's `upvar.rs` and `expr_use_visitor.rs`.

**Order in one body:** names; signatures of what is called; the code, with closures last in each call; late round; numbers to `i32`; casts; **captures and kinds, inner closures first; waiting questions again**; then what nobody wrote (operators, drops).

**After an edit.** All this belongs to one body and is worked out again with it. Nothing outside names a closure of another body, except behind `-> impl Fn(A)`. From there only the written bounds are seen, and `Send` and `Sync`. Those two stay open with the cause "the type behind `impl`" until box C5 follows them.

## 6. Alternatives

1. **A closure is just `fn(A) -> B`.** Little work, and enough for D11. It loses: which code runs at `f()`; that two closures differ; `Clone` and `Send` would be "yes" where rustc says "no". The last is a wrong answer, not an open one.
2. **Signature, kind and captures in a list beside the types; the type is only the number of the closure.** Smaller types. It loses because answers of the trait solver are kept by their question. The same question would mean something else once the signature is known, so old answers would be wrong.
3. **All parameters are open, and are found by what the code does with them.** No bounds needed. It loses: `x.run()` needs the type at once. rustc refuses that as well; tried: `let f = |x| x.len(); f("a")` does not compile.
4. **The kind from a look at the text** (`move`, an assignment inside). Right in most cases, but whether `let m = n;` moves depends on `Copy`. And if the place asks for a kind, the text says nothing.
5. **Captures counted too large: the whole variable, not `a.b`.** Fine for drops, since it can only add some ([design-runs-of-types](design-runs-of-types.md)). Wrong for `Clone` and `Send`, where a larger capture turns "yes" into "no". So C7 takes the exact places.

## 7. What it must never do

- Hand a type into a closure that rustc would not have at that moment. Example: what the place asks of an async block (row 12).
- Answer "not `Fn`" or "not `Clone`" while the kind or a capture is open. That rules out an impl.
- Call the captures complete if the closure has a macro call that is not expanded, or code that is not read.
- Replace the cause by the word "closure". Today 122,731 expressions say only that, and nobody can tell what to repair.

**Stays open:** async closures (27 in our code). Their result borrows from the closure itself, and `AsyncFn` has rules of its own ([dev guide](https://rustc-dev-guide.rust-lang.org/coroutine-closures.html)). `Send` of async blocks (C9). Generators, which are not stable. Bounds that differ only in lifetimes, as everywhere (box C3).

## 8. Steps

The judge of all steps is `compare-rustc --types` on 13 packages. rustc prints a closure's type with kind, signature and captures; ploke's reader keeps only which closure it is, so steps 1 and 4 widen it. **Wrong answers and contradictions stay 0** in each step. `--bodies` and `--between` judge the method calls.

| | Step | Boxes | First test, which fails today |
|---|---|---|---|
| 1 | The type of a closure; parameters from the place (C1 to C3, C5); its result (C4) | D11, part of D12 | `fn each<F: Fn(&Shell)>(f: F)`, `each(\|x\| x.run())`: `run` is that of `Shell` |
| 2 | Questions about closures (C6), a call `f()` | D12 | `it.map(\|x\| x.name()).next().unwrap().len()`, and the same with the closure in a variable |
| 3 | Functions as values (C8) | D14 | `it.map(String::from).next().unwrap().len()`, and `if c { a } else { b }` is a pointer |
| 4 | Captures and kinds (C7), checked against rustc for each closure | D13 | A closure that moves a `String` is not `Fn`; one that moves a `u8` is |
| 5 | Async blocks (C9) | D15 | `async { 1u8 }.await` is `u8`; the program of row 12 leaves `x` open |

The 25 programs of section 3 become tests, each with its step. Those that rustc refuses are kept as notes for the rule, not as tests: ploke reads code that compiles. The program of row 12 is one of these, so step 5 has no test that only that rule passes.

**What each step needs from others:** 1 and 2 need the signatures of `std` (B2) for the large gain, and those of other packages (B4) for the rest. A closure with several ends needs D5 (section 8 of design-inference) where one of them is not known yet. For functions of our own, step 1 needs nothing.

After step 1 I measure again before going on. **I do not know how many of the 22,234 calls will be closed**, since behind the closure a second link can be missing.

## 9. Cost

**Measured on 1 Jan, steps 1 to 3 together,** on one state of the source, with the records of all packages: 69.2 s and 1,820 MB, against 69.0 s and 1,821 MB without them. So there is no cost that can be seen. Complete method calls: 208,503 of 244,971 (85.1%), against 187,842 of 244,850 (76.7%).

**Steps 4 and 5 (captures and `async` blocks), measured on 1 Jan:** 66.4 s and 1,826 MB, so again no cost that can be seen. Complete method calls: 209,569 of 245,763 (85.3%).

What was guessed before:
- **Memory:** about 2 MB for all of ploke: 22,383 closures with some 80 bytes each. One body holds only its own.
- **Time:** 122,731 more expressions with a type are 5% of all. More may come from the trait solver: each closure has a type of its own, so no two share a kept answer. I expect 1 to 3 s more with one thread, for one pass over all code, which takes 60 s today.
- **Captures** go over the code of each closure once more: small.
- If step 1 costs more than a tenth of the types step, or 100 MB, it stops for a report.

## 10. To decide by the owner

Nothing. The rules are rustc's, and no new rows are stored. What a check does with a closure that is handed to outside code is box G4.
