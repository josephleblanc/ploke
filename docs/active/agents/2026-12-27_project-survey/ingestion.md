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
| 7 | Record which items belong to which target | `transform/union_crate_masks.rs` | `compilation_unit*` tables |

Stages 5 and 6 both run in `transform_parsed_graph`. A crate can therefore parse and still fail to be stored.

**Stage 2 sees one file at a time. That is deliberate:** it is what allows parsing in parallel. While visiting a file, the
parser cannot know its real module path, its `mod` line, or anything in another file. Whatever needs those belongs in stage 3 or later.

### Stage 2: one file

1. Edition 2015 is parsed with `syn` 1 and visited by a separate copy, `code_visitor_syn1.rs`. Other editions use `syn` 2.
   A change to one visitor usually needs the same change in the other. The 2015 copy has no generics and no associated consts or types (F10).
2. `supported_syntax::check_file` rejects types and `cfg` conditions the graph cannot represent. The visitors cannot return
   errors, so **anything that should fail must be checked here, before visiting**.
3. The file's module path is guessed from its place under `src/` (ADR-005). `#[path]` is corrected in stage 3.
4. For each item: evaluate `cfg`, make the ID, enter the item's scope, visit its types and generics, leave the scope, then add
   the node and its `Contains` edge.

Only the library and binaries are parsed when a package has any. Tests, examples and benches are skipped with a log warning.

### Stage 3: the module tree

The steps in `build_module_tree_from_root_module` must run in this order:

1. add all modules
2. copy the relations
3. link `mod foo;` lines to files
4. apply `#[path]`
5. correct the path index
6. remove unlinked files
7. link imports

Comments say so; the types do not enforce it. ADR-012 accepted separate types for each state, but they were not built. The path index can only be trusted
after step 5 (ADR-025).

## 2. The data model

### Items and their owners

| Item | Where the parser keeps it | Edge from its owner |
|---|---|---|
| Function, struct, enum, union, type alias, trait, impl, const, static, macro, import, module | Its own list in the graph | `Contains`, from the module |
| Method | **Only** inside `ImplNode.methods` or `TraitNode.methods` | `ImplAssociatedItem` or `TraitAssociatedItem` |
| Associated const or type | In the general `consts` and `defined_types` lists, **with nothing on the impl or trait** | Same edges as methods |
| Field, variant, generic parameter | Inside the owner's node | `StructField`, `EnumVariant` and similar |

Methods and associated consts are stored differently, and easy to treat alike by mistake. Code that walks impls misses
the consts; code that walks `consts` finds associated ones mixed with free ones. That mistake causes F61.

- `const` and `type alias` IDs belong to both the "primary" and the "associated" set. The edge says which one applies, not the ID type.
- `Contains` comes only from modules. The rescan panics if it finds another source.
- `Contains` stops at a `mod foo;` line and does not continue into the file. About 15 queries in `ploke-db` climb `Contains` until
  they reach a file, and rely on this. A stored link from the line to its file needs a different relation.
- A trait's `type Item;` without a default gets no node. Only its bounds are kept, on the trait. **Ran.** (F64)
- Functions defined inside a function body are not modelled (ADR-024). Items inside a const's value are, for example
  `const _: () = { impl … }`. Both are deliberate.
- A `use` line outside a module is ignored, by decision (archived phase 2 note 9).

### IDs

Each kind has its own ID type, and relations accept only the kinds that make sense (ADR-013). Only the parser is meant to create
them (ADR-014).

An ID is a hash of: crate **name**, **absolute file path**, module path, enclosing item, kind, name, and `cfg` text.

| Change | Does the ID change? |
|---|---|
| Edit an item's body, or add code above it | No, except as below |
| Add code above an **impl** | **Yes**, for the impl and everything in it. Its byte position is part of its name (KL-001, F51). **Ran** |
| Add another `const _` above a `const _` | Yes. They are numbered in order within a file |
| Same code in a different folder | **Yes, every ID.** **Ran** |
| New version of the same crate | No, if the folder is the same |

Two items get the same ID if all those inputs match, for example a macro defined twice in one module (F52). Nothing reports this
in a normal build. The duplicate-edge check needs the `validate` feature, which is off by default. If the file is then pruned, the counts
disagree and the parser panics.

### Hashes

| Hash | Of what | Ignores | Used for |
|---|---|---|---|
| `TrackingHash` | Tokens of an item, or of a whole file | Comments and formatting | Noticing a changed item or file; checking a file before reading or writing by position |
| `FileHash` | The file's bytes | Nothing | Text patches only |

**A token hash cannot protect byte positions**, which is F62 below. ADR-017 proposed a byte hash for this. ADR-018 instead relied on
the token hash and says it detects formatting changes; it does not.

### Types

A type node is a type as written in one place, so `T` in two functions gives two nodes. Resolution links a node to its definition only
when both ends are proved. Unresolved, external and built-in types produce no row and no report (F31). That was deliberate, but a gap in ploke
and a type from `std` look the same.

### In the database

- A table's key is its columns named in `ID_KEYWORDS`, plus those in `keyed_by`. If two rows share a key, the later one silently replaces the earlier (F38).
- Every row keeps its history. See the [Cozo guide](../../../dependency_details/cozo/time-travel-in-ploke.md).
- Rows are written one at a time. A failure part way leaves a partial crate (F44).
- Links that exist only in the module tree are not stored: `mod` line to file, `#[path]`, imports to definitions (F39).

## 3. What happens after an edit

`scan_for_change_target` in `ploke-tui/src/app_state/database.rs`:

1. Compare each stored file's token hash with the file on disk.
2. If one differs, parse the whole crate again.
3. Keep only the primary items of the changed files.
4. Remove the old rows below those file modules, write the new ones, then embed them again.

It relies on file modules keeping their IDs, and on step 3 keeping everything that step 4 removes. The second is not true today.
I ran it on a small package:

| Change | Result | Finding |
|---|---|---|
| Any code change in a file | **Every associated const and type in that file disappears** from the graph. Indexing the crate again restores them | F61 |
| Only a comment or formatting | **Not noticed.** All stored positions below it are wrong. Reading a function returned other code; an edit of `second` replaced `first` and reported success | F62 |
| A file deleted | Its function stayed, even after indexing the crate again | F63 |
| A file added | Its function was not added by the scan | F63 |

These matter most for the loop, which edits, rescans and then looks things up.

## 4. Rules that must hold

"Types" means breaking the rule does not compile. "Run time" means it fails with an error or panic. "Nothing" means only care protects it.

| # | Rule | Enforced by | Holds? |
|---|---|---|---|
| 1 | An edge joins only the kinds it is meant for | Types | Yes |
| 2 | Only the parser creates typed IDs | Types, but `ModuleNodeId::new_test` is public and the rescan uses it | Almost |
| 3 | Syntax the graph cannot represent fails the crate | Run time, for types and `cfg` only | No: F29, F32, F34, F64 |
| 4 | Two items never share an ID | Nothing in a normal build | No: F52 |
| 5 | An associated item has exactly one owner edge | Nothing | In every run I did |
| 6 | `Contains` comes only from modules and does not cross files | Types for the first half, nothing for the second | Yes |
| 7 | Module tree steps run in order | Nothing | Yes |
| 8 | Two modules never share a path | Run time | Yes |
| 9 | A link is stored only when proved | Types and resolver | Yes, but misses are silent (F30, F31) |
| 10 | Every parsed item is stored | Nothing | After a full index in my runs; not after a rescan (F61) |
| 11 | Every edge points to a stored item | Nothing | Same as rule 10 |
| 12 | A stored position matches the file on disk | Run time, with the wrong hash | No: F62 |
| 13 | Both visitors produce the same graph for the same code | Nothing | No: F10 |

Rules 4, 5, 10, 11 and 12 can become tests that run on any crate. I would start there.

## 5. If you change this, check that

| Change | Also affected |
|---|---|
| What goes into an ID | All saved databases and test fixtures; the rescan, which needs stable file IDs; embeddings, which are stored by ID |
| Where a node is kept (its own list or inside its owner) | `prune`, `retain_all`, the transform, and the rescan's filter |
| A new item kind | Both visitors, the ID sets, `prune`, `retain_all`, the schema, `NodeType` in `ploke-db`, and the rescan |
| A new relation | `SyntacticRelation`, the rescan's parent filter, and every query that climbs edges |
| A table's columns | Its key, the fixtures, and saved databases |
| `Contains` | The queries in `ploke-db` that climb to a file |

## 6. Deliberate: do not "fix" without asking

- Each file is parsed alone, in parallel.
- Function bodies are not modelled (ADR-024).
- Items under `cfg(test)` are always kept (ADR-021).
- All targets share one graph; the masks say which target has which item.
- Impl positions in IDs are a known stopgap (KL-001). Your note prefers a logical impl that joins several blocks and keeps each distinct.
- `Self`, primitives, built-in and external types are never link targets.
- Dependencies are not linked (ADR-003).
- Macro expansion is a later pass, not part of the visitors.

## 7. Unconfirmed

- `2026-04-17-generic-lifetime-transform-failure.md` is still marked active. The F36 fix has the same symptom and probably covers it.
- `2026-04-17-nushell-duplicate-commands-module-path.md` is still active. I have not tried `nu-cli` again.
- Whether a full index picks up a newly added file. I tested only the scan.
- Rule 5 was checked on small packages and samples, not on the full set of 936.
- I compared the two visitors by their functions, not line by line.

## 8. Questions only you can answer

1. **File check.** ADR-017 (hash the bytes) and ADR-018 (hash the tokens) disagree, and the code follows ADR-018. I recommend ADR-017 for
   anything that uses positions, keeping the token hash for deciding what to embed again. Is there a reason it was not adopted?
2. **Associated consts and types.** They are kept apart from their impl, unlike methods. Was that intended, or did they come later and land where free consts already were?
3. **Impl IDs.** Is the logical impl from KL-001 still what you want? It decides whether a method keeps its ID when code above it changes.
4. **IDs and folders.** The same code in two folders shares no IDs. Is that intended, or should IDs use the path inside the crate? It affects comparing eval worktrees.
5. **`type Item;` in a trait.** Was leaving it without a node a decision?
