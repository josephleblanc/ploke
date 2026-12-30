# Design: which impls apply to a type

Task 6 in [RUN.md](RUN.md), 2026-12-30, lane `traits`. The [call graph](design-call-graph.md) waits for it. Built so far: links for `T::Out` (`resolve/assoc_types.rs`), and a prototype of step 1 below (`resolve/impls.rs`) that nothing uses yet.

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

**Stored: one row for each impl**, made with its other rows, so an edit of a file changes only the rows of its impls.

    impl_head { impl_id, at => self_key, trait_key, is_negative }

`self_key` is the outermost layer after aliases are followed: the ID of a struct, enum, union or trait (`dyn`), or a word (`u8`, `&`, `&mut`, `[]`, `(2)`, `fn(1)`), or `*` for blanket impls, or `?` if the source does not say. `trait_key` is the ID of the trait, a path outside (`std::fmt::Display`), or nothing. The rows of `type_user` with the role `ImplSelf` say which items a header names; this one says what it is for.
Both keys need a table for the other direction, as in [design-item-lookup.md](design-item-lookup.md): an index of Cozo is ruled out by time travel.

**Worked out when asked**, in Rust: read the rows with the key of the type, `*` and `?`; unify each header; then try the conditions. The cost follows the impls of this type and the blanket impls, not the crate. Only one thing stored depends on two items: the key of a header that goes through an alias (step 3).

**Conditions** are solved by the same question for the type in the condition, with a list of what is being asked, so that a cycle ends. The result is "holds", "fails" (the trait is in the workspace, and no impl fits) or "not known". A bound of `std` that is written nowhere (`Sized`, `Copy` of `u8`) comes from a short table in the source, taken from rustc, for primitive types. Associated types are replaced by what the chosen impl gives.

**Special cases.**
- *Negative impls* have a row and answer "never". Without it, their trait would seem to be missing by accident.
- *Auto traits* (`Send`, `Sync`, `Unpin`): asked by going through the fields. "Yes" needs every field known; a field of another package gives "not known". Not in the first steps.
- *Specialization* is not stable. Two impls that fit are both given, the narrower one first, and the answer is marked.
- *`dyn Tr`* has `Tr` and its supertraits without an impl. An impl for `dyn Tr` is an ordinary row.
- *Several `cfg` builds* are parked. A row belongs to an impl and has its `cfg` there, so one more key would do.
- *Other packages.* Lane `deps` links names of members to each other. With the impls of dependencies stored as those of the workspace are, the keys are the same IDs and nothing here changes. Until then a type of another package is compared by name, and different names are a doubt: `std::io::Error` can be imported as `IoError`. The orphan rule limits what can be missed: an impl of a foreign trait for our type is in our workspace, or it is a blanket impl of that trait's package.

**Method calls** (for the call graph): the steps of rustc above, over these rows, in the function's own list of traits in scope. The interface is below. A doubtful candidate stops the search with "not known" and the candidate, since taking the next one is how a wrong edge would be made.

## The interface for method calls

For lane `calls`, before it is built. Nothing below exists yet except `Ty` and `Doubt`; both get more variants. One value for each target of a package, made once and only read afterwards, so bodies can be done in parallel.

```rust
impl Impls<'_> {
    /// A type as it is meant where it is written: `Self`, parameters, aliases.
    fn type_at(&self, site: &CodeSite, id: OrdinaryTypeUseId) -> Result<Ty, SynParserError>;
    /// `T`, then `*T`, and so on. Also for `x.field`, which takes the first step that has the field.
    fn steps(&self, site: &CodeSite, ty: &Ty) -> Result<Steps, SynParserError>;
    /// What `x.name()` means for an `x` of type `ty`.
    fn method(&self, site: &CodeSite, ty: &Ty, name: &str) -> Result<Lookup, SynParserError>;
    /// Whether `ty` has the trait there.
    fn holds(&self, site: &CodeSite, ty: &Ty, of_trait: &TraitRef) -> Result<Answer, SynParserError>;
}

/// Where the code stands. The owner gives the module, its imports, `Self`, and the bounds that count.
struct CodeSite {
    owner: BodyOwnerId,
    /// Traits that `use` lines in the code bring in. These lines have no nodes, so the caller resolves them.
    traits: Vec<TraitNodeId>,
    /// Such lines that lead out of the package. Each may be a trait.
    outside: Vec<OutsidePath>,
}

enum Lookup {
    One(Method),
    /// One of these, and nothing else can be meant.
    OneOf { methods: Vec<Method>, because: Vec<Doubt> },
    /// Something that is not listed can be meant too: a method of `std`, or one that a macro makes.
    Unknown { methods: Vec<Method>, because: Vec<Doubt> },
    /// Everything is known and nothing fits. The compiler would refuse this, so the type or ploke is wrong.
    None,
}

struct Method {
    /// The method that rustc names (`thir-tree`): for a trait, the one in the trait.
    declared: MethodNodeId,
    /// The one that runs: that of the impl, or the default. `None` for `T: Shape` and `dyn Shape`.
    runs: Option<MethodNodeId>,
    /// `*`, then `&` or `&mut`, or an array taken as a slice.
    by: Vec<Adjust>,
    /// The return type, with the parameters of impl and trait replaced, for `x.a().b()`.
    output: Ty,
}

enum Answer { Yes(Proof), No, Undecided(Vec<Doubt>) }   // Proof: an impl, a bound, or built in

struct Steps { types: Vec<Ty>, end: Option<Doubt> }     // `end`: why the list may go on
```

The caller gives a type with `Ty::Open` in the places it does not know. `Vec<_>` is enough for some lookups; a type that is wholly open gives `Unknown`. A number without a suffix is open too.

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
