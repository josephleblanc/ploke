# How items are identified, owned and looked up

For the owner to check, before any lookup changes. Written 2026-12-28 from the code at `f1ec33813`; the tables were checked with a
small package. Line numbers are from that commit.

## In the parser

Every item has its own ID type, grouped into sets. Relations accept only the sets that make sense, so a wrong edge does not compile
([ADR-013](../../../design/adrs/accepted/ADR-013-typed-node-ids.md), `parser/relations.rs`).

| Set (`ids/internal/mod.rs:1200`) | Members | Owned through |
|---|---|---|
| `PrimaryNodeId` | function, struct, enum, union, type alias, trait, impl, const, static, macro, import, module (and unresolved) | `Contains`: module → primary. In the block of a const or static also `InitializerItem`: const or static → primary |
| `AssociatedItemNodeId` | method, associated type, associated const | `ImplAssociatedItem`: impl → item; `TraitAssociatedItem`: trait → item |
| `SecondaryNodeId` | variant, field, generic parameter | `EnumVariant`, `StructField`, `UnionField`, `VariantField` |

- Until 2026-12-28 `const` and `type alias` were in two sets, and only the edge said which one applied. Associated ones now have their own ID types, so each kind is in one set.
- An impl has no `name` field. Its ID uses its text (generics, trait, self type) plus its position in the file.
- An item's ID is a hash of: crate namespace, file, module path, enclosing item, kind, name, and `cfg`. The enclosing item is why two
  `new` methods in one module have different IDs. The same method ID cannot be rebuilt from `crate::m::Lamp::new`, because the impl's position is needed.
- Only the parser can create these IDs ([ADR-014](../../../design/adrs/accepted/ADR-014-strict-private-typed-ids.md)). Turning them into a
  UUID is public (`ToCozoUuid`). There is no way back.

## In the database

| Item | Table | Its owner in the table | Its owner as an edge |
|---|---|---|---|
| Free function | `function` | `module_id` | `Contains` |
| Struct, enum, union, trait, static, macro | own table | none | `Contains` |
| Free const, free type alias | `const`, `type_alias` | none | `Contains` |
| Associated const, associated type | `assoc_const`, `assoc_type` (since 2026-12-28; before, `const` and `type_alias`) | `owner_id` | `ImplAssociatedItem`, `TraitAssociatedItem` |
| Method | `method` | `owner_id` (marked temporary) | `ImplAssociatedItem`, `TraitAssociatedItem` |
| Impl | `impl`: no name; `self_type`, `trait_type` point into the type tables | none | `Contains` |
| Module | `module`: `path` includes its own name; `file_mod` has a row only if it is a file | none | `Contains` |

`syntax_edge` stores `source_kind` and `target_kind`, but as the set for some ends (`Primary`, `AssociatedItem`) and not the exact kind.
`ploke-db` copies them when it retracts or exports rows, but no query uses them to tell items apart.

## Where the typing stops, and what was planned

Queries return a UUID and a table name chosen by the caller. The plan was to go further. The note in
`ploke-transform/src/transform/edges.rs:53-76` (Joseph, 2025-05-13) proposes storing discriminants for `AnyNodeId`, `PrimaryNodeId` and the
other sets, to make the typed IDs "type-safe on transforming into and out of the database, and make them less reliant on strings",
perhaps in separate relations. It leaves the design open until there is more experience with queries.
The owner recalls the same intention (2026-12-28, not certain): convert rows back into the types of `syn_parser` or `ploke-core`. They also
recall the lookups as rougher than ingestion, deferred when `ploke-eval` took priority, and methods as half function, half associated item. The same file lists planned
struct → impl and trait → impl edges. Neither was built.

## What the lookups rely on

`ANCESTOR_RULES_NOW` climbs `Contains`. `METHOD_NODE_ANCESTOR_RULE` adds the two associated-item edges. Despite its name, it covers consts
and types too. About 15 queries use these rules or a copy of them. They do three different jobs:

1. **Find the file of an item.** An item in an inline module must climb to the module that has a `file_mod` row. Climbing is right here.
2. **Reach an item inside an impl or trait.** Needs the second rule.
3. **Match a module path** (`graph_resolve_exact`, `resolve_nodes_by_canon`, `graph_resolve_edges`). Climbing is wrong here for
   items: `crate::Hidden` also finds `crate::tests::Hidden` (F59). A module is matched by its own path, `["crate", "m"]` with name `m`,
   which works only because each module counts as its own ancestor. A test depends on it.

Known mistakes with these rules:

| Where | Problem | State |
|---|---|---|
| Edit tool | Ignored the type in a method path (F58) | fixed `b59560aed` |
| `snippet_nodes_in_modules` | Dropped associated consts and types | caused by `b59560aed`, fixed `f1ec33813` |
| `collect_rebuild_sources` (`bm25_index/mod.rs:732`) | Uses the second rule only for methods, so keyword search never finds an associated const or type by itself. Skips rows it cannot read | all associated items covered since 2026-12-28; skipped rows open |
| Path lookups | Match enclosing modules (F59) | open |
| Shown paths | Use the impl's module, not the type's; (F60) | open; associated consts and types show their owner since 2026-12-28 |

The first three have the same cause: which set an item belongs to is not in the query's result or its Rust type, so each query has to
remember it.

## To check with the owner

- Is anything above wrong, or missing something that was deliberate?
