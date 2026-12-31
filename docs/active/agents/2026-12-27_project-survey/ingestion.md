# Ingestion and the data model

How source becomes a graph, which rules must hold, what depends on them, and what was deliberate. Read it before changing
`syn_parser`, `ploke-transform`, or the rescan in `ploke-tui`.

Written 2026-12-28 from the code at `f1ec33813`, the accepted ADRs, the KL notes and the bug notes. This replaces a much
shallower page. F-numbers refer to [findings.md](findings.md). Companion pages: [item-identity.md](item-identity.md) for
owners and lookups, [design-history.md](design-history.md) for what was tried and dropped.

How sure each statement is:

- No mark: read in the code.
- **Ran:** seen in a run on a small package.
- **Unconfirmed:** not checked. All of these are listed at the end.

## 1. The pipeline

| # | Stage | Code | Result |
|---|---|---|---|
| 1 | Read `Cargo.toml`, find targets and `.rs` files | `syn_parser/src/discovery/` | `CrateContext` |
| 2 | Parse every file on its own, in parallel | `parser/visitor/mod.rs`, `code_visitor.rs` | One `ParsedCodeGraph` per file |
| 3 | Build one module tree per target, over one shared graph | `ParsedCodeGraph::merge_targets`, `resolve/module_tree.rs` | Merged graph, one `ModuleTree` per target |
| 4 | Remove files that no target reaches | `ParsedCodeGraph::prune` | Pruned graph |
| 5 | Link type and trait names to local definitions | `resolve/type_resolution_v2.rs` | Type relations |
| 6 | Write rows | `ploke-transform/src/transform/mod.rs` | Cozo tables |
| 7 | Only with `PLOKE_COMPILATION_UNION=1`: record which items belong to which target | `transform/union_crate_masks.rs` | `compilation_unit*` tables |

Stages 5 and 6 both run in `transform_parsed_graph`. A crate can therefore parse and still fail to be stored.

**Stage 2 sees one file at a time. That is deliberate:** it is what allows parsing in parallel. While visiting a file, the
parser cannot know its real module path, its `mod` line, or anything in another file. Whatever needs those belongs in stage 3 or later.

### Stage 2: one file

1. Edition 2015 is parsed with `syn` 1 and visited by a separate copy, `code_visitor_syn1.rs`. Other editions use `syn` 2.
   A change to one visitor usually needs the same change in the other.
2. `supported_syntax::check_file` rejects types and `cfg` conditions the graph cannot represent. The visitors cannot return
   errors, so **anything that should fail must be checked here, before visiting**.
3. The file's module path is guessed from its place under `src/` (ADR-005). `#[path]` is corrected in stage 3.
4. For each item: evaluate `cfg`, make the ID, enter the item's scope, visit its types and generics, leave the scope, then add
   the node and its `Contains` edge.

All targets are parsed: library, binaries, tests, examples and benches (F68). If a file that only a test, example or bench uses cannot be parsed, the error is kept in `ParsedFiles`, and stage 3 decides.

Files that a `mod` line names and that discovery did not list, for example beside a library outside `src/`, are parsed in a further parallel round. Files outside the package are not read (F99).

### Stage 3: the module tree

Since 2026-12-28 (proposed [ADR-026](../../../design/adrs/proposed/ADR-026-follow-mod-declarations-to-files.md)), `build_module_tree_from_root_module` does this:

1. From the root file of a target, follow each `mod foo;` to its file, as rustc does, with `#[path]` and inline modules taken into account. A module's path is that of the declarations that lead to it.
2. A test, example or bench that cannot be read or built is left out and listed in `skipped_targets`, and the user gets a message. For a library or a binary it is an error.
3. Build the tree from the reached modules only, under those paths. Files that no declaration reaches are left out of the tree and the graph.
4. Link imports. When all trees are there, one pass (`link_imports`) follows other imports, glob imports and the name of the package's library. The library's tree goes first.

Before, files were matched by a path guessed from their place on disk and corrected afterwards. That lost files without a message, for example a module declared inside a file mounted with `#[path]`.

## 2. The data model

### Items and their owners

| Item | Where the parser keeps it | Edge from its owner |
|---|---|---|
| Function, struct, enum, union, type alias, trait, impl, const, static, macro, import, module | Its own list in the graph | `Contains`, from the module |
| Method, associated const, associated type | **Only** inside `ImplNode` or `TraitNode`: `methods`, `assoc_consts`, `assoc_types` | `ImplAssociatedItem` or `TraitAssociatedItem` |
| Field, variant, generic parameter | Inside the owner's node | `StructField`, `EnumVariant` and similar |

`associated_items()` on an impl or a trait gives all three kinds. Until 2026-12-28 associated consts and types were in the lists of free ones, and code that expected them on the impl
missed them, which caused F61.

- An associated const has an `AssocConstNodeId` and a free one a `ConstNodeId`, and the same for types. Each belongs to one set, so confusing the two does not compile. rustc separates them the same way (`AssocConst`, `AssocTy`).
- `Contains` comes only from modules, by its type.
- An item in the block of a const or static, as in `const _: () = { impl … }`, has two edges: `InitializerItem` from the const or static, and `Contains` from the nearest module.
  The first says who sees its name: only the block. The second keeps the way to the file, on which the queries below rely.
- `Contains` stops at a `mod foo;` line and does not continue into the file. About 15 queries in `ploke-db` climb `Contains` until
  they reach a file, and rely on this. The link from the line to its file is a different relation.
- A trait's `type Item;` without a default has a node without a type. Its bounds are kept on the trait, with the position and name of the item.
- Items inside executable code have no nodes: function bodies, closures, and blocks deeper in the value of a const or static (ADR-024). Items directly in the block that is the value are.
- A `use` line counts in a module and in the block of a const or static. Elsewhere it is ignored, since what is around it is not modelled either (archived phase 2 note 9).

### IDs

Each kind has its own ID type, and relations accept only the kinds that make sense (ADR-013). Only the parser is meant to create
them (ADR-014).

An ID is a hash of: crate **name**, **file path inside the package**, module path, enclosing item, kind, name, and `cfg` text.

| Change | Does the ID change? |
|---|---|
| Edit an item's body, or add code above it | No, except as below |
| Add code above an **impl** | No, since 2026-12-28 (F51) |
| Add an impl with the **same header** above an impl | Yes. Impls with equal headers in one module are numbered in order |
| Add another `const _` above a `const _` | Yes. They are numbered in order within a file |
| Same code in a different folder | No, since 2026-12-28. Two copies in one database are refused |
| New version of the same crate | No, if the folder is the same |

Repeated macros and imports are numbered. Any other two items for which all those inputs match are refused with an error that names both (F52). Before 2026-12-28 nothing reported this in a
normal build. A linear check also refuses a relation that is there twice, always and not only with the `validate` feature.

### Hashes

| Hash | Of what | Ignores | Used for |
|---|---|---|---|
| `TrackingHash` | Tokens of an item, or of a whole file | Comments and formatting | Noticing a changed item |
| `FileHash` | The file's bytes | Nothing | Noticing a changed file; checking a file before reading or writing by position; text patches |

**A token hash cannot protect byte positions**, which was F62 below. ADR-017 proposed a byte hash for this, now stored as
`file_mod.file_hash`. ADR-018 instead relied on the token hash and says it detects formatting changes; it does not.

### Types

A use (`a: S`) has a `TypeId`; a definition (`struct S`) has a `NodeId`. Each use is a tree: `type_use` joins the owner and slot to the root type,
`type_contains` joins a type to the types inside it, and `type_relation` joins a named type to its definition. The same type twice in one item is one node, and
`type_use` records each place; another item gets its own node. Resolution links a node to its definition only when both ends are proved. Unresolved, external and built-in types produce no row and no report (F31). That was deliberate, but a gap in ploke
and a type from `std` look the same.

### In the database

- A table's key is its columns named in `ID_KEYWORDS`, plus those in `keyed_by`. If two rows share a key, the later one silently replaces the earlier (F38).
- Every row keeps its history. See the [Cozo guide](../../../dependency_details/cozo/time-travel-in-ploke.md).
- The rows of a crate are collected in memory, compared with the stored ones, and the differences go to the database in one transaction.
- The links of the module trees are stored with the other edges since 2026-12-28: `ResolvesToDefinition` and `CustomPath` from a `mod` line to its file, and `ImportedBy` from an item to an import (F39).

## 3. What happens after an edit

`scan_for_change_target` in `ploke-tui/src/app_state/database.rs`:

1. Hash the crate's source files, build script and every `Cargo.toml` from its folder upwards, and compare the result with the hash stored at the last parse
   (`crate_context.inputs_hash`). If they are equal, stop.
2. Otherwise parse the whole crate and store it with the function a full index uses, `Database::store_crate`. It collects the rows of the parse in memory, compares them
   with the crate's stored rows, and writes only the differences, in one transaction.
3. Drop the embeddings and keyword rows of removed items and of all items in changed files, then ask for those to be made again.

So after either one, the rows of the crate are those of a fresh index. Until 2026-12-28 the rescan worked out for itself which items to replace, and lost or kept the wrong ones:

| Change | What happened before | Finding |
|---|---|---|
| Any code change in a file | Every associated const and type in that file disappeared | F61 (fixed) |
| Only a comment or formatting | Not noticed; an edit could hit the wrong code | F62 (fixed) |
| A file deleted, or added | Its items stayed, or were not added | F63 (fixed) |
| Code moved or deleted, then a full index without a scan | Old rows stayed; a moved impl was stored twice | F66 (fixed) |

This matters most for the loop, which edits, rescans and then looks things up.

## 4. Rules that must hold

"Types" means breaking the rule does not compile. "Run time" means it fails with an error or panic. "Nothing" means only care protects it.

| # | Rule | Enforced by | Holds? |
|---|---|---|---|
| 1 | An edge joins only the kinds it is meant for | Types | Yes |
| 2 | Only the parser creates typed IDs | Types, but `ModuleNodeId::new_test` is public; since 2026-12-28 only tests use it | Almost |
| 3 | Syntax the graph cannot represent fails the crate | Run time, for types and `cfg` only | No: F32, F34. What macros produce is reported, not refused |
| 4 | Two items never share an ID | Run time, after merging | Yes, since 2026-12-28 (F52) |
| 5 | An associated item has exactly one owner edge | Nothing | In every run I did |
| 6 | `Contains` comes only from modules and does not cross files | Types for the first half, nothing for the second | Yes |
| 7 | A module's path is that of its declarations | One walk from the root, before the tree is built | Yes, since 2026-12-28. Since 2026-12-30 a file with several `mod` lines is a module for each, with its own path |
| 8 | Two modules never share a path | Run time | Yes |
| 9 | A link is stored only when proved | Types and resolver | Yes. Misses are reported with a cause (`cargo xtask unresolved`) |
| 10 | The database holds exactly the items in the source | One function for every write, and `rescan_equals_index.rs` | Yes, for indexed code. Not for a crate that left its workspace (F74) |
| 11 | Every edge points to a stored item | Nothing | In every run I did |
| 12 | A stored position is used only if the file has not changed since it was stored | Run time, by the hash of the bytes | Yes |
| 13 | Both visitors produce the same graph for code that both editions accept | Nothing | No difference is known since F10 was fixed |

Rules 4, 5, 10, 11 and 12 can become tests that run on any crate. I would start there.

## 5. If you change this, check that

| Change | Also affected |
|---|---|
| What goes into an ID | All saved databases and test fixtures; the rescan, which needs stable file IDs; embeddings, which are stored by ID |
| Where a node is kept (its own list or inside its owner) | `prune`, `retain_all` and the transform |
| A new item kind | Both visitors, the ID sets, `prune`, `retain_all`, the schema, `NodeType` in `ploke-db`, and the rescan |
| A new relation | `SyntacticRelation`, `schema/edges.rs` in `ploke-transform`, and every query that climbs edges. The compiler finds the first two |
| A table's columns | Its key, the fixtures, and saved databases |
| `Contains` | The queries in `ploke-db` that climb to a file |

## 6. Deliberate: do not "fix" without asking

Reasons are in the Claude doc of this guide, under "Deliberate choices".

- Each file is parsed alone, in parallel.
- Function bodies have no nodes (ADR-024). What their code names and calls is stored since 2026-12-30, one row for each item with code (`body`).
- Items under `cfg(test)` are always kept (ADR-021).
- All targets share one graph, with a module tree each. By default the database does not record which target has which item.
- Impls with the same header are numbered (KL-001, F51). Your note prefers a logical impl that joins several blocks and keeps each distinct.
- `Self`, primitives, built-in and external types are never link targets.
- Dependencies from outside are not linked (ADR-003). Members of one workspace are, since 2026-12-30.
- Macro expansion is a later pass, not part of the visitors.

## 7. Unconfirmed

- `2026-04-17-generic-lifetime-transform-failure.md` is still marked active. The F36 fix has the same symptom and probably covers it.
- `2026-04-17-nushell-duplicate-commands-module-path.md` is still active. I have not tried `nu-cli` again.
- Rule 5 was checked on small packages and samples, not on the full set of 936.
- I compared the two visitors by their functions, not line by line.

## 8. Decisions (owner, 2026-12-28)

1. **File check.** No reason was recalled for not adopting ADR-017; `FileHash` was probably not carried far enough. The code agrees: a note of 2025-12-03 above
   `get_crate_files` plans to store it on `file_mod`. Direction: finish that. Needs a new column.
2. **Associated consts and types.** Kept apart for historical reasons: the visitor follows the Rust reference's grouping, and associated items came later. Leave them, and make
   the rescan follow owner edges. `items_in_file` in `scan_for_change_target` already collects them, but the loop meant to use it is empty.
3. **Impl IDs.** *Done 2026-12-28 as proposed.* Follow rustc: each block is its own item, numbered instead of placed by position, and a type's impls are found by a query. Proposed: number only blocks
   with the same header, so that adding an unrelated impl changes nothing.
4. **Paths in IDs.** *Done 2026-12-28 with `PackagePath`; two copies in one database are refused.* Prefer relative paths, so worktrees share IDs and embeddings. Different module paths must still give different IDs. To settle: two copies of one crate in one
   database would clash, `#[path]` can point outside the crate, and `TrackingHash` contains the path too.
5. **`type Item;`** was an oversight. `TypeAliasNode.type_id` is required, so the node needs a design.

## 9. Planned, not built (owner, 2026-12-28)

Neither is a priority now, and both need design first.

- **Smaller updates.** Rescanning a whole crate was a first step. The goal is to parse again only what changed and still be exactly right. One idea is a skeleton
  of the crate made from its IDs, which shows changes without database queries or linking. It is about speed. Times from `xtask profile-ingest` (unoptimised): `ploke-tui`
  parses in under 0.5 s, builds its module tree in 14.8 s and stores in 42.3 s. `ploke-db`: 0.9 s before storing, 10.9 s storing. `syn_parser`: 3.5 s and 22.0 s.
- **Several build configurations**, chosen at query time. Partly built: `syn_parser/src/compilation_unit/`, `union_crate_masks.rs` and the `compilation_unit*` tables. A normal
  index never runs it, and it cannot restore items the parser has already dropped. See [compilation-model.md](compilation-model.md).
