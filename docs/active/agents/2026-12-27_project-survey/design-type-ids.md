# Design: typed type IDs (task 3)

**Taken 2026-12-29.** Written by a sub-agent that did not see my own candidate, which was written first and came to the same core: the ID is made from the content of the node, through one generic function, with bytes
written by a trait. Better here than in mine: the table of arguments, exact owners for uses, and faults B, D, E, G and H. Also considered in mine: IDs without the owner, so that `u8` is one type in a crate, as rustc interns. It loses because a name means different things in different scopes, and files are parsed alone.

Changes to it:
- `impl !Trait for X` is marked on the impl (`ImplNode`, a column of `impl`), as rustc does, not on the type use. `?` and `for<'a>` stay with the bound.
- Every fault "proved by reading" gets a failing test before it is fixed.
- There is no error for "the same ID with other content". An ID is written so that two contents cannot give the same bytes (lengths, tags that the compiler keeps apart, every field by a macro), so only UUIDv5 itself could collide.
- The text of a const expression is that of `to_token_stream().to_string()`, not a writer of our own. If `proc-macro2` ever prints differently, `ids_stay_the_same` fails.
- `Polarity` has no `Negative`: `syn` cannot parse `T: !Trait`.
- Lifetime bounds of items are stored after all, with task 3e: `where` predicates are an enum of types and lifetimes, as in rustc, and the table `lifetime_bound` has a row for each.
- The version of the starting database in `ploke-eval` is not touched: that crate is off limits. **For the owner:** its cache has to be made again after this task (raise `STARTING_DB_CACHE_VERSION`), or it holds the old IDs.
- Test databases with embeddings from OpenRouter cannot be made again without a key. They are not on this machine.

## The design

Read only: when this was written, nothing was built, run or measured. It is built since (`parser/type_nodes`). "Proved" means read in the code. Paths: `P` = `crates/ingest/syn_parser/src/parser`, `T` = `crates/ingest/ploke-transform/src`, `D` = `crates/ploke-db/src`.

### 1. The known faults, checked

1. **True, and wider.** `ploke-core/src/lib.rs:385-390` also sends the namespace, the path bytes and the child IDs through `Hash`. Lengths are hashed as `usize`, so they depend on the platform.
2. **True, with a correction.** Arguments are dropped at `P/visitor/type_processing.rs:81-97`. `[T; 3]` and `[T; N]` do have different IDs, because the text is hashed (`:275-280`). Only the stored column is empty (`T/transform/type_node.rs:66-69`). Lifetimes of references are kept.
3. **True.** The modifier is never read (`type_processing.rs:165-187`). `!` is ignored at `code_visitor.rs:1878` and `code_visitor_syn1.rs:1984`.
4. **True, in three places.** The trait in `<T as Trait>::X` is `Named` too (`type_processing.rs:218-226`).
5. **True.** 14 times, plus a `panic!` at `:157`.
6. **True, but `TypeUseOwnerId` cannot simply be put in.** It lacks struct, enum and union (`ids/internal/mod.rs:1281-1296`), which own bounds and `where` clauses (`T/transform/type_graph.rs:423, 436, 465`). The root is also any `ToCozoUuid`, so a node ID would be accepted there.

**New faults, proved by reading:**

- **A. `fn(A, B)` and `fn(A) -> B` share an ID.** Parameters and return go into one flat list (`type_processing.rs:315-320`). The second node is then dropped without a word (`:38-51`), so one type is stored as the other. `Fn(A, B)` and `Fn(A) -> B` have the same fault (`:101-108`).
- **B. `Iterator<Item: X>` and `Iterator<Item = impl X>` share an ID** (`:85-95`).
- **C. Dropped without a word:** `...` in `fn` types, `for<'a>`, `+ 'a` in `dyn` and `impl`, `use<..>`, and bounds that `syn` returns as raw tokens (`:377-383, 406-412`; `state.rs:397-431`).
- **D. `T: ::a::Trait` never links; `impl ::a::Trait for X` can.** `is_fully_qualified` means `::` on a bound but `<T as ..>` on a named type. The resolver gives up on both (`type_resolution_v2.rs:407`). In edition 2015, `::a::Trait` is an ordinary path.
- **E. In `<S as Tr<A>>::X`, `A` is stored as an argument of `X` too,** and processed twice (`:193-213`).
- **F. Slow:** each insert scans all types of the file (`:40-45`). Each `where` predicate scans all types of the crate (`type_graph.rs:688-691`).
- **G. `A<N>` with a const `N` is parsed as a type named `N`.** `syn` cannot tell. The resolver only looks for type parameters (`type_resolution_v2.rs:773-779`), so it cannot link.
- **H. `where T: 'a` alone is removed** (`state.rs:379`), which shifts the numbers of later predicates.

### 2. What rustc and rust-analyzer do (from memory)

| Point | rustc | rust-analyzer |
|---|---|---|
| Identity | HIR IDs are owner plus position. Equal types are interned later. For hashes that must last it has its own `HashStable`, not `Hash` | `TypeRef` in an arena per item; nothing stored on disk |
| Arguments | On each path segment: `GenericArg::{Lifetime, Type, Const, Infer}`, with named constraints beside them | `GenericArgs { args, bindings, .. }`, with const arguments |
| `Fn(A) -> B` | Marked as parenthesized; becomes a tuple plus `Output = B` | Same idea |
| `?`, `!`, `for<'a>` | On `PolyTraitRef`, outside `TraitRef` | `TypeBound::Path(path, modifier)`, `ForLifetime`, `Lifetime`, `Use` |
| `impl !Trait` | Polarity on the impl, beside its `TraitRef` | A flag on the impl |
| Array length, const argument | `ConstArg` (a path or an expression) | `ConstRef` |
| `A<N>` | Decided during lowering, by looking up the name | Decided when types are lowered |
| Parentheses | Gone in HIR | Gone |

Not sure of: exact current variant names, which change often, and how rust-analyzer splits its newest `TypeRef` storage.

### 3. Alternatives

**How an ID is made**
- *Keep `TypeKind`, add fields, write bytes by hand.* Smallest change. Loses: values are still given twice, and a forgotten field is again silent.
- *Hash the source text.* Loses: the text depends on how `proc-macro2` prints.
- *Hash a serde encoding.* Loses: renaming or reordering a field changes IDs without a word.
- *Owner plus position, as rustc.* No collisions. Loses: one new parameter changes all later IDs, so an edit rewrites more rows. Spans were turned down in 2025 for a similar reason.
- **Chosen: hash the content of the node itself, written out field by field.**

**How nodes are built**
- *A macro that makes one function per kind.* Works, but hides 14 functions.
- **Chosen: one generic function.**

```rust
// ploke-core: the only recipe. Starts with "ploke-type-id:2", namespace, file, owner, tag.
pub struct TypeIdInput(Vec<u8>);   // flag, text (u32 length + bytes), count, child (16 bytes), finish

// ids/internal
trait TypeShape { type Id; const TAG: u8; fn write(&self, out: &mut TypeIdInput); }

pub struct TypeNodeOf<S: TypeShape> { id: S::Id, shape: S }   // private fields, Deref to S
pub type NamedTypeNode = TypeNodeOf<NamedType>;

impl VisitorState { fn intern<S: TypeShape>(&mut self, shape: S) -> S::Id }
```

- `write` takes the struct apart without `..`, so a new field does not compile until it is hashed.
- `S::Id` comes from the type, so `try_refine`, the 14 `expect`s and `TypeKind` go.
- `intern` keeps a map from ID to node. The same ID with different content is an error, not a dropped node.
- Expressions are hashed token by token (kind and text), without spacing and without invisible groups.

**Main shapes**

```rust
NamedType { path: Vec<String>, args: Vec<SegmentArgs>, qualifier: Option<Qualifier> }
Qualifier { self_type: OrdinaryTypeUseId, of_trait: Option<TraitRefId> }
TraitRef  { path: Vec<String>, args: Vec<SegmentArgs> }      // "" first for `::`
SegmentArgs { segment: u32, args: GenericArgs }
GenericArgs::{ Angle(Vec<GenericArg>), Fn { inputs, output } }
GenericArg::{ Lifetime, Type, Const(ConstText), Assoc { name, value } }
AssocValue::{ Type, Const, Bounds(ImplTraitTypeId) }
Bound { polarity: Polarity, for_lifetimes: Vec<String>, trait_ref: TraitRefId }
Polarity::{ Positive, Negative, Maybe }                       // rustc's three
```

`path` stays a list of names, so the resolver keeps its slices. For `<S as Tr<A>>::X` it becomes `["X"]`; the rest is in the qualifier.

**Which IDs change:** every type ID once, and every `type_use` ID, which is made from it. No node ID: none is made from a type ID (`lib.rs:217-255`; `name_impl` uses text).

### 4. Where each lost piece goes

| Piece | Stored | Queries |
|---|---|---|
| Const, lifetime and named arguments | New table `type_argument {type_id, position, at => segment, kind, name?, value?}`, one row per argument. The child type stays in `type_contains` at the same position | None break |
| Array length | `array_type.length: String` replaces `size: Int?` | Only `source_to_rows.rs` reads it |
| `Fn(A) -> B` | `type_contains.kind` `FunctionParam` / `FunctionReturn`, which exist | None |
| `...`, `for<'a>` in `fn` types | Two columns on `function_type` | None |
| `?`, `!`, `for<'a>` on bounds | Value columns `polarity?`, `for_lifetimes` on `type_use` and `type_contains`; a field on `TypeUseRoot` | `impls_with_role_target` (`D/type_graph.rs:1250`) must ask for `Positive` when the role is `ImplTrait` |
| `+ 'a`, `use<..>` | Columns on `trait_object_type`, `impl_trait_type` | None |
| One trait kind | `trait_ref_type` replaces `trait_bound_type` | Drop the `named_type` rule for traits (`:526, 605, 706, 1235`); change `D/helpers.rs:174` |
| Default of a const parameter (F119) | `generic_const.default: String?` | None |

**Owners (fault 6):** give each `TypeUseRecord` constructor its exact ID (`FunctionNodeId`, `FieldNodeId`, `GenericParamOwnerId`) and its exact root family. Add struct, enum and union to `TypeUseOwnerId` for the stored field.

**Stay out, and named as missing:**
- What a const expression evaluates to: `A<{1+2}>` and `A<3>` stay different.
- The link from `A<N>` or `[T; N]` to the const `N`. Give it its own cause in `unresolved`.
- Lifetime bounds on items (`T: 'a`, `where 'a: 'b`). They belong to items, not types. Keep the predicate number, and add an ignored test.
- Arguments on a binding (`Item<'a> = T`): keep the text in the ID, no links.
- Raw-token bounds such as `~const`: an error in `supported_syntax`, as for unknown types.
- `(T)` and `T` stay two IDs, since ploke stores what is written.

### 5. The four questions

- **Work thrown away?** Less than now: no second copy of values, and no double visit in E.
- **Cost?** An ID depends on its owner, file and content, so an edit changes only that owner's types. F goes from quadratic to linear. Today `A<3>` to `A<4>` changes no type row at all; afterwards it does.
- **Goes around something?** No. It replaces the recipe, `TypeKind` and the panic.
- **Harder later?** I see nothing.
  - *Macros:* skipping invisible groups makes expanded and written code hash alike.
  - *Dependencies:* the namespace is in the ID.
  - *Trait resolution:* it needs polarity, named bindings and one `TraitRef`. It will still need its own comparison of types across owners, since IDs are per owner on purpose.

### 6. Commits

Keep them on one branch and make the databases again once, at the end.

| # | Commit | Test that fails first | Must not change |
|---|---|---|---|
| 1 | Map instead of scans | None; show it with `xtask measure` | Every row |
| 2 | Exact owner and root types for uses | None; the compiler is the check | Every row |
| 3 | `TypeShape`, `intern`, written bytes; fixes A | `fn(u8, u16)` and `fn(u8) -> u16` give two types; one ID equals a fixed UUID | Node IDs; type counts, except where A merged two |
| 4 | All arguments, `type_argument`, array length, F119; fixes B | A table of pairs that must differ (`A<3>`/`A<4>`, `A<'a>`/`A<'b>`, `Item = u8`/`Out = u8`) and must not (`A<3>`/`A< 3 >`) | Links |
| 5 | One `TraitRef`; fixes D and E | `T: ::a::Trait` links in both editions | Other links |
| 6 | Polarity and lifetimes of bounds | `?Sized` is stored as `Maybe`; `impl !Tr for X` is not listed as an impl of `Tr` | Positive impls |
| 7 | Missing pieces named, databases made again | The ignored tests | |

After 3 to 6, run all downloaded packages. The "same ID, different content" error must never appear.

### 7. Risks

- **Collisions:** none by construction, except in UUIDv5 itself. The check in `intern` reports one within a file.
- **Size:** one new row per argument, plus small columns. I have no figure. If it is too much, leave out rows for plain types on the last segment.
- **Databases:** all backups must be made again. The `corpus_*_openrouter_embeddings` ones need a key.
- **`ploke-eval`:** `STARTING_DB_CACHE_VERSION` (`runner/mod.rs:58`, now 5) must be raised (F107). **That crate is off limits, so ask the owner first.**
- **Edition 2015:** types are converted to `syn` 2 and share the code. Its supertraits, associated bounds and impl header have their own `match` arms (`code_visitor_syn1.rs:1984, 2383, 2407`) and must change with the others. The test that compares both visitors covers this, once the fixtures contain the new syntax.
- **Fixtures:** my search found no `?Sized`, `impl !` or `for<'` in `tests/fixture_crates`; add them. `impl !Trait` needs nightly, so keep it out of fixtures that rustc must accept.

**Assumed, not proved:** that hashing a type's content costs no more than now; that no reader outside those listed uses `trait_bound_type` or `size` (I searched by text and left out `ploke-eval`); how `replace_crate` handles a new table (`D/database.rs:64` has a list of tables to extend).
