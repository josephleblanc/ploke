# Design: which impls apply to a type

Task 6 in [RUN.md](RUN.md), 2026-12-30, lane `traits`. The [call graph](design-call-graph.md) uses it. Built: links for `T::Out` (`resolve/assoc_types.rs`), and in `resolve/impls` the conditions and the method lookup. The part "State and results" is current; the design below it is as planned, with what became different marked.

## State and results, 2026-12-30

Steps 2, 5 and 6 are built, step 7 for members of the workspace, for `std` and other packages that have a record, and for auto traits. No impl is stored and no ID changed. The types of expressions and the stored calls use it. It is measured on 13 packages.

**Conditions**, as rustc solves them: bounds before impls, the parameters of an impl as unknowns, several fitting impls decided by their conditions, a circle is "yes" for auto traits and "no" otherwise. For `std` its record is asked if there is one ([design-std.md](design-std.md)), and otherwise a table written by hand, `std_items.rs`, with a mark `#[partial]` where it does not have everything. rustc 1.101 judges it.

`cargo xtask compare-rustc --impls` asks "has this type this trait" for the types and traits of each package, at most 3,000 times for each. ploke's answer becomes a constant in a copy of the package that only compiles if the answer is right.

| | yes | no | undecided | wrong | refused by rustc, left out |
|---|---|---|---|---|---|
| 13 packages | 3,631 | 20,096 | 2,438 (9%) | 0 | 8,436 |
| `std` alone | 1,468 | 4,313 | 4,682 (45%) | 0 | 3,037 |

Of the 2,438, 1,416 are in `reqwest`, where one macro of another package (`doctest!`) is not expanded and could make an impl. With a table of the language's own traits only, 71% were undecided on 12 packages; that count includes the questions that rustc refuses.

`cargo xtask compare-rustc --methods` asks `x.name()` for each type, also behind `&`, `&mut`, `Box`, `Rc` and in `Vec`, with names from the package and `std`. A call with 40 arguments makes rustc say where the method is that it takes.

| 13 packages | |
|---|---|
| a method of the package, the right one | 3,244 |
| not one of the package, right | 4,357 |
| no such method, right | 10,298 |
| not sure (22%), and what rustc takes was seen first | 2,744 |
| not sure, and it was not, or rustc refuses the call | 2,305 |
| **wrong** | **0** |
| left out: refused for another reason, such as a private type | 10,066 |

**What this does not show.** The questions are made up from types and names; they are not the calls in the code, so 22% is not the share of ploke's calls. It checks which method is named, for types without parameters. It does not check which impl runs, `reach`, the names in `Outside`, or what a call gives: for these there are only the tests.
Methods under `#[cfg(test)]` are left out, since rustc's library does not have them. Since then, what only a build of the tests has makes no impl in the library.

**Why not sure**, methods, of 5,049:

| Cause | Questions |
|---|---|
| a name in scope from another package that may be a trait with such a method | 2,180 |
| `std` has more than the table | 1,416 |
| a macro call that is not expanded | 1,129 |
| types and traits of other packages | 324 |

So the source of `std` can settle at most 1,416 of 22,948 questions (6%), and the signatures of dependencies about 2,500 (11%). The table can also grow without the source, with rustc as the judge.

**Assumed**, each a way in which an answer can be wrong:
- An attribute or derive that is not expanded can make any impl, unless `KnownMacro` in `ploke-mbe` has a line for it: see R28 in [protection-gaps](../2026-12-30_protection-gaps.md). What an item under such an attribute says is open for everything outside of it (`Links::changed`), unless the line says that the macro keeps the signature, as `instrument` does (`KnownMacro::keeps_signature`).
- A package that re-exports a trait of `std` can give it another name. An impl of a trait that nobody has read is a doubt where its items and its `unsafe` allow it to be the one that is asked for.
- Lifetimes count only where something has to hold for every lifetime (`F: Fn(&u8)`, `for<'a> T: Shape<'a>`): what cannot be seen there is a doubt. Elsewhere they do not: `&'a T: Any` is "yes" though it needs `'static`. rustc takes the impl there too, and refuses the program later. See [design-traits-across-packages.md](design-traits-across-packages.md).
- Impls inside of code have no node. `in_code.rs` reads where they are, and what they can change is a doubt.
- `std` is that of rustc 1.101. A newer one can have more impls.
- `std_items.rs` has every `Deref` of the types in it. rustc is asked for each of them; seven were missing when that was first checked.

**Speed**, release: 10 to 166 us for each method question, 40 on average. Making the index is too slow to switch on as it is:

| | Targets | Names again | All indexes |
|---|---|---|---|
| `petgraph` | 52 | 25 ms | 469 ms |
| `tokio` | 170 | 22 ms | 260 ms |
| `syn` | 30 | 55 ms | 226 ms |
| `ploke-eval` | 4 | 152 ms | 259 ms |
| `ploke-db` | 11 | 16 ms | 46 ms |

Each target (test, bench, example) gets an index of its own that has the impls of the library again. The library's part can be shared, and the names were already looked up when the package was parsed.

**Cost of a table.** Two rows for each impl. With the 150 bytes that Cozo needs for a row that is about 3 MB for the 9,809 impls of `ploke-eval`; this is an estimate, writing it was not measured. A table would save making the index only where the parsed package is not in memory. None is proposed: sharing the library's part comes first.

## Questions and how exact the answers can be

| Question | Answer | Where it has to say "not known" |
|---|---|---|
| Which impls has `Lamp`? | Written, from derives, and blanket ones such as `impl<T: Shine> Show for T`. Each with "always", "only for `T` = `u8`", or "if `T: Shine`" | A header with `T::Out`, a name without a link or a macro call; macro calls that are not expanded; blanket impls of packages that are not read, `std` first |
| Which method is `x.foo()`? | One method and the way to it (`&`, `*`, `Deref`), once the type of `x` is known | A step of the lookup in which a doubtful candidate is named `foo`. Later steps do not count then |
| What breaks if I edit this trait? | All its impls, the bounds and `dyn` that name it, its subtraits. Item by item: a new method without a body breaks every impl, a new default only those with a method of that name in reach | Impls in packages that use this one, if the trait is `pub`. The list is complete only for a closed workspace, and says so |

Every answer is one of three: applies, applies under conditions, never applies. A doubt is not a fourth kind of "applies": it is listed with the place in the source that causes it, as `Cause` does for links.

## How rustc and rust-analyzer do it

- **Finding candidates.** Both keep, for each trait, its impls by the outermost layer of their self type (`simplify_type`: this struct, `&`, slice, tuple of 2, ..), and a separate list of blanket impls, whose outermost layer is a parameter. Two types with different layers can never be equal. Inherent impls are kept by the same key.
- **Comparing.** The parameters of the impl become unknowns, and the header is unified with the type (`DeepRejectCtxt` says "no" fast). Then `where` clauses are obligations, solved in turn until none is left (fulfilment). Coherence promises that at most one impl of a trait fits a type without parameters.
- **Method lookup** (`method/probe.rs`). Steps: `T`, then what `Deref` gives, again and again, and at the end `[T; N]` to `[T]`. At each step: by value, then `&`, then `&mut`. For each of these, inherent candidates (impls of the type, the traits of `dyn`, the bounds of a parameter) come before those of traits in scope. The first that fits is taken, two traits at once are an error.
- rust-analyzer has the same tables for each crate and each block (`TraitImpls`, `InherentImpls`), keeps built-in derives as impls without text, and now uses rustc's own solver. The tables fit ploke. salsa does not: ploke also wants to ask over the whole graph, and to ask about the past.

## Design

**Stored: one row for each impl** (not built, see "Cost of a table"), made with its other rows, so an edit of a file changes only the rows of its impls.

    impl_head { impl_id, at => self_key, trait_key, is_negative }

`self_key` is the outermost layer after aliases are followed: the ID of a struct, enum, union or trait (`dyn`), or a word (`u8`, `&`, `&mut`, `[]`, `(2)`, `fn(1)`), or `*` for blanket impls, or `?` if the source does not say. `trait_key` is the ID of the trait, a path outside (`std::fmt::Display`), or nothing. The rows of `type_user` with the role `ImplSelf` say which items a header names; this one says what it is for.
Both keys need a table for the other direction, as in [design-item-lookup.md](design-item-lookup.md): an index of Cozo is ruled out by time travel.

**Worked out when asked**, in Rust: read the rows with the key of the type, `*` and `?`; unify each header; then try the conditions. The cost follows the impls of this type and the blanket impls, not the crate. Only one thing stored depends on two items: the key of a header that goes through an alias (step 3).

**Conditions** are solved by the same question for the type in the condition, with a list of what is being asked, so that a cycle ends. The result is "holds", "fails" (the trait is in the workspace, and no impl fits) or "not known". A bound of `std` that is written nowhere (`Sized`, `Copy` of `u8`) comes from a short table in the source, taken from rustc, for primitive types. Associated types are replaced by what the chosen impl gives.

**Special cases.**
- *Negative impls* have a row and answer "never". Without it, their trait would seem to be missing by accident.
- *Auto traits* (`Send`, `Sync`, `Unpin`): asked by going through the fields. "Yes" needs every field known; a field of a package without a record gives "not known". Built. Unread and negative impls, closures and `async`: [design-traits-across-packages.md](design-traits-across-packages.md).
- *Specialization* is not stable. Two impls that fit are both given, the narrower one first, and the answer is marked.
- *`dyn Tr`* has `Tr` and its supertraits without an impl. An impl for `dyn Tr` is an ordinary row.
- *Several `cfg` builds* are parked. A row belongs to an impl and has its `cfg` there, so one more key would do.
- *Other packages.* Lane `deps` links names of members to each other. With the impls of dependencies stored as those of the workspace are, the keys are the same IDs and nothing here changes. Until then a type of another package is compared by name, and different names are a doubt: `std::io::Error` can be imported as `IoError`. The orphan rule limits what can be missed: an impl is in the package of the trait, or in that of a type in its header (also of an argument of the trait), if that package depends on the first. See [design-traits-across-packages.md](design-traits-across-packages.md).

**Method calls** (for the call graph): the steps of rustc above, over these rows, in the function's own list of traits in scope. The interface is below. A doubtful candidate stops the search with "not known" and the candidate, since taking the next one is how a wrong edge would be made.

## Rules that use that the code compiles

In the form of the rules of `design-inference.md`. rustc has read all code, so it has no such rule.

| | Statement | Certain if | Otherwise | Example | Checked by |
|---|---|---|---|---|---|
| I1 | **`x[i]`: an `Index` that nobody has read is not there if it does not fit.** rustc asks each of `x`, `*x`, .. for `Index<?>` with a fresh variable, takes the first that has an impl and goes no further (`try_index_step`, `rustc_hir_typeck/src/place_op.rs`). Then it converts the index to what that impl wants (`check_expr_index`, `expr.rs`). With a hidden impl at an earlier step that wants something else, it refuses the code. So ploke goes on to the next step | All three: (a) by the orphan rule no hidden impl can be for this type *and* this index; (b) the type of the index is known; (c) it is never converted (`Coerce::coerce`, `coercion.rs`): numbers, `bool`, `char`, tuples, the ranges of `std` | The step is in doubt, with the unread code as the cause, and the way ends there. (a) fails for `own[..n]`; (c) for a reference, `Box`, closure, function or `!` | `self.buf[..n]` with `buf: &mut [MaybeUninit<u8>]` in `tokio`, where a function calls a macro that is not read | `an_index_that_nobody_has_read` in `operations.rs`: 8 programs, each with such an impl, 4 that rustc takes and 4 that it refuses |

## The interface for method calls

Built, in `resolve/impls/methods.rs`, and agreed with lane `calls`: there is no second type for the answer. The numbers in brackets are the points in [design-call-graph.md](design-call-graph.md), "Remarks on the interface".

```rust
// One for each target of a package, made once and only read afterwards. `Member` lets other members of the workspace count.
fn impls_of_trees(graph, trees) -> Vec<Impls>
Member::read(graph, trees, OutsideLinks) -> Member          // links: `ploke_transform::transform::outside_links(db, crate)`
Member::impls(&self, others: &[&Member]) -> Vec<Impls>

impl Impls {
    fn site(&self, owner: CodeOwner) -> CodeSite            // module, `Self`, bounds, traits in scope
    fn site_with(&self, site, traits, outside) -> CodeSite  // the same inside of a block with `use` lines
    fn type_at(&self, site, id) -> Ty                       // a type in a signature or header
    fn self_type(&self, site) -> Option<&Ty>
    fn steps(&self, site, ty) -> Answer<Vec<Ty>, Doubt>     // `T`, `*T`, ..
    fn method(&self, site, ty, name, args) -> Answer<Candidates, Doubt>         // `x.name::<args>()` [6]
    fn item(&self, site, ty, of_trait, name, args) -> Answer<Candidates, Doubt> // `Lamp::name`, `T::name`, `<T as Tr>::name` [7]
    fn reach(&self, method: &Method) -> Answer<Vec<AssocId>, Unlisted>          // all that a call of it can run

    fn field(&self, site, ty, name) -> FieldLookup          // `x.name`, `x.0` [4]
    fn function_output(&self, id, args) -> Ty               // [3]
    fn method_output(&self, id, subject, args) -> Ty        // [3]

    fn hold(&self, known, goals) / holds(&self, known, ty, of_trait)
}

struct Candidates {                 // one of these is meant. `Answer::All`: nothing else can be, and it is never empty
    methods: Vec<Method>,
    outside: Option<OutsideMethod>, // one that this package neither declares nor has [1]
    undecided: Vec<Doubt>,          // what decides which of them it is
}
// The gap `Doubt::NothingFits`: the compiler would refuse it, so the type that was given, or ploke, is wrong

struct Method {
    declared: Declared,             // Here(MethodNodeId) or Outside(["std", "clone", "Clone", "clone"]) [2]
    runs: Runs,                     // One(MethodNodeId), Outside, or Open(trait) for `T: Shape` and `dyn Shape`
    by: Vec<Adjust>,                // Deref, Reference { is_mutable }, Slice
    output: Ty,                     // with everything put in that is known; `Ty::Open(None)` for what only the arguments decide
}
enum Unlisted {                     // why `reach` is not complete
    Doubt(Doubt), Outside,          // something cannot be read; one of `std` or of another package
    Above,                          // an impl in a package that uses this one: ask those members as well
    WithoutImpl,                    // `Future` and `Fn` of `async` blocks, closures and functions
}
struct OutsideMethod { types, traits, is_any_impl }                 // `Box<Command>.spawn`: std::boxed::Box, std::process::Command
```


**For the check of protected code**, no answer is a likely one:
- `Candidates` says which method is *named*. What *runs* is `reach`.
- A list of forbidden functions is compared with `types` and `traits` of `OutsideMethod`.
- `x.poll()` and `x()` for `x: T`, `impl` or `dyn` can run an `async` block or closure of ours, which no impl lists. Until lane `calls` lists those, `reach` is never complete there.


**Before `reach`, one answer was wrong**, found while it was written: `x.clone()` for `x: T, T: Clone` was "none of ours runs", although `impl Clone for Lamp` can. The same for `dyn std::fmt::Write`, for bounds with a trait of another package, and for a default method where a macro call in the impl can make another. The comparison with rustc asks about types without parameters, so it did not see this. The tests `what_can_run` and `paths_with_foreign_traits` do.

**Missing, for a complete graph of calls:**

| What | Rough count in ploke, by text | Our code that it can run |
|---|---|---|
| `?` | 11,600 | 262 `impl From` |
| `.await` | 4,600 | 4 `impl Future`, and each `async fn` |
| `for` | 3,700 | 20 `impl Iterator`, 31 `impl IntoIterator` |
| end of a scope | everywhere | 44 `impl Drop` |
| `*x`, and `x.name()` through it | not counted | 32 `impl Deref` and `DerefMut` |
| `==`, `<`, `+`, `x[i]` and so on | not counted | 147 impls of these traits, and 2,622 derived `PartialEq` |
| code outside that calls ours back: `vec.sort()`, `x.to_string()`, `x.into()`, closures | not counted | every impl of a trait of another package |
| calls through a value: `f()`, `fn` pointers, `Box<dyn Fn()>` | lane `calls` | |

The counts are from a text search over `crates`, `proc_macros` and `xtask`, tests included. `Method::by` has the `Deref` steps of a method call, so those can be made into calls.

- `Ty` can be built from outside, for types that are written in code [5]. `Ty::Open(None)` is a type that the caller does not know. An `async fn` gives a type of which only `Future<Output = ..>` is known, and `-> impl Tr` one with the bounds of `Tr`.
- **Left:** consts (`Lamp::MAX`) and variants in `item`, and fields of a variant.
- A cache by type, name and site belongs to the caller: it knows which sites are the same.

**The order**, tried with rustc 1.101. These are the first tests:

| `Lamp` has | Call | rustc takes |
|---|---|---|
| `fn a(&self)`, and a trait `fn a(self)` | `Lamp.a()` | the trait: by value comes before `&` |
| the same | `(&Lamp).a()` | the inherent one: its `&self` is by value here |
| `fn b(&self)`, and a trait `fn b(&self)` | `Lamp.b()` | the inherent one |
| a trait for `&Lamp` and for `&mut Lamp` | `Lamp.d()` | the one for `&Lamp` |
| `Wrap` derefs to `Lamp` with `fn c(&self)`, a trait gives `c` to `Wrap` | `Wrap.c()` | the trait: an earlier step wins |
| a private `fn g(&self)`, and a trait with `g` | `P.g()` | the trait: what cannot be named here does not count |
| `impl<T: Copy> A for Gen<T>`, `impl B for Gen<String>`, both with `e` | `Gen(String::new()).e()` | `B`: a condition that fails removes the candidate |
| `fn rc(self: Rc<Self>)` | `Rc::new(Lamp).rc()` | that one: the type of `self` is compared, not the type of the impl |

So a candidate is compared by the type of its `self`, and the candidates of all steps are collected first. A doubtful candidate ends the search at its step: what comes later is listed, not chosen.

## Alternatives, and why they lose

- **Store each pair of type and impl.** Fast to ask, and Cozo alone can answer. But blanket impls multiply with types, one new blanket impl touches the rows of every type, the pairs for `Vec<Lamp>` or `&Lamp` have no end, and a stored pair can be out of date after an edit elsewhere.
- **Store nothing, go through all impls for each question.** Right for the prototype, and enough for one question. The call graph asks once for each method call and step, 40,000 calls in the 12 pinned crates, each time over all impls. The growth is the product of both.
- **Unify in CozoScript.** Types are trees with unknowns; the rules would need recursion with bindings. Slow, and cannot be tested like Rust code.
- **Ask rustc or rust-analyzer.** Settled: not inside ploke. As a judge from outside, see below.

## Checking against rustc

`rustdoc` writes the impls of each type as JSON, blanket ones and auto traits included, and has solved the conditions. On a copy of the package with an empty `[workspace]` added and without `Cargo.lock`:

    RUSTC_BOOTSTRAP=1 cargo rustdoc --lib -- -Z unstable-options --output-format json --document-private-items --document-hidden-items

`index[type].inner.struct.impls` lists the impls; each has `for`, `trait`, `blanket_impl`, `is_synthetic` and a `span`. The join is the file and the line where the impl ends. Derived impls (`automatically_derived`) have the place of the derive and those made by a macro that of the call, so both are left out. An impl for `&Lamp` is listed with `Lamp`. Rules: every impl of rustdoc whose span is in the package must be in ours (**missing = fault**); each of ours that rustdoc lacks must have a condition that fails (**extra = fault from step 2 on**).
**Tried with the prototype** at `2c859b219` (`cargo run --release -p syn_parser --example impls_of_types -- <package> --rustdoc <file.json>`, default features, but `serde` and `rand` for `num-bigint`):

| Package | Types | Impls | Pairs | without condition or doubt | with conditions | with doubts | Index | One type | In both | Only rustdoc | Only ours, condition open | Only ours, no reason |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| petgraph 0.8.3 | 156 | 626 | 2,481 | 38 | 2,430 | 0 | 2.3 ms | 12 us | 408 | 0 | 1,919 | 0 |
| syn 2.0.100 | 282 | 1,403 | 4,163 | 1,301 | 2,840 | 0 | 2.8 ms | 4 us | 179 | 0 | 588 | 0 |
| rayon 1.11.0 | 272 | 791 | 2,761 | 82 | 2,612 | 816 | 3.2 ms | 7 us | 629 | 0 | 2,043 | 0 |
| indexmap, num-bigint, semver | 67 | 1,856 | 1,040 | 824 | 124 | 0 | 2.9 ms | 1 to 5 us | 527 | 0 | 14 | 0 |
| ploke, 28 crates | 4,424 | 3,730 | 22,175 | 7,434 | 10,129 | 4,538 | 18 ms | below 3 us | not run | | | |

Not compared: impls from derives (629), of `std` and other packages, and those made by a macro, to which rustdoc gives the place of the call. In `syn` 220 types come from macros too. With the derived impls that ploke now makes (`8e5e438d8`) the last four columns are the same.
The open conditions are nearly all of blanket impls (`impl<T: Shine> Show for T`), which is why step 2 comes next. A doubt is one name that counts for every type: `Either` in `rayon` (3 impls), two records in `ploke-eval`, both brought in by an import whose end is in another package. The paths into other packages of lane `deps` settle these. `serde_core` has 59 such names, all of `std` through `use crate::lib::*`.

For method calls, `-Zunpretty=thir-tree` or MIR names the chosen method of each call, as the call graph plans. The lists are saved once, as `tests/rustc_items` is.

## Steps, each with the test that fails first

1. **Headers** (prototype done). `impls_of("Lamp")` in one fixture with a plain, an alias, a narrowed (`Lamp<u8>`), a blanket and a doubtful header gives exactly those five with their reasons.
2. **Conditions.** `impl<T: Shine> Show for T` is "always" for a type with `Shine`, "never" for one without, "not known" for a foreign one. Then the comparison with rustdoc: no extra on the 12 crates.
3. **Rows.** `impl_head`, and the question asked of the database: allocations for a type with 5 impls do not grow from 20 to 400 files. A rescan after an edited alias changes the keys of impls in other files: this needs its own test, since such a row depends on two files.
4. **Tools.** "Impls of a type" and "what uses this trait", with the doubts in the text that the model reads.
5. **Associated types replaced**, so that a header with `<Lamp as Shape>::Unit` is no doubt.
6. **Method lookup** for receivers with a known type, checked with MIR: one, not known, or wrong. Wrong has to be 0.
7. **Impls of dependencies**, after lane `deps`; then auto traits.
