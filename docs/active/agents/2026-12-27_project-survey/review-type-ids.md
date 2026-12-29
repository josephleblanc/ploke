# Typed type IDs measured against the typed node IDs

The code is that of 56efd01a1. HEAD is now f2e879e34, which adds only RUN-wren.md. I changed nothing, ran no cargo command, and opened no `origin/nomon/*` branch.

"Read" means I traced it in the source and did not run it. "Pinned" means the current output is written down in a checked-in expected file, which I also did not run. "Proved" means `findings.md` says so.

Path prefixes:
- `SP` = `/home/dev/ploke/crates/ingest/syn_parser/src`
- `IDS` = `SP/parser/nodes/ids/internal`
- `TP` = `SP/parser/visitor/type_processing.rs`
- `V2` = `SP/resolve/type_resolution_v2.rs`
- `PT` = `/home/dev/ploke/crates/ingest/ploke-transform/src`
- `TG` = `PT/transform/type_graph.rs`
- `DB` = `/home/dev/ploke/crates/ploke-db`
- `ROWS` = `DB/tests/unit/source_to_rows.txt`

**Main results**
- The ID newtypes, the families and `TypeRelation` mostly meet the standard. The code before them (generation, insertion) and after them (`TypeUseRecord`, `insert_type_contains`, the reader) does not.
- The worst defect is that two different types can get one ID, and the second is then dropped silently (3.1).
- In `syn_parser` and `ploke-transform` the flag gates only tests. The type tables are always written. What the flag changes is import in `ploke-db`, expansion in `ploke-rag`, and checks in `ploke-eval`.
- Of the 29 tests that run only with the flag off, 21 have a same-named v2 case, 1 has its fact covered on another item, 2 are gaps, and 5 are covered only in part.

---

## 1. The standard

Lines are in `IDS/mod.rs` unless stated.

| # | Rule | Where |
|---|---|---|
| S1 | The inner ID is private; nobody outside the module reaches the base ID | 779-783, 803-804; ADR-014 points 1 and 3 |
| S2 | Constructors are restricted: `create` is `pub(in crate::parser::nodes)`, `base_id` is `pub(super)` | 790; 593, 701, 799, 1399 |
| S3 | One narrow newtype per kind | 865-976 |
| S4 | A category is a finite union of narrow IDs | doc 28-32, macro 578-746, uses 1213-1333 |
| S5 | Widening is total, so it is `From` | doc 130-138; 636-645, 664-669 |
| S6 | Narrowing is partial, so it is `TryFrom` with an error per category | doc 140-147; 649-682, 1892-1930 |
| S7 | If the proof is in the payload, refine with the payload, never from the ID alone | doc 149-161, 1647; disjointness 96-119 |
| S8 | A relation is a product of typed endpoints, one variant per kind | doc 163-189; `SP/parser/relations.rs` 130-260 |
| S9 | A failed refinement is an error at the boundary, not a broad ID plus a later runtime check | 185-189 |
| S10 | Generation returns an already typed ID, by exhaustive match on the kind | 455-478 |
| S11 | Shared behaviour goes through `AnyTypedId`, `TypedId`, `CategoricalTypedId` | 1139-1168 |
| S12 | The same pattern applies to types | 191-199 |

**Where the node side breaks its own rules**
- S2: `test_ids` (305-352) is not `cfg(test)` and is exported as `TestIds` (`SP/lib.rs:68`). Any crate can build any node ID with it.
- S2: every ID derives `Deserialize` (582, 782), so serde can build any ID.
- S1/S7: `base_id` is fully `pub` on refined generic-parameter IDs (1663) and `AnyGenericParamId` (1742), and `try_refine` for them is `pub` (1647). Any crate can pass a made-up kind.
- S3: `ItemKind::ExternCrate` gives an `ImportNodeId` (474-477), so the kind is lost.
- S9/S10: visitors generate `AnyNodeId` and then `.try_into().unwrap()`: `code_visitor.rs` 155, 254, 1079, 1869, 1937, 2121; `state.rs` 269-278, 305-314, 336-345.
- S5: the doc states `AssociatedItemOwnerId ⊆ PrimaryNodeId` and `SelfScopeOwnerId ⊆ PrimaryNodeId` (126-127), but there is no `From`. V2 736-742 converts by hand.
- Line 125 of the doc (`Primary ∩ Associated = TypeAlias ∪ Const`) has been false since d4bd5457c.
- S11: `define_category_enum!` types do not implement `CategoricalTypedId`. The type families do.
- `#![allow(dead_code)]` (line 1) hides endpoint sets that nobody uses. That is why unused sets on the type side gave no warning.

---

## 2. How the type side works

- **Kind** (`TypeKind`, `ploke-core/src/lib.rs` 921-984): input for the hash and proof for refinement. Not stored in the graph.
- **Refined ID** (`IDS/type_ids.rs` 207-220): 14 newtypes over `TypeId` (`NamedTypeId`, `SliceTypeId`, ...), each made by `try_refine(id, &kind)`.
- **Node** (`SP/parser/type_nodes/mod.rs` 27-42): the enum `TypeNode`, one payload struct per kind. Children are fields of a family type, so a `SliceTypeNode` cannot hold a trait bound as its element.
- **Family** (`IDS/type_families.rs` 618-904): a set of refined IDs.
  - `AnyTypeId`: all 14.
  - `OrdinaryTypeUseId`: all but `TraitBound`.
  - `OrdinaryTypeSourceId`: `Named`.
  - `TraitTypeSourceId`: `Named` or `TraitBound`.
  - `OrdinaryTypeTargetId`, `TraitTypeTargetId`: the definitions that a path may lead to.
- **Use** (`type_use`): "this owner has this root type in this role". Slot tables hold the position (parameter index, bound index, ...).
- **Owner**: the item, field, method or generic parameter where the type is written.
- **Role**: which place in the owner (`MethodParam`, `ImplSelf`, `WherePredicateBound`, ...).
- **`type_contains`**: parent type → child type, with kind and position.
- **`type_relation`**: a path type → its definition, `Ordinary` or `Trait`.

**Example:** `impl<T> S<T> { fn f(x: &[Option<T>]) -> Self }`

1. The visitor pushes the method as scope and walks the type depth first: `T` → `Option<T>` → slice → reference. Then the return type: `Self`, a `Named` with path `["Self"]`.
2. Each ID is a hash of the kind, the child IDs, the file and the scope (here the method).
3. V2 resolves each path type: `T` to the impl's parameter, `Self` through the impl's self type to `S`. `Option` has no target in the graph and is reported with cause `OtherCrate("std")`.

| Table | Rows |
|---|---|
| `named_type` | `T`, `Option`, `Self` |
| `slice_type`, `reference_type` | one each |
| `type_contains` | Option→T `Argument` 0; slice→Option `Element` -1; reference→slice `Referenced` -1 |
| `type_use` | (f, reference, `MethodParam`), (f, Self, `MethodReturn`) |
| `type_use_param_slot` | 0 for the first use; a `self` receiver would take 0 and move it to 1 |
| `type_relation` | T→parameter `T`; Self→struct `S`; both `Ordinary`. No row for `Option` |

---

## 3. Departures, worst first

### 3.1 Two different types, one ID, the second dropped (S7, S9)
- **Where:** `insert_typed_type_node`, TP 38-51, returns if the ID exists and never compares the payload. The child list in the hash is flat: parameters + return (TP 315-320), path arguments (TP 101-108).
- **Wrong row:** `fn g(a: fn(u8) -> u16, b: fn(u8, u16))`. Both have the same kind and children `[u8, u16]`. `b` points to the row of `a`, which says that `u16` is the return type. The same happens for two fields of one struct, since fields share the struct's scope.
- **Same collision:** `Fn(A) -> B` / `Fn(A, B)`; `Tr<A, Item = B>` / `Tr<A, B>`; `A<B>::C` / `A::C<B>`; `fn(u8, ...)` / `fn(u8)`; `dyn A + 'static` / `dyn A`; `Foo<'a>` / `Foo<'b>`; `A<3>` / `A<4>`; `?Sized` / `Sized`.
- **State:** the collision is read. The flattening behind it is pinned: `ROWS` 136-137 list the return type of `Fn(u8) -> u8` as `Argument` 1.
- **Fix, not parked:** on an existing ID compare the payloads and return an error if they differ. For the pairs after the first in the list, the payload itself has no field for the difference, so the comparison sees nothing until section 4 is fixed.
  - Tradeoff: an error refuses valid code until the hash changes; a report keeps the code but leaves a wrong row.
- **Parked:** what goes into the hash.
- The check is also a linear scan of all types on every insert.

### 3.2 `TypeUseRecord` and `insert_type_contains` have no endpoint types (S8)
- **Where:** TG 149-388; `new` 371-388; `insert_type_contains` 1013-1027; `transform_generic_bound_type_uses` 611 and `transform_where_predicate_type_uses` 641 take `AnyNodeId`.
- **What compiles:** `TypeUseRecord::function_param(module_id, some_node_id, 0)`, because `ToCozoUuid` is also implemented for node IDs (`PT/transform/mod.rs` 278-303). Swapping parent and child in `insert_type_contains` also compiles. So does any role with any slot, which fails only when read (`DB/src/type_graph.rs` 325 on).
- **Wrong row:** a module that owns a `FunctionParam` whose "type" is a struct's node ID.
- **State:** read. I found no such call today.
- **Fix:** one enum with typed endpoints per variant, from which role and slot follow, as `SyntacticRelation` does:
  ```rust
  enum TypeUse {
      FunctionParam { owner: FunctionNodeId, root: OrdinaryTypeUseId, index: u32 },
      ImplTrait { owner: ImplNodeId, root: TraitTypeSourceId },
      // ...
  }
  ```
  `TypeUseOwnerId`, `GenericParamOwnerId` and `GenericRelation` (`relations.rs` 68-125) already exist for this. `type_contains` can be derived from `TypeNode`, so no caller names parent or child.

### 3.3 `Self` is linked wrongly or not at all (S4)
- **Where:** `resolve_self_target` V2 342-367; `impl_for_self_context` 822-835.
- **Wrong row:** `struct T; impl<X> Tr for X { .. }` is fine, but `struct T; impl<T> Tr for T { fn f() -> Self; }` links `Self` to `struct T`. The function goes straight to the module lookup and skips the type-parameter lookup of V2 225.
- **Missing row:** `struct Node { next: Option<Box<Self>> }` is reported as `NeedsTypes`, because only impls are handled. `SelfScopeOwnerId` (`IDS/mod.rs` 1299-1310) covers struct, enum, union, trait and impl, and nobody uses it.
- **State:** read.
- **Fix:** match on `SelfScopeOwnerId`; for an impl, resolve its self type through `resolve_ordinary_source`.

### 3.4 Bounds of an associated type belong to the trait (S8)
- **Where:** `SP/parser/types.rs` 35-46; `code_visitor.rs` 2258-2293; V2 1299-1306; TG 495-506. The bound is identified by index plus name string.
- **Wrong row:** `struct U; trait Tr { type Out<U>: Into<U>; }` links `U` to the struct, since the lookup runs in the trait's scope.
- The stated reason, that associated types are not graph owners yet, is gone since `AssocTypeNodeId` (d4bd5457c).
- **State:** the wrong link is read; the trait as owner is pinned (`ROWS` 152).
- **Fix:** move the bounds into `AssocTypeNode` and use its ID as owner. The convenience path from the trait can be a query.

### 3.5 Defaults and const-parameter types have no `type_use` row (S9)
- **Where:** TG 617-619 (`else { continue }` and `..`). The resolver does link them (V2 1537-1556).
- **Missing row:** `struct S<X = Foo>` and `struct S<const N: MyInt>` are not found by "who uses `Foo`" or "who uses `MyInt`".
- **State:** read; KL-008 lists it.
- **Fix:** two roles. `GenericRelation::TypeDefault` and `ConstParamType` already name them.

### 3.6 `is_fully_qualified` means two things (S3)
- **Where:** for a named type it means "has a `<T as ..>` qualifier" (TP 231). For a trait bound and for a projection's trait it means "starts with `::`" (TP 173, 182, 221). `Type::Path` marks a leading `::` in a third way, with an empty first segment (TP 195-198). V2 407 returns `None` whenever the flag is true.
- **Missing row:** in edition 2015, `fn f<T: ::a::Tr>()` is never linked, while `x: ::a::S` is.
- **State:** read.
- **Fix:** remove the flag. Store a leading `::` one way everywhere; `qualified_self.is_some()` already says the other thing. This changes the hash input, so it touches the parked topic.

### 3.7 A where-bound on the impl's parameter is missed
- **Where:** `direct_type_param_subject`, TG 679-710, looks the name up again among the item's own parameters.
- **Missing row:** `impl<T> S<T> { fn f(&self) where T: Clone }` gets no `WhereGenericParamBound` row for `T`.
- It also scans the whole type graph for each predicate.
- **State:** read. **Fix:** use the `TypeRelation` that V2 already computed.

### 3.8 Arguments of a projection's trait are stored twice
- **Where:** TP 193-194 collects over the whole path, 207-213 again over the trait part.
- **Extra row:** `<T as Into<U>>::Out` gives `U` as an argument of the projection and of `Into`.
- **State:** read. I found no test that expects it. **Fix:** collect only after `qself.position`.

### 3.9 Bound indices are counted in two ways
- **Where:** after dropping lifetimes in `state.rs` 250-253, 361-393 and `code_visitor.rs` 2300-2320; before dropping them in `code_visitor.rs` 2274-2275.
- **Wrong row:** `Clone` in `T: 'static + Clone` is bound 0; in `type X: 'static + Clone` it is bound 1.
- **State:** read. **Fix:** count source positions everywhere, or store lifetime bounds.

### 3.10 Generation returns a raw `TypeId` (S10)
- **Where:** `generate_type_id`, `IDS/mod.rs` 492-537; then `try_refine(..).expect(..)` 14 times in TP (136, 176, 250, 269, 279, 292, 321, 342, 349, 360, 389, 416, 425, 437). `trait_source_from_ordinary` can panic (TP 154-159).
- **What compiles:** a `SliceTypeId` refined from a reference kind; it panics at run time. Kind and payload are also built separately, so `is_mutable` can differ between hash and node.
- **State:** read; no wrong call today.
- **Fix:** one constructor per node kind that takes the payload and returns the node with its typed ID.

### 3.11 `extern crate foo;` stores a type named `foo`
- **Where:** `code_visitor.rs` 2742-2760 ("TODO: Figure out what the heck this is all about"), and the syn1 visitor near 2844.
- **Wrong row:** a `named_type` with path `["foo"]` that no use refers to. **State:** read.
- **Fix:** delete the block.

### 3.12 The base ID is public (S1)
- **Where:** target families, `type_families.rs` 457 and 530, `pub fn base_id -> NodeId`; `ToCozoUuid` for bare `TypeId`, `PT/transform/mod.rs` 299.
- **What compiles:** any crate turns a target into a raw `NodeId`. I found no caller outside `syn_parser`.
- **Fix:** `pub(super)`, and drop the `TypeId` impl.

### 3.13 Roles are written in one list and read in another
- **Where:** private enums TG 24-98; public enums with `from_str` in `DB/src/type_graph.rs` 20-173.
- **What compiles:** a role added only to the writer; reading the row is then a runtime error. This has happened once: the May review found `QualifiedSelf`/`QualifiedTrait` missing from the reader.
- **Fix:** one public enum in `ploke-transform`, which `ploke-db` already depends on.

### 3.14 Conversions do not match the stated inclusions (S5, S6)
- `TypeSourceId` → `TraitTypeSourceId` is a `TryFrom` that cannot fail (`type_families.rs` 854-864).
- No `From<OrdinaryTypeDefId> for OrdinaryTypeTargetId` and no `From<TypeSourceId> for AnyTypeId`.
- Unused outside definitions, exports and tests: `TypeSourceId`, `OrdinaryTypeDefId`, `TypeUseOwnerId`, `SelfScopeOwnerId`, `GenericRelation`, `AnyGenericParamId`, `ConstGenericParamNodeId`, `LifetimeGenericParamNodeId`.
- **Fix:** use the sets that 3.2-3.5 need, delete the rest.

### 3.15 Smaller ones
- **Kinds flattened in roles:** free and associated consts share `ConstType`; aliases and associated types share `TypeAliasTarget` (TG 579-609). Only the owner tells them apart.
- **`ArrayTypeNode.size`** is an `Option` that is always `Some`.
- **`generic_lifetime.kind` and `generic_const.kind`** are always `"Type"` (F108, proved).
- **Limits:** 128 pending items and 4096 steps per type (V2 57-58) refuse valid code, with an error. Example: a function-pointer type with more than 128 parameters.

### Only taste
Repeated macro arms; hand-written `Display` and `Error` (the node side has them too); aliases in `type_slots.rs`; `let _ = insert_..` 14 times; stored kind strings made with `stringify!` and `{:?}` (`PT/schema/edges.rs` 431-454); the outdated doc of `generate_synthetic` (`ploke-core/src/lib.rs` 326-331).

### Parked, written up only
- The hash uses the derived `Hash` of `TypeKind` (`ploke-core/src/lib.rs` 389). Rust does not promise that it is stable across compiler versions or platforms.
- The child list has no positions or labels, which causes 3.1.
- The scope is the last of `primary, assoc, secondary` chained (`IDS/mod.rs` 511-526), so any secondary scope wins over an inner primary one.

---

## 4. What is dropped without an error

### Parser
| Where | What is lost | Rust that is affected |
|---|---|---|
| TP 97 `_ => {}` | lifetime and const arguments, named consts | `Foo<'a>`, `A<3>`, `Tr<N = 3>` (F108, proved) |
| TP 85-87 | the name, and its generics | `Iterator<Item = u8>` becomes `Iterator<u8>` (F108; `ROWS` 139) |
| TP 89-95 | the name; the bound becomes an argument `impl Debug` | `Iterator<Item: Debug>` |
| TP 101-108 | parameter or return; `Fn()` or `Fn` | `Fn(A) -> B` |
| TP 297-320 | `...`, `for<'a>` | `unsafe extern "C" fn(u8, ...)`, `for<'a> fn(&'a u8)` |
| TP 165-187 | `?`, `for<'a>` | `T: ?Sized` is stored as a bound `Sized`; `for<'a> Fn(&'a u8)` |
| TP 381-382, 410-411 | lifetime bounds; through `_`, everything else | `dyn Tr + 'a`, `impl Tr + use<'a, T>`, `~const Tr` |
| `state.rs` 379-381 | the whole predicate, subject included | `where Vec<Foo>: 'static` |
| `state.rs` 389, 390, 424 | lifetime predicates, unknown predicates and bounds | `where 'a: 'b`, `T: 'a` |
| `state.rs` 324-353 | the default of a const parameter | `const N: usize = 3` (F108) |
| `state.rs` 361-393 | `for<'a>` of a predicate | `where for<'a> &'a T: Tr` |
| `code_visitor.rs` 1874 | the `!` | `impl !Send for X` is stored as `impl Send for X` |
| `code_visitor.rs` 163-171 | variadic | `fn printf(fmt: *const c_char, ...)` |
| `code_visitor.rs` 2287, 2309-2317 | lifetime bounds | `type X: 'static`, `trait T: 'static` |
| `code_visitor.rs` 961, 1001, 2020, 2255 `_ => {}` | unparsed foreign, impl and trait items | syntax `syn` keeps as verbatim |
| `code_visitor_syn1.rs` 2372-2406 | the same as `state.rs` | the same, edition 2015 fallback |
| `SP/parser/utils.rs` 371 | const default (`default: None`) | `const N: usize = 3` |
| `SP/parser/utils.rs` 395 | `WherePredicate::Eq(_) => None` | `where A = B`, not valid Rust today |

### Resolver, transform, reader
| Where | What is lost | Example |
|---|---|---|
| V2 285-287 | `Ok(None)` without an entry when there is no module | seems unreachable after the filter at 883 |
| V2 846-848, used at 393 | a user type named like a primitive, reported as builtin | `struct f16; fn f(x: f16)` |
| V2 1558 | lifetimes | `<'a: 'b>` |
| V2, whole report | unresolved types are reported but have no stored row | `Option` in section 2 |
| TG 617-619 | defaults and const-parameter types | 3.5 |
| TG 684-693 | the impl's parameter | 3.7 |
| `PT/transform/type_node.rs` 66-69 | a length that is not a plain integer | `[T; N]`, `[u8; 4usize]`, `[u8; 1_024]`, `[u8; 1 + 2]` → Null (`ROWS` 130) |

The two worst are `?Sized` and `impl !Send`: they store the opposite of the source.

---

## 5. The feature flag

### 5.1 Every use, and what differs

**Definitions:** `syn_parser/Cargo.toml` 97 (empty), `ploke-transform` 37, `ploke-db` 56, `ploke-rag` 31, `ploke-tui` 123 (in `default`) and 133-137, `ploke-eval` 54, `xtask` 10-13.

| Where | Off | On |
|---|---|---|
| `syn_parser`, `ploke-transform`, code that is not test code | no `cfg` | the same; type tables are always built |
| `syn_parser` tests: `src/lib.rs` 642-699; `tests/common/mod.rs` 4, 12, 30, 32, 281, 571; `common/type_relation_resolution.rs` 1; `repro/success/mod.rs` 3; `nodes/mod.rs` 77, 79; `uuid_phase3_resolution/mod.rs` 1-26; `type_relations_v2.rs` 1 | do not compile (F110, proved) | v2 tests run; `type_alias`, `unions`, `type_use_resolution` are off |
| `DB/src/database.rs` 1206-1218 | plain import takes every table | plain import drops 9 `type_use*`, `type_contains`, `type_relation` tables (list 59-75) |
| `DB/src/database.rs` 1221-1233 | typed import is an error | typed import takes every table |
| `DB/tests/unit/mod.rs` 5, 9; `type_graph_queries/mod.rs` 1 | not compiled | run |
| `ploke-rag/src/core/mod.rs` 17, 88, 147, 203, 218, 703, 810 | no type-context expansion | expansion on, degraded if the tables are empty |
| `ploke-rag/src/core/unit_tests.rs` 19-756, 1645-2010 | not compiled | run |
| `ploke-tui/src/tools/request_code_context.rs` 367-1224 | not compiled | run, with `test_harness` |
| `ploke-eval`: `prototype1_state/run/core.rs` 1692-1713, 6468 | no stale-database check | check and its test |
| `ploke-eval`: `runner/artifacts.rs` 2504, `runner/tests.rs` 1220 | cache key says `false` | says `true` |
| `xtask/src/main.rs` 864, 904, 916, 998 | `--all` and `--snapshots` run, then start a child with the flag | those two refuse to run |

**Three facts that matter for the plan**
- `ploke-eval` depends on `ploke-tui` with its default features (`ploke-eval/Cargo.toml` 26). Its `ploke-db` and `ploke-rag` therefore already have the flag on, while its own `cfg!` says off. Its cache metadata records `typed_type_graph: false` for typed databases, and the stale-database check is compiled out. Read.
- Three tests use the `fixture_nodes_canonical` snapshot as "a database without type rows": `ploke-rag` `unit_tests.rs` 1664, `ploke-tui` `request_code_context.rs` 391, `ploke-eval` `core.rs` 6486. The pipeline now always writes those rows (`test-utils/src/lib.rs` 241-286), so they fail once that snapshot is regenerated. The snapshot is not in this checkout. Read.
- Docs that say the flag changes the transform are outdated: `docs/book/src/crate-guide/ploke-transform.md` 26 and 44, `syn-parser.md` 46, and the comment at `database.rs` 1202 about `resolved_type_use`.

### 5.2 Ordered plan

1. **Port the 5 alias and union tests** to `TypeNode`, and add the 2 missing resolver cases (5.3). Risk: none for product code.
2. **Turn it on in `syn_parser` and `ploke-transform`.** Remove the `cfg`s in the tests. Ask the owner before deleting `type_use_resolution.rs` and its helper.
   - Choice: a default feature that gates nothing, or no flag in these two crates. I would remove it there; a flag without effect misleads. Other crates' feature lists name it and must change in the same commit.
3. **Give the three tests of 5.1 a database that is really old:** remove the type rows in the test instead of relying on a snapshot.
4. **`ploke-db`:** default on. It uses `ploke-transform` with `default-features = false`, so its flag must keep naming `ploke-transform/typed_type_graph` for as long as that flag exists. Then replace the plain/typed split by one import.
   - Can break: snapshots that lack the type tables. `import_from_backup` asks for the columns of each table (1981-1991) and fails if one is missing. Regenerate them first. Tests that count tables or rows may change.
5. **`ploke-rag`:** default on. Search results gain expanded entries, so tests with exact counts or token budgets can change when run with `-p ploke-rag`. `ploke-tui` already behaves this way.
6. **`xtask`:** with the flag on by default, `fixtures regenerate --all` and `ensure --snapshots` refuse to run. Do both passes in one process and drop the child. Must land together with step 4 if xtask gets the flag through unification: `cfg!` there reads xtask's own feature, so it changes only when xtask's default does.
7. **`ploke-eval`:** leave its own flag off, as asked, but decide on the wrong cache metadata. Its database cannot really be "off" while it uses `ploke-tui`'s defaults.
8. **Docs:** the pages above, `BACKUP_DB_FIXTURES.md` 79-103, 153-156, 247-249, 373, `TYPE_RESOLUTION_COVERAGE.md`, KL-008.

The fixes of section 3 that change rows (3.1-3.8) are best done before step 4, so snapshots are regenerated once.

### 5.3 The tests that run only with the flag off

All 29 are in `syn_parser`. No other crate has one. Today they run in neither setting.

**`type_use_resolution.rs`, 24 tests**

| Old test | With the flag on |
|---|---|
| 4 of 5 `fixture_types_*`: imported point param, imported math param, imported math return, nested imported point param | covered: `fixture_types_v2_*`, same names |
| `fixture_types_nested_imported_math_operation_function_return` | **gap.** v2 has the nested param and the non-nested return, not this one |
| `fixture_nodes_simple_struct_new_self_return` | fact covered on another item: `fixture_conflation_v2_inner_struct_self_return` (there the impl is generic) |
| The other 14 `fixture_nodes_*`: 4 impl cases, 5 supertrait cases, 3 aliases, 2 consts | covered: `fixture_nodes_v2_*`, same names |
| `fixture_conflation_imported_top_level_trait_impl_trait` | covered, same name |
| `.._impl_trait_complete_slot` | **gap.** The trait is covered; the `T` in `TopLevelTrait<T>` → the impl's parameter is not |
| `fixture_conflation_inner_struct_self_return` | covered, same name |
| `fixture_conflation_nested_generic_field_complete_slot` | covered, same name |

The old cases also set `expect_resolved_type_id: true`. v2 has no such check; I did not read the old helper to see what it asserted.

**`type_alias.rs` and `unions.rs`, 5 tests**

| Old test | With the flag on |
|---|---|
| `test_type_alias_simple_id_macro` | partly: `ROWS` 122 has name, doc, visibility, type and hash of an alias. No test on parser fields or ID regeneration |
| `test_type_alias_generic_container_macro` | the same; the parameter count is not covered |
| `test_display_mapping` | partly: `named_generic_arguments_preserve_order` and `type_alias_target_root_type_use_is_queryable` cover the two arguments and the root. Parameters `K`, `V` without bounds are not covered |
| `test_display_container` | partly: v2 covers where-bounds of an alias. An inline bound on an alias parameter is not covered |
| `test_union_node_int_or_float_paranoid` | mostly: `ROWS` 14-15, 63, 117-118, 229 have the union, its fields, their types and relations. Public fields are not covered |

The same two files hold 5 more tests behind `not(type_bearing_ids)`, which is a different flag: `test_type_alias_node_simple_id_paranoid`, `.._displayable_container_paranoid`, `test_other_type_alias_nodes`, `test_union_node_generic_union_paranoid`, `test_other_union_nodes`. Turning this flag on does not bring them back.

---

## 6. A split without shared files

| Part | Files | Fixes |
|---|---|---|
| A | `IDS/**`, `SP/parser/relations.rs` | 3.10 (generation), 3.12, 3.14, node-side breaks |
| B | `TP`, `type_processing_syn1.rs`, `type_nodes/`, `types.rs`, `state.rs`, `code_visitor*.rs`, `assoc_items.rs`, `supported_syntax.rs`, `utils.rs` | 3.1, 3.4 (parser), 3.6 (parser), 3.8, 3.9, 3.11, parser drops |
| C | `V2`, `unresolved.rs` | 3.3, 3.4 (scope), 3.6 (lookup), limits |
| D | `TG`, `PT/transform/{mod,type_node,secondary_nodes}.rs`, `PT/schema/{edges,types}.rs` | 3.2, 3.5, 3.7, array length, F108 kinds, the public role enum |
| E | `ploke-db`, `ploke-rag`, `ploke-tui`, `test-utils`, `xtask`, all `Cargo.toml`, docs | 3.13 (reader), the flag |
| F | `syn_parser/tests/**` | the ported tests, new cases |

**Order**
1. F's ports can start at once.
2. A next, small and alone, because B, C and D use its types.
3. B, C and D in parallel, with two agreements made first: the new payload fields (B gives, C and D read) and the owner of associated-type bounds (B, C, D).
4. E last. New roles from D need E's reader, so those two merge together.

`ROWS` lies in E's crate but changes with every fix in B and D. Give it one owner who updates it at each merge.

---

## 7. State after steps 1 to 7 (2026-12-29)

TM is `syn_parser/tests/uuid_phase3_resolution/type_meaning.rs`, TF is `ploke-db/tests/unit/type_facts.rs`, `ROWS` is `ploke-db/tests/unit/source_to_rows.txt`, and "round trip" is `syn_parser/src/parser/visitor/type_round_trip.rs`, which prints each node and compares it with the source.

| Finding | State | Proof, or what is left |
|---|---|---|
| 3.1 two types, one ID | repaired in the parser; **open in the store** | TM `one_id`, all; TF `fn_pointer_alone`, `fn_pointer_second`, `path_arguments`. Two contents for one ID fail the file (`an_id_with_two_contents_fails_the_file`). The store still replaces a row silently: section 9 of `design-type-ids-wren.md` |
| 3.2 no endpoint types | repaired in step 7 | The compiler: `TypeUseRecord` takes one kind of owner and one family of types for each role, and `TypeContainsSchema::insert_relation` takes a parent and a `ChildTypeId`. `ROWS` did not change |
| 3.3 `Self` | repaired | TM `self_type`, all |
| 3.4 bounds of an associated type | repaired | TM `names::assoc_bound`, `one_id::assoc_bound_ids`; TF `assoc_bound_owner` |
| 3.5 defaults, types of const parameters | repaired | TF `default_use`, `const_use`, `declaration_roles` |
| 3.6 `is_fully_qualified` | repaired | TM `names::global_type`, `global_bound`, `global_qualifier`, `library_bound` |
| 3.7 where-bound on the impl's parameter | repaired | TF `impl_parameter`, `self_parameter`, `trait_parameter`, `own_parameter`, `other_subject` |
| 3.8 arguments of a projection twice | repaired | TM `parts::projection_arguments`; TF `projection_rows` |
| 3.9 indices of bounds | repaired | TF `bound_index`, `lifetime_bounds`, `predicates` |
| 3.10 raw `TypeId` | repaired | The compiler: only `SyntaxNode::new` makes an ID. `trait_source_from_ordinary` still has a `panic!`; both callers pass a plain path, so it cannot be reached |
| 3.11 `extern crate` | repaired | TM `parts::extern_crate`; TF `extern_crate` |
| 3.12 base ID is public | repaired in step 7 | The compiler: `base_id` of the target families is visible only beside the IDs, and a raw `TypeId` can no longer be written to the database |
| 3.13 roles in two lists | repaired | One list, `type_use_roles!`, that `ploke-db` reads |
| 3.14 conversions | in part | `TypeSourceId` to `TraitTypeSourceId` is a `From` since step 7. **Open:** `TypeSourceId`, `OrdinaryTypeDefId`, `TypeUseOwnerId`, `GenericRelation`, `AnyGenericParamId`, `ConstGenericParamNodeId` and `LifetimeGenericParamNodeId` are used by nothing. They are the owner's design of 2026-05-04 (`271a9ce4c`), so removing them is a question |
| 3.15 `kind` of lifetimes and consts | repaired in step 7 | `ROWS`, seen to fail before |
| 3.15 array length | repaired | TM `parts::array_lengths`; TF `literal_sizes`, `expression_sizes` |
| 3.15 shared roles | **open** | A free and an associated const share `ConstType`, an alias and an associated type `TypeAliasTarget`; only the owner tells them apart. New role names would change stored rows and queries |
| 3.15 limits of the resolver | **open** | 128 pending items and 4096 steps, with an error. No downloaded package reaches them. Raising them accepts more, so it is a question |
| 4 lost by the parser | repaired, but for one | Round trip; TM `parts`, `names::primitive_name`, `primitive_order`; TF `bound_rows`, `words_before_fn`, `words_before_impl_and_trait`, `default_of_const`, `pointer_parts`, `predicates`. **Open:** foreign, impl and trait items that `syn` keeps as verbatim are skipped (`code_visitor.rs`, three `_ => {}`). An error would refuse packages that parse today, so it is a question |
| 4 `where A = B` | repaired | `no_edition_reads_a_predicate_of_equality` |
| 4 lost after the parser | in part | **Open:** no stored row for an unresolved type; no link for the lifetimes of `'a: 'b`; `N` in `A<N>` is stored as a type (TM `names::const_argument`, ignored) |
| 5.3 tests that run only without the feature | repaired | TM `resolver_cases::math_operation_return`, `trait_argument`; `visitor/item_types.rs` for aliases and unions |

---

## Not read, or only in part
- `DB/src/type_graph.rs` from about 460 on and `fixed_rules.rs`: only function names and matches.
- `tests/common/type_use_resolution.rs`, and the bodies in `common/type_relation_resolution.rs`: only signatures.
- `code_visitor.rs` and `code_visitor_syn1.rs`: only the parts named; for syn1 the impl and trait parts were not read.
- The gated tests in `ploke-rag`, `ploke-tui` and `ploke-eval`: a few, not each body.
- May review: reviewer A and the synthesis in full, B and C by headings.
- I did not check that the `ROWS` test passes, or which tests fail with new defaults.

### Critical Files for Implementation
- /home/dev/ploke/crates/ingest/syn_parser/src/parser/visitor/type_processing.rs
- /home/dev/ploke/crates/ingest/ploke-transform/src/transform/type_graph.rs
- /home/dev/ploke/crates/ingest/syn_parser/src/parser/nodes/ids/internal/type_families.rs
- /home/dev/ploke/crates/ingest/syn_parser/src/resolve/type_resolution_v2.rs
- /home/dev/ploke/crates/ploke-db/src/database.rs