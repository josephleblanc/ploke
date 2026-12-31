# Review: design-type-ids.md

Code read at `926048849` (`wren/m-all`). What ploke does is **read, not run**. rustc is 1.101.0; programs are in `reviews/work-macros/t/`.

## 1. In short

- The recipe for an ID is sound: content, owner and file, written field by field. I found no two *written* types that share an ID by mistake.
- **The ID is then used for something it cannot say.** It says what is written. For `impl Trait`, trait resolution takes it as the type itself. In Rust, two `impl Show` with the same words are two types, and one `-> impl Show` is another type for each generic argument.
- So ploke can take two different types for one, and choose the wrong method without a gap (finding 1). That is a possible wrong "clear". The IDs need not change for the repair.
- The page still promises a check in `intern` that was dropped on purpose.

## 2. Findings

### 1. Two different `impl Trait` types count as one (kind 1)

**What is wrong.** `resolve/impls/lower.rs:465-471` makes `Ty::Opaque(OpaqueId::Written(type ID), bounds)`. Equality is `a == b` on that ID alone (`solve.rs:515`, `methods.rs:626`). Two things are lost: *which* `impl Trait` of the signature it is, and *for which generic arguments*.

**All cases use these lines** (`t/ty/two.rs`, `t/ty/gen.rs`):
```rust
struct Pair<A, B>(A, B);
impl<T> Pair<T, T> { fn go(&self) { /* tame */ } }          // only if both types are the same
trait Go { fn go(&self); }
impl<A, B> Go for Pair<A, B> { fn go(&self) { /* danger */ } }
```

| | Code | rustc runs | ploke, as read |
|---|---|---|---|
| a | `fn f(a: impl Show, b: impl Show) { Pair(a, b).go() }` | danger | tame: one ID for both |
| b | `fn r() -> (impl Show, impl Show)`, then `Pair(x, y).go()` | danger | tame: one ID for both |
| c | `fn turn<T: Show>(t: T) -> impl Show`, then `Pair(turn(1u8), turn(2u16)).go()` | danger | tame: the arguments are not compared |
| d | `async fn later<T>(t: T) -> T`, then `Pair(later(1u8), later(2u16)).go()` | danger | tame: `OpaqueId::Async(function)`, the same |

With the same argument twice, `turn(1u8)` and `turn(2u8)`, rustc runs the tame one. So "always different" would be wrong too.
c and d do not come from the type ID, but from the same thought: a place in the source is taken for a type.

**Two more consequences of the same ID:**
- `ask.rs:204` (`without_hidden`) puts *one* open type for all equal `impl Show` of a result. For `r` above, whose code gives `(1u8, 2u16)`, the body is then told that `u8` and `u16` are the same (kind 2 or 3).
- `methods.rs:76, 746`: an `impl Show` is taken as a parameter if its ID is among those of the parameters. In `fn h(a: impl Show) -> impl Show` the result has the ID of the parameter (kind 2; I found no case with a wrong call).

**It was seen once and repaired in one place.** `scheme.rs:80` says "`x: impl Shape, y: impl Shape` are two types, and the same is written", and gives each its own variable. That is for the *caller* of `f`. The body of `f`, and what a function gives back, were not done.
**How sure.** rustc ran a to d; ploke read in the code. A test in ploke for each of the four is the next step, before a repair.
**Rule.** *A type ID says what is written. What it means needs the place, and what it is needs the arguments too.* rustc has exactly these: each `impl Trait` gets its own definition (`rustc_resolve/src/def_collector.rs:437-464`), and the type is that definition with its generic arguments (`ty::Opaque { def_id }` with `args`, `rustc_type_ir`). For ploke: `OpaqueId` = owner + number of the `impl Trait` in the signature, and `Ty::Opaque` gets the list of arguments, compared as those of a struct are. An `impl Trait` in a parameter becomes a parameter of the function, as in rustc. Then `arguments_of` and the special case in `scheme.rs` are not needed.
rust-analyzer does the same: owner and number (`ImplTraitId::ReturnTypeImplTrait(owner, idx)`, `hir-ty/src/lower.rs`).

### 2. Made and written paths with the same words share an ID (kind 1 or 2, from the review of macros)

A `$crate::X` of `tool` 1 is stored as `::tool::X`. If the same owner also has a written `::tool::X`, which is `tool` 2, both have one ID and one link. The ID is not the cause; the package is lost before (finding 1 of `design-macros.md`). But the repair there has to reach the path in `NamedType`: **if the package is only kept beside the path and not hashed, `intern` drops the second type without a word.** The same holds for `::a::T` made by a macro of edition 2015 (finding 3 there).
**How sure.** The two versions: rustc ran it. The shared ID: argument from the recipe.

### 3. Nothing would notice a mistake of this kind (a claim that is not true)

`intern` (`nodes/ids/internal/mod.rs:526`) keeps the first node of an ID and does not compare. Line 9 gives a good reason: two contents cannot give the same bytes. Then sections 4, 6 and 7 still count on the check. What is missing after that decision: the next field that matters and is not in the shape (as in finding 2) is lost silently. A comparison in debug builds and in the run over all packages costs nothing for users.

### Looked for and not found

| Case | Result |
|---|---|
| One type with two IDs: `(T)`/`T`, `A<{1+2}>`/`A<3>`, names of `fn` parameters | By design. Lowering removes parentheses. Consts are compared by value if both are literals and are a doubt otherwise |
| `_` in two places | In bodies each is a new unknown. Right |
| Unknown types with the same cause | Each gets its own number in a body. Right |
| `A<N>`: type or const | Decided in lowering, as in rustc |
| `for<'a>`, elided lifetimes | Not told apart by the ID. No method depends on it |
| `fn(A, B)` / `fn(A) -> B`, `Item: X` / `Item = impl X` | Told apart by tags and counts |
| `Self` or `T` in another owner | The owner is in the ID |
| An edit in one item | Only the IDs of that owner change |

## 3. Contradictions

| Here | There |
|---|---|
| Line 9: no error for "the same ID with other content" | Line 83 "is an error, not a dropped node"; line 151 "must never appear"; line 155 "The check in `intern` reports one". The code follows line 9 |
| Section 7: "Collisions: none by construction" | `design-type-ids-wren.md:27` names the limit: "two `impl Tr` parameters are different types. Their key is the `type_use` row plus the path down." This page lost that sentence, and `OpaqueId` was built without that key. **The most important one** |
| `ty.rs`, on `OpaqueId`: "The one place that makes this type" | Not true for `Written`: one ID for several places |
| Line 10: const text is that of `to_token_stream().to_string()` | Line 84 "hashed token by token"; and line 59 turns down source text because it "depends on how `proc-macro2` prints". Decided, and guarded by a test, but the old text stands |
| Line 11: `Polarity` has no `Negative` | Line 97 |
| Line 12: lifetime bounds are stored | Line 122: they "stay out" |

As with the page on macros: the corrections stand at the top, and the text below is the older design.

## 4. Departures from rustc

Section 2 of the page is "from memory". I checked it: what it says is right. It has no row for `impl Trait`, and that is the one that mattered.

| What | rustc | ploke | Chosen? Why | Gain | Cost | Verdict |
|---|---|---|---|---|---|---|
| ID of a written type | Owner and position (HIR ID) | Owner and content | Chosen: a new parameter must not change the later IDs | An edit rewrites few rows | Place is not in it: whoever needs it must bring it | keep |
| `impl Trait` | Own definition (`create_def`), with arguments | The type ID, no arguments | Happened | None | Finding 1 | **change** |
| What an `async fn` gives | A type with the arguments of the function | The function only | Happened | None | Finding 1 d | **change**, with the row above |
| Equal types | Interned once for the whole crate (`ty::Ty`) | Once for each owner; compared later by `Ty` | Chosen: files are read alone | Parallel | More rows; a second form of types for resolution | keep |
| Lifetimes | Resolved to their binder | Name as text | Chosen | Simple | None for "which method" | keep |
| Value of a const | Evaluated | Text; a doubt if not literal | Chosen | No evaluation | Some calls stay open | keep |
| Parentheses | Gone in HIR | Kept | Chosen: stores what is written | Faithful text | One more ID | keep |
| Hash that lasts | `HashStable` | Own bytes, version in front | Chosen | No dependence on `Hash` | None | keep |
| Same ID, other content | Cannot happen (position) | Not checked | Chosen | A little time | Finding 3 | unclear: check it in debug builds |

**A simpler design?** Position in place of content would have avoided finding 1 a and b, but not c and d, and would make each edit larger. I agree with the choice.

## 5. Sources

**In full:** the page; Reference `types.md` and all chapters of `types/`; dev guide `ty.md`, `ast-validation.md`, `name-resolution.md`; ploke `ploke-core/src/type_id_input.rs`, `parser/type_nodes/{mod, arguments, bounds}.rs`, `parser/types.rs`, `nodes/ids/internal/{type_ids, type_shapes}.rs`, `visitor/type_processing.rs`.
**Only these parts:** `design-type-ids-wren.md`, `review-type-ids.md` (first lines and searched); rustc `def_collector.rs` (430-480), `rustc_ast_lowering/src/lib.rs`, `rustc_type_ir/src/{ty_kind, relate}.rs` (searched); rust-analyzer `hir-def/src/expr_store/lower.rs`, `hir-ty/src/lower.rs` (searched); ploke `resolve/impls/{lower, solve, scheme, methods, ask, ty, table, values}.rs`, `bodies/types/infer.rs` (the parts on hidden and unknown types).
**Not read:** rustc `rustc_hir_analysis` (lowering of types), `HashStable`; dev guide on opaque types (searched only); ploke `type_families.rs`, `type_round_trip.rs`, `type_processing_syn1.rs`.
