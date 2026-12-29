# Type IDs: proposal

By reading only; nothing was run. `SP`, `IDS`, `TP`, `V2`, `PT`, `TG`, `DB`, `ROWS` as in review-type-ids.md.

**Proposal:** a type node is one *written type in one naming scope*. Its ID is computed from the finished node, by the only constructor that can make the node. The encoder is derived, so it covers every field.

## 1. Identity

**Today:** hash of namespace, file, `TypeKind`, flat child IDs and scope (`ploke-core/src/lib.rs:374-400`; `IDS/mod.rs:506-536`).

- **Namespace and file are redundant.** The scope is a `NodeId`, which already hashes both (`lib.rs:217-256`).
- **Scope is needed.** Without it `T` in two functions was one ID; `8f2fd5389` (2025-04-16) added it. `type_relation` is keyed by source and target (`PT/schema/edges.rs:28`), so a source must mean one thing. V2's `type_by_id` and `relations.dedup()`, `neighbors.rs:49` and the reachability queries rely on that.
- **It is wrong in two places:**
  - Bounds of associated types are made in the trait's scope (`code_visitor.rs:2258-2293`). In `trait Tr { type A<U>: Into<U>; type B<U>: Into<U>; }` two different `U` share one ID. This collision is not in the review.
  - An enum variant is a scope (`code_visitor.rs:1614`), but no name is looked up from it.

**New scope:** the innermost item whose names the type sees, as a typed `TypeScopeId`. Variants drop out. Free consts and statics keep the enclosing module or block.

**Flow into parked things:** none found. `NodeId::generate_synthetic` takes no type ID, impl names are token text (`code_visitor.rs:3001`), and tracking hashes use tokens. Type IDs do appear in `id_crate` and `change.removed`, only as row keys. `ByteHasher` must stay: `cfg` bytes in node IDs use it (`visitor/mod.rs:1478`).

**Others** (current master, fetched):
- rustc: `hir::Ty` has a `HirId` for each occurrence. The interned, resolved `Ty` is separate (from memory).
- rust-analyzer: `TypeRefId = Idx<TypeRef>`, an arena index. The current file has no `TypesMap`. Its interned `Ty` is separate (from memory).

ploke's node corresponds to `hir::Ty`/`TypeRef`. A resolved `Ty` belongs in a later table (task 6), not in this ID.

**Limit:** facts that depend on the place are not in the node: which `for<'a>` binds `'a`, elided lifetimes, and that two `impl Tr` parameters are different types. Their key is the `type_use` row plus the path down.

## 2. Alternatives

- **A. Occurrence** (owner, role, child path; like `HirId`). Never collides. Loses: inserting a parameter changes the IDs of all later ones; every repeat is a row; `?Sized` stored as `Sized` stays invisible.
- **B. Labelled content plus scope.** Chosen.
- **C. Hash of the token text plus scope.** Never collides. Loses: it hashes one thing and stores another, so lost parts stay hidden. `Vec::<u8>` and `Vec<u8>` differ. Useful as a test (section 4).
- **D. Content without scope.** Loses: the 2025 defect returns.

A and C separate every pair below but do not make the node store the difference. D has B's differences. In B:

| Pair | Differs in |
|---|---|
| `fn(u8) -> u16` / `fn(u8, u16)` | `return_type` / `parameters` |
| `Fn(A) -> B` / `Fn(A, B)` | `Paren.output` / `Paren.inputs` |
| `Tr<A, Item = B>` / `Tr<A, B>` | `AssocType` / `Type` argument |
| `A<B>::C` / `A::C<B>` | arguments sit in their segment |
| `Foo<'a>` / `Foo<'b>` | `Lifetime` argument |
| `A<3>` / `A<4>` | `Const` argument text |
| `?Sized` / `Sized` | `polarity` |
| `dyn A + 'static` / `dyn A` | `Bound::Lifetime` |
| `for<'a> Fn(&'a u8)` / without | `binder` |
| `fn(u8, ...)` / `fn(u8)` | `variadic` |
| `~const Tr` / `Tr` | `constness` |
| `use<'a, T>` / without | `Bound::Captures` |

`A<N>` stays a type argument: `syn` cannot tell it from a const.

## 3. Node types

```rust
pub struct SyntaxNode<S: TypeSyntax> { id: S::Id, scope: TypeScopeId, syntax: S } // private fields

pub struct NamedType { path: TypePath, qualified: Option<QualifiedSelf> }
pub struct QualifiedSelf { self_type: OrdinaryTypeUseId, trait_ref: Option<NamedTypeId> }
pub struct TypePath { global: bool, segments: Vec<PathSegment> }   // `::a`
pub struct PathSegment { name: String, arguments: SegmentArguments }
pub enum SegmentArguments {
    None,
    Angle(Vec<GenericArg>),
    Paren { inputs: Vec<OrdinaryTypeUseId>, output: Option<OrdinaryTypeUseId> },
}
pub enum GenericArg {
    Lifetime(LifetimeName), Type(OrdinaryTypeUseId), Const(ConstText),
    AssocType  { name: String, arguments: Vec<GenericArg>, ty: OrdinaryTypeUseId },
    AssocConst { name: String, arguments: Vec<GenericArg>, value: ConstText },
    AssocBound { name: String, arguments: Vec<GenericArg>, bounds: Vec<Bound> },
}
pub enum Bound { Trait(TraitTypeUseId), Lifetime(LifetimeName), Captures(Vec<Captured>) }
pub enum Captured { Lifetime(LifetimeName), Param(String) }   // `Self` is a Param
pub struct TraitBoundType { polarity: Polarity, constness: Constness, binder: Vec<LifetimeName>, path: TypePath }
pub struct FunctionType { binder: Vec<LifetimeName>, is_unsafe: bool, abi: Abi,
    parameters: Vec<FnPtrParam>, variadic: Option<Variadic>, return_type: Option<OrdinaryTypeUseId> }
pub struct FnPtrParam { name: Option<String>, ty: OrdinaryTypeUseId }
pub struct Variadic { name: Option<String> }
pub enum Abi { Rust, ExternDefault, Named(String) }
pub struct ArrayType { element: OrdinaryTypeUseId, length: ConstText }
// TraitObject and ImplTrait: bounds: Vec<Bound>
```

- `is_fully_qualified` goes (review 3.6). A projection's path starts after the trait, which removes the double arguments (3.8).
- `Iterator<Item: Debug>` no longer invents an `impl Debug` node.
- Items change too: `Vec<Bound>` for parameters, predicates, supertraits and associated types; binder and lifetime predicates; `ImplNode.is_negative`; variadic functions; const defaults.
- `syn` 2.0.100 returns `~const` as `Verbatim` (`generics.rs:810`). Strip it and parse the rest, as `known_foreign_item` does. Anything else it cannot classify becomes a located error in `supported_syntax`.
- `for<T>` (nightly) is refused today, by both versions of `syn`, and none was found in the packages (checked in step 5).

## 4. One source for hash and node

- `SyntaxNode::new(scope, syntax)` is the only constructor: encode, hash, wrap, return the typed ID. `try_refine`, `generate_type_id`, `TypeKind` and `TypeId::generate_synthetic` are deleted.
- `#[derive(TypeEncoding)]` in the existing `syn_parser_macros` crate. It handles structs and enums and has no skip attribute, so a new field is always hashed.
- **Format:** domain tag with version, scope UUID, kind name; then for each field its name and value. Strings and lists carry a `u64` little-endian length; options and variants carry a tag. No `std::hash::Hash`, no `usize`. Then UUIDv5. Distinct payloads give distinct bytes, so only a SHA-1 collision remains.
- A test with pinned UUIDs shows any change of format.
- Deserializing recomputes the ID and fails if it differs.
- The visitor destructures `syn` structs without `..`, as `append_all` does (`code_graph.rs:168`). A new `syn` field then stops compilation.
- **Test for silent loss:** print each node back to tokens and compare with the source tokens, ignoring invisible groups, turbofish `::` and trailing commas. Run it on all downloaded packages.

## 5. Existing ID, different payload

- **Parser:** equal payload reuses the node. A different one can only be a hash collision or a bug. The visitor cannot return errors, so `VisitorState` keeps the first one and `analyze_file_phase2`, which already returns `Result`, fails that file. Valid Rust does not reach this.
- **Store:** `ParsedRows::put_row` silently replaces a row with the same key (`replace_crate.rs:104`). For type tables, make different values an error. Leave node tables alone.

## 6. What follows

- **Schema:**
  - `named_type`: `path`, `global`.
  - `trait_bound_type`: also `polarity`, `constness`, `binder`; loses `related_types`.
  - `function_type`: `binder`, `variadic`, `abi`.
  - `array_type.length`: text.
  - New `path_argument {type_id, place: [Int] => kind, name?, text?, child?}`, where `place` is segment, argument, nested argument. A row for the segment itself keeps `Fn` and `Fn()` apart.
  - New `type_bound`, replacing the `trait_bounds` columns, and `function_type_param`.
  - `type_contains` stays, derived from one exhaustive child iterator, with new kinds for `Fn` inputs and output, associated types and associated bounds.
- **Resolver:** reads `TypePath`; resolves associated-type bounds from the associated type (review 3.4).
- **Queries:**
  - `helpers.rs:173` reads `trait_bounds` and must change.
  - `TypeContainmentKind::from_str` (`DB/src/type_graph.rs:156`) must learn the new kinds in the same commit.
  - The literals at 960, 969 and 978 stay valid. The fixed rule ignores kinds.
  - `ploke-rag` reads types only through `ploke-db`. In `ploke-tui` I found only `type_use` queries (`request_code_context.rs:1210-1241`).
- **Stored rows:** every type ID changes once. Old backups are refused with `BackupLayout` (`database.rs:1986`), so test databases and saved workspaces must be indexed again. Afterwards a type row's values never change for an ID; it is only asserted or retracted.
- **An edit:** changing `B` in `f(a: A, b: Vec<B>)` changes `B` and `Vec<B>` only. Renaming `f`, or changing an impl's header, changes all types inside, as today. Renaming a variant no longer changes its field types.
- **Rescan equals fresh index:** the ID uses no counter, order or span. Scope IDs keep their existing `#n` for repeated impls.

## 7. Cost

- **IDs:** F35 gives 1,005,609 nodes in 674 crates, about 1,500 per crate. I have no count per file. Fewer from variants; more where types were merged wrongly.
- **Insert:** each one scans the whole list (`TP:40-45`). Replace with a `HashMap<AnyTypeId, usize>` in `VisitorState`, dropped with the file.
- **Rows:** one `path_argument` row per argument and per segment with arguments, on top of `type_contains`. For scale, 6 of the 22 `type_contains` rows in `ROWS` are arguments. Not measured.
- **Memory:** nodes grow by the scope and nested vectors. Not measured. Measure both on the 12 pinned crates before and after; box `SegmentArguments` if it shows.

## 8. Steps

Each is one commit with its failing test and updates `ROWS`.

| # | Failing test | Files |
|---|---|---|
| 1. Encoder, `SyntaxNode`, `TypeScopeId`, map, conflict error | `fn(u8) -> u16` / `fn(u8, u16)`; pinned IDs; two variants share `u8` | `syn_parser_macros`, `IDS/*`, `type_nodes`, `TP`, `state.rs`, `graph/mod.rs`, `ploke-core`, readers of `node.id` |
| 2. Associated-type bounds in their own scope | the two `U` above | `assoc_items.rs`, `types.rs`, `code_visitor*.rs`, V2, TG, `DB/type_graph.rs` |
| 3. Paths and arguments | table rows 2-6; `<T as Into<U>>::Out` | `type_nodes`, `TP`, V2, `type_node.rs`, TG, `PT/schema`, `DB/type_graph.rs` |
| 4. Bounds | `?Sized`, `'static`, `for`, `~const`, `use` | as 3, plus `supported_syntax.rs`, `helpers.rs` |
| 5. Function pointers, array length | variadic, names, `[T; N]` | `type_nodes`, `TP`, `type_node.rs`, `PT/schema` |
| 6. Items | `impl !Send`, `where 'a: 'b`, `T: 'a`, const default | `state.rs`, `code_visitor*.rs`, `utils.rs`, `nodes/*`, `PT` node transforms |
| 7. Store conflict error, all packages, regenerate databases, docs | same key with other values | `replace_crate.rs`, `xtask`, docs |

**Order:** 1 alone, then 2, 3, 4: they share V2, TG or `TP`. After 4, steps 5 and 6 can run side by side if one owner merges `PT/schema` and `ROWS`. The token round-trip test can be written beside 2 and 3, and passes only after 5.

## Not read, or in part

- `code_visitor_syn1.rs`, `type_families.rs` and `ploke-rag`: matches or opening only.
- V2 after line 1330; `DB/type_graph.rs` between the queries shown.
- `ploke-eval` and most tests.
- Whether type paths keep `r#` after the 2015 keyword rewrite: `normalize_rewritten_graph` (`visitor/mod.rs:446`) does not touch `type_graph`. Check before step 1, since nodes become immutable.

### Critical Files for Implementation
- /home/dev/ploke/crates/ingest/syn_parser/src/parser/nodes/ids/internal/type_ids.rs
- /home/dev/ploke/crates/ingest/syn_parser/src/parser/type_nodes/mod.rs
- /home/dev/ploke/crates/ingest/syn_parser/src/parser/visitor/type_processing.rs
- /home/dev/ploke/crates/ingest/syn_parser/src/resolve/type_resolution_v2.rs
- /home/dev/ploke/crates/ingest/ploke-transform/src/transform/type_graph.rs