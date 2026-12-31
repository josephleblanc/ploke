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
- **Two types that cannot be equal** are a fault as well: rustc took the code, so ploke is wrong somewhere, and nobody knows where. All types of the body are withheld. It is counted apart from the gaps, and
  `compare-rustc --types` lists each one with `fault`. These two numbers are a judge that needs no rustc.
- **What never ends has two forms**, as in rustc: `return` and `{ f(); return; }` have the type `!`, and `{ return }` is of any type that is needed there. So the second one is an unknown, and it never
  hides the other arms of an `if` or `match`.
- **A bound in the code does not say what an unknown is.** With `F: FnOnce()` in scope, `?X: FnOnce()` does not make `?X` an `F`, and neither does the question for `<?X as FnOnce<()>>::Output`.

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

**Where it stands** (2026-12-30, the first step, which has no unknowns yet; each package read alone): 0 of 68,418 expressions and names of the 13 packages have another type than in rustc, 4 are faults.
In the first comparison it was 156. The unknowns in a body are the step of lane `runs`.

**Open: time.** The step makes an edit of one line in ploke slower: 4.7 s for `ploke-core` (2.9 before) and 6.1 s for `ploke-tui` (4.3 before), and the first index 32 s (27 before), with 2.8 GB at most (2.2 before). Not worked on yet, since the unknowns
change this part again. Where the time goes now:

- First index, 32 s: parsing 11.6; resolving and comparing 11.8, of that types and names in bodies 4.1, their rows 2.4, impls and signatures 1.3; links between packages 4.0, of that code 2.9; the rest is the search index and the like.
- One line in `ploke-core`, 4.7 s: links between packages 4.4, since 22 packages are linked again, of that code 2.8; everything else in the package 0.3.
- One line in `ploke-tui`, 6.1 s: resolving and comparing 2.4, of that types and names in bodies 0.4; links of 8 packages 2.6, of that code 1.7; parsing 1.1.

## Several packages in one run (A)

Types of one package need signatures of those below it. In a full index all packages are read first, then names are linked between them, then bodies get types with
`Member::impls_with(others)`. Bodies only read, so nothing waits for anything else.

**What a rescan has to find out.** An edit in package B can change types in each package above it, `B` → `C` → `D`, also if only `C` names `B`: a value of a type of `B` can come through `C`.
A change inside a body never does. So each package has a hash of its *interface*, and a package is read again if one below it has another hash than the one that its rows were made with.

- **In the hash:** items with name, module, visibility and what `pub use` passes on; signatures, bounds, generic parameters; fields and variants with their types, private ones too, since
  `Drop` and `Send` depend on them; impls with their headers, associated types and the names and signatures of their items; attributes that change one of these (`repr`, `must_use` does not); values of
  constants that stand in types; macros that others can call, with their text; features and dependencies; every macro call that is not expanded, since it can make an impl; and where the names of its own
  signatures lead in other packages.
- **Not in it:** bodies, comments, documentation, places in the file, tests and programs of the package.
- **It does not contain the hash of the packages below.** Signatures are written out in Rust, so a change in `B` cannot change the signatures of `C`. The one exception is what is behind `impl Trait`, whose
  `Send` rustc takes from the body; ploke answers "hidden" there and never looks.

**How a missing part is noticed.** The others are not handed over as a graph but as a value `Interface`, and there is no way from it to bodies or places. The hash is taken from this value. It is made by
patterns without `..`, so a new field in a node does not compile until someone says on which side it belongs (as columns are done today). The test: for each kind of edit, in and out of the list, a rescan
gives the same rows as a full index.

**What it costs**, measured 2026-12-30 with a release build on 4 cores, 19 members of ploke, without the record of `std`:

| | Time | Of that |
|---|---|---|
| Read all 19 members | 15.5 s | `ploke-eval` 2.8, `ploke-tui` 2.0, `syn_parser` 1.6 |
| Signatures and impls of all (`Member::read`) | 0.35 s | this is all that A adds before bodies start |
| Names and types in all bodies | about 9 s | `ploke-eval` 4.5, `syn_parser` 1.8, `ploke-tui` 0.7 |
| One line in a body of `ploke-core` | 0.3 s | only `ploke-core`, as today |
| A signature in `ploke-core`, all packages above it again | **about 22 s** | 15 packages: reading 14, bodies 8. Today 0.3 s and the links |

Memory: the graphs of all members are 681 MB, 387 of these are code. All are in memory at the start of a full index today, so A needs no more there.

**So the signature edit is the problem, not the full index.** Three ways, which add up. The third is decided (2026-12-30), and lane `std` brings the form. The first two are for the owner to choose from:

1. **Do not wait for it.** The edited package is ready after 0.3 s. Packages above it get the cause "a signature below has changed" on their open calls and are read again in the background, first those that name the changed item.
   A check for the loop waits for all of them.
2. **Fewer packages.** Half of the 156 public names of `ploke-core` stand in at most two other packages, one in nine in ten or more (counted by text). A user has to be read again only if one of its bodies asked something that has another answer now:
   the signature of an item, the items called `name`, the impls of a trait for a type. Those are the questions of rustc and rust-analyzer. The set of questions of a package is small enough to be stored as hashes.
3. **Interfaces as records.** A rescan of `ploke-tui` needs the interfaces of the 12 packages below it. Reading these again costs 8 s, even for an edit in a body. So they have to be kept: as graphs in memory (294 MB for ploke) or as
   records in the form that `std` has (6 MB for all of `std`, loaded in 41 ms).

Point 3 decides the form: a member needs a stored interface as much as a package outside does. Then A and B are the same value from two sources, and what A adds is only that it can be used in the run that makes it.


**How a package that is not current is told.** Each package stores the fingerprint of its own interface, and for each package that its types were worked out with, the fingerprint that it had then
(`typed_with { namespace, package => fingerprint }`). It is current if all of them are equal to those of now. A flag "not current" would have to be set by each way in which a package can change: rescan, removal, other features, another version.
One that forgets it would be silent. A package that is gone has no equal, so it counts by itself.

What a package that is not current says is **not known**, and not "at least": if `make()` returns another type now, `make().glow()` is another function. That holds for each answer that comes from a type. What follows from
names alone stays. Bodies are read through one function in `ploke-db`, which puts this gap in, so nobody can read them without it. The test: another return type in `B`, `A` is not worked out again, and `check-reach` does not say "clear" for the caller in `A`.

**What is built** (2026-12-31), and where it differs from the above:

- `Together` (`ploke-transform/src/transform/typed.rs`) reads the signatures of all packages of a run, links them in a small database of its own with the same code as the stored rows, and hands
  each package the others that it depends on, also through others. A package alone skips this.
- A target in another member has a column of its own in `body`, `in_members`, and counts in `body_user` as any other. The table `signatures` has the fingerprint of each package, `typed_with` those that were used.
- The fingerprint is taken from the **rows** of a package, without the few tables and columns that are listed as not visible to others (`replace_crate/sign.rs`), and from what impls inside its code can add. A new column counts until someone
  lists it. It is wider than the list above: documentation of an item is out, but a private function that is new changes it. That costs a rescan, never a wrong answer.
- In a package that is not current, methods, associated constants, operators and everything of `std` that a value led to are unknown (`OldTypes` in `ploke-db/src/code_uses.rs`).
- **A member that is read alone, as after an edit, has open types** where a value comes from another member, with the cause "type of another package". Only the full index has them, until interfaces are records (point 3).
- **What others get of a package.** Not what it has only for its tests: Cargo builds a library without them for all others. So such impls and macro calls count in the package itself and nowhere else.
- **A macro call that is not expanded** can make an impl only of a type or trait of the package that it stands in (E0116, E0117). So it opens questions about these, and no others. Before that rule, one `lazy_static!` in the tests of
  `ploke-llm` put a doubt on 116,000 calls in the packages above.

**How others do it.** rustc has both forms. Between crates it is one hash for the whole crate: `rustc_middle::hir::map::crate_hash`, which now hashes the metadata that others read and no longer all bodies
(`-Zmetadata-crate-hash`; `legacy_crate_hash` is the old way). Inside a crate each question is a node (`fn_sig`, `type_of`, `trait_impls_of`), and a body is checked again only if the answer to one
that it asked has changed. rust-analyzer has only the second form, over all crates: `ItemTree` (`hir-def/src/item_tree.rs`, "invalidation barrier") leaves bodies out, `FunctionSignature::of`,
`ImplSignature::of` (`signatures.rs`) and `TraitImpls::for_crate` (`hir-ty/src/method_resolution.rs`) are the questions, and `infer_query` runs again if one of them has another answer.
