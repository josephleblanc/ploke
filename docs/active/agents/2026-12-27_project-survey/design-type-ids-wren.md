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

In the tree, `A<N>` stays a type argument: `syn` cannot tell it from a const. Who works out the type decides it by the parameter of `A`: [design-outside-signatures.md](design-outside-signatures.md), section 12.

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
- **Store:** `ParsedRows::put_row` silently replaces a row with the same key (`replace_crate.rs:104`). For type tables, make different values an error. Leave node tables alone. *Section 9 has the design, for all tables.*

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

## 9. The store: one key, two contents

Written 2026-12-29. Not built, because `replace_crate.rs` was being changed for rescans at the time.

**Today.** `ParsedRows::put_row` calls `rows.insert(key, vals)`. A second row with the same key takes the place of the first without a word. The parser refuses two contents for one type ID within a file (section 5), so this is left for a fault in a `transform_*` function, two items with one ID, or equal IDs from two files.

**Measured.** I logged each key that was written twice while storing 23 packages (`tokio`, `syn`, `serde`, `rayon`, `regex-automata`, `clap_builder`, `itertools`, `hashbrown`, `bytes`, `futures-util` and others, and `ploke-tui`, `ploke-db`, `syn_parser`) and in the tests of `ploke-transform`. No table got other values for a key. Only `type_contains_by_child` got equal rows again, 767 times, because its key has no `place`.

**Proposal.** An error in every table, not only in type tables as section 5 says. The measurement shows no table that needs the exception, and a lost function is as bad as a lost type.

```rust
// TransformError
#[error("two rows of `{table}` have the key {key:?} and differ in `{column}`")]
TwoContents { table: String, key: Vec<DataValue>, column: String },
```

- `put_row` uses `rows.entry(key)`: a new key is inserted, equal values are accepted, others are the error with the first column that differs. That is one lookup, as now, and a comparison only for a repeated key.
- The crate is then not stored at all, and what the database holds of it stays, as with every other error before `CrateUpdate::write`.
- The comment of `PutRow` says that a row takes the place of an earlier one. That stays true only for `Db<MemStorage>`, which writes at once and which tests use.
- Before merging, run it on all pinned packages. One that fails has shown a fault that is silent today.

**Other ways.** Only in type tables: weaker, and needs a list of tables that somebody has to keep. When the graphs of the files are merged: sees two nodes with one ID, but not what a `transform_*` function does wrong.

**The failing test**, for the tests in `replace_crate.rs`. It was run on 2026-12-29 and fails at `expect_err`:

```rust
#[test]
fn a_type_with_two_contents_is_refused() {
    let rows = ParsedRows::new().expect("the tables of the schema");
    let id = DataValue::Uuid(UuidWrapper(Uuid::nil()));
    let row = |is_mutable: bool| {
        BTreeMap::from([
            ("type_id".to_string(), id.clone()),
            ("lifetime".to_string(), DataValue::Null),
            ("is_mutable".to_string(), DataValue::from(is_mutable)),
            ("references_type".to_string(), id.clone()),
        ])
    };
    let table = "reference_type";
    rows.put_row(table, row(false)).expect("a new row");
    rows.put_row(table, row(false)).expect("the same row again");
    let error = rows.put_row(table, row(true)).expect_err("another content");
    let error = error.to_string();
    assert!(error.contains(table) && error.contains("is_mutable"), "{error}");
}
```

## 10. A database saved by an older ploke

Written 2026-12-29, built the same day; "As built" below says how it differs from the proposal. Each line of the table was seen before that, with a temporary test that saved a database, changed it, and loaded it with `load_db`.

| What is old in the file | `/load workspace` | What the user sees |
|---|---|---|
| The columns of a table, such as `array_type.size` | refused before the open database is touched | "Saved database … stores 'array_type' in a different layout than this version of ploke. Index the code again to replace it." |
| A table is missing, such as `type_part` | refused before the open database is touched | "Cannot find requested stored relation 'type_part'", without what to do |
| Only the meaning: type IDs made another way, `kind` of a lifetime | **loaded as if it were new** | that it was loaded |

- Any database from before step 5 is refused, since `array_type` changed there. The third line is what a later change without a new column would do, and what the change of `kind` in step 7 does now.
- `/load crates` reads the same way, but `handle_workspace_cmd` (`dispatcher.rs`) drops the error with `let _ =`, so the user sees nothing after "Attempting to load". *Read, not run through the command.*
- A database that loads is not usable either: F117.
- Both are repaired. `/load crates` did not even run, see F117.

**Proposal.** A number for the meaning of the stored rows.

- `DATA_FORMAT` in `ploke-transform/src/schema`, and a table `data_format` with one row that `create_schema_all` writes. Raise it when IDs or values change their meaning and no column shows it.
- `Database::import_from_backup` reads it first. Another number, or no such table, gives `DbError::BackupLayout` with the advice to index again. This also gives the second line of the table a message that helps.
- A test pins the number together with a hash of `source_to_rows.txt`. Whoever changes the expected rows then has to decide about the number.
- `/load crates` shows its error, as `/load workspace` does.
- Cost: all test databases are made again once, and saved workspaces are indexed again once. `STARTING_DB_CACHE_VERSION` of `ploke-eval` could later be this number.

**As built.** `FORMATS` in `ploke-transform/src/schema/data_format.rs` has one fingerprint for each format, and the number is the length of that list.

- The fingerprint is a hash of every value stored for the package of `source_to_rows.rs`, IDs and hashes included. A hash of `source_to_rows.txt`, as proposed, misses a change of IDs, since that file shows labels in their place: with one byte changed in how item IDs are made, only the new test failed. `inputs_hash` is left out, since it covers the folder.
- The test `the_data_format_is_known` prints the line to add. It asks to replace the last line instead if only the package in the test grew, so that nobody has to index again for that. This choice is left to whoever changes it.
- It sees what the package exercises, and not the embeddings.
- The number is not checked by `create_new_backup_default`, which restores a whole file. `ploke-eval` opens its cache with it, so `STARTING_DB_CACHE_VERSION` still has to be raised by hand; the test says so.
- Lost: storing the fingerprint itself as the format. Nobody could forget it, but every growth of the test package would make all users index again.

**Other ways.** Turn only a missing table into `BackupLayout`: smaller, needs no new databases, and leaves the silent case. Convert old databases: code for each change, while indexing again takes seconds.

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