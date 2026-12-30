# Design: the type of each expression

2026-12-30, branch `wren/m-calls`. The step after [design-call-graph](design-call-graph.md). Operators, `Drop` and what is handed to code outside
are [design-runs-of-types](design-runs-of-types.md) (lane `runs`), signatures of `std` are lane `std`, macro calls in code lane `bodymacros`.

**What it is for:** `x.name()` is 144,289 of ploke's 153,457 calls that nobody can tell. Which method it is follows from the type of `x`.

## The rule

rustc has two kinds of types while it works on a body: known, and *not known yet*. ploke needs a third: **withheld**, where rustc knows the type at this
place and ploke does not, with the cause. It comes from a macro call, a function whose signature is not read, or a trait question that ends in a doubt.

Without that difference, ploke is wrong without a sign:

```rust
let n = 1;          // some integer
other::send(n);     // the signature is not known here: it can ask for a `u64`
let mut v = Vec::new();
v.push(make!());    // a `&str`
v.push(&name);      // rustc turns this `&String` into `&str`. It does not make `v` a `Vec<&String>`
```

If the macro call were "not known yet", `v` would get its type from the last line, and `n` would become `i32` at the end. So:
- **What touches a withheld type becomes withheld:** every unknown in a value that goes to a place of unknown type, and every unknown that a stuck question is about.
- **A withheld type still learns** where two types have to be *equal*, such as the `T` in two `Vec<T>`. It learns nothing where rustc may convert.
- **Only an unknown that is not withheld becomes `i32` or `f64`** at the end. If one is left that is neither a number nor withheld, ploke lost something. That is a gap
  of its own kind, counted as a fault, since rustc does not leave any.
- **Two types that cannot be equal** are a fault as well: the code compiles. It is a gap, and both are withheld from then on. These two numbers are a judge that needs no rustc.

rust-analyzer has one type `{unknown}` that fits everything (`TyKind::Error`), which is right for an editor. A wrong guess there is a bad hint, here a hidden door.

## How it goes

One body at a time, outside in and back, as `rustc_hir_typeck` does. Of other items only the signature is read, so bodies go in parallel and an edit in one changes
no other.

1. **Names first.** The walk with scopes that exists now also notes for each path where it ends, for each written type what it is, and for each `x.name()` the traits in
   scope. After that no step looks at scopes, so there is one lookup of names.
2. **Expressions**, each with what the place expects: nothing, a hint, or a type that it is converted to. Places that convert are those of rustc: `let` with a type, arguments, fields, `return`,
   the arms of `if` and `match`, elements of an array.
3. **Calls.** The signature with an unknown for each parameter; what the place expects of the result is a hint for the arguments; then the arguments, closures last.
4. **`x.name()`.** The type of `x` has to be known here, so the open questions are tried once more. Then `Impls::method`, and the method is taken with its
   signature into the unknowns of the body.
5. **Closures** get their parameters from what the place asks (`F: Fn(A) -> B`).
6. **Trait questions** (`T: Into<U>`) wait in a list until they can be answered.
7. **At the end:** the list once more, numbers, then each type is written out. Places that are written to (`&mut x[i]`) are found last, since only then all methods are known.

**What comes out**, by `ExprId`: `Answer<Ty, BodyCause>`, which is `AtLeast` with holes (`Vec<_>`) and the causes; what the compiler puts before the value (`Adjust`), and the type
after that; whether a place is written to; what `?` returns from. The same for local names and patterns. For each call the method, or why not. `x.name()` then has the cause why
`x` has no type, not "needs types".

**The parts**
- `resolve/impls/context.rs`: the unknowns of one body on top of the `Solver` that is there, with the list of open questions. The solver learns the new kinds of types.
- `bodies/types.rs` and files below it: expressions, patterns, conversions, calls.
- New in `Ty`: `Number(kind, n)`, "some integer" and "some float", so `x + 1` is settled before the end; and `Callable`, a closure or a named function with its signature. A call of a local
  `f` then leads to the function that it holds. Two different ones are equal only as a `fn` pointer, as in rustc.

## How others do it

| | rustc | rust-analyzer |
|---|---|---|
| Whole body | `rustc_hir_typeck/src/lib.rs`, `typeck_with_inspect` | `hir-ty/src/infer.rs`, `infer_query` |
| Unknowns, open questions | `rustc_infer`, `FulfillmentContext` | `infer/unify.rs`, `InferenceTable` |
| Expected types | `expectation.rs`, `check_expr_with_expectation` | `infer.rs`, `Expectation` |
| Arguments | `fn_ctxt/checks.rs`, `check_argument_types`: twice, closures in the second round | `infer/expr.rs`, `check_call_arguments` |
| Conversions | `coercion.rs`, `Coerce`, `CoerceMany` | `infer/coerce.rs` |
| Methods | `method/probe.rs`, then `method/confirm.rs` | `method_resolution.rs` |
| Closures | `closure.rs`, `deduce_closure_signature` | `infer/closure.rs` |
| Places written to | `place_op.rs`, `convert_place_derefs_to_mutable` | `infer/mutability.rs` |
| End | `fallback.rs`, `writeback.rs` | `InferenceContext::resolve_all` |
| Result | `TypeckResults`: tables by expression | `InferenceResult`: the same |

## Other ways, and why not

1. **From the inside out, without unknowns:** the type of an expression from that of its parts. A third of the code, and no order to keep. But `Vec::new()`, `None`, `collect()`, `parse()`, `into()` and
   every parameter of a closure get their type from what comes later or stands around. Each of these would be a gap that this form can never close (point 4 of the corrected goal).
2. **All conditions of a body first, then one solver over all of them**, in any order. That is simpler to prove. But rustc's rules depend on order: whether a value is converted, and which method is meant, is decided by what is known
   *at that place*. Rust has no meaning without the order, so the solver would have to bring it back.
3. **Types over all code at once** (the *free* design). An edit anywhere changes everything, and it gives nothing more: rustc does not look into other bodies either, except for `impl Trait`, whose hidden type is a question of its own.

## Hard cases

| Case | What happens |
|---|---|
| A block that ends in `panic!();` | Its type is `()` or `!`, and only the macro says which. It says nothing about the other arms. Withheld if nothing else decides |
| `impl Trait` as the result | Outside only the bounds are known. In its own body it is an unknown with these bounds |
| `async` | The body gives the inner type. `return` and `?` belong to the nearest function, closure or `async` block |
| `match &x { Some(y) => .. }` | `y` is a reference: the rule for binding of `pat.rs` |
| `a \| b` in a pattern | A name in both is one name |
| Functions and types in code | A function is a body of its own. A type in code has no node: withheld with that cause, counted, and decided by the number |
| Several targets | Types are worked out for each. If they differ, both answers are kept, as for names |
| Types of other packages | Withheld where a member is asked of them. Members of the workspace come with one `Impls` over several packages, which can do that already |

## How it is judged

1. Small bodies, one for each rule and each hard case, with the type of each expression as `rustc -Zunpretty=thir-tree` says it. A gap in them is written as a gap, and the test fails when it is closed.
2. `compare-rustc --types` on the 13 packages: each expression of ploke against rustc by place. Wrong has to be 0. `--bodies` has rustc's method for each `x.name()` already.
3. The two faults above, counted on ploke itself.
4. **Stop rule**, from the independent design: more than 60 microseconds for each expression, or more than 5% of the method calls open for a cause that no other lane takes away: stop and decide.
