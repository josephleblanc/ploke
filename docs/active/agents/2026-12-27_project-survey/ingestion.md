# How ingestion works today

Written from the code and from runs on 2026-12-27. F-numbers refer to
[findings.md](findings.md).

## Stages

| # | Stage | Code | Output |
|---|---|---|---|
| 1 | Discovery: read `Cargo.toml`, find targets and `.rs` files | `syn_parser/src/discovery/` | `CrateContext` per crate |
| 2 | Parse each file in parallel. Edition 2015 uses `syn` 1, others `syn` 2 | `parser/visitor/` | one `ParsedCodeGraph` per file |
| 3 | Pick one root file, merge all non-root files into it | `parser/graph/parsed_graph.rs` | one merged graph |
| 4 | Build the module tree: link `mod` lines to files, handle `#[path]`, prune unlinked files, link imports | `resolve/module_tree.rs` | `ModuleTree`, pruned graph |
| 5 | Resolve type and trait names | `resolve/type_resolution_v2.rs` | `TypeRelationReport` |
| 6 | Write rows to Cozo | `ploke-transform/src/transform/` | about 45 relations |
| 7 | Embed snippets, build indexes | `ploke-embed`, `ploke-db` | vectors, HNSW, BM25 |

Stages 1 to 4 run through `try_run_phases_and_merge` (one crate) or `parse_workspace`.
Stages 5 and 6 run in `transform_parsed_graph`. So "it parses" does not mean "it can be stored" (F36).

## Data model

- **Items:** function, struct, enum, union, type alias, trait, impl, module, const, static, macro
  and import nodes. Methods sit inside impls and traits; fields, variants and parameters inside
  their owners.
- **IDs:** each item kind has its own ID type, so an edge cannot join the wrong kinds.
  An ID is a hash of the crate, file, module path, name, kind, parent and `cfg` text. It
  does not depend on position, so an edited item keeps its ID.
- **Tracking hash:** a hash of the item's tokens, used to notice edits.
- **Type nodes:** a type as written at one place. IDs include the enclosing item, so `T` in
  two functions gives two IDs. Resolution links a type node to its definition.
- **Relations:** `Contains`, `ModuleImports`, associated items, fields and variants come from
  the visitors and are stored. Links made in stage 4 are not (F39).

## Where the "correct by construction" rule holds, and where it does not

Holds: typed IDs; a syntax error in any file fails the crate; duplicate module paths, ambiguous
names and missing type IDs are errors.

| What is lost | Reported? | Finding |
|---|---|---|
| Library of a package that also has a binary | no | F27 |
| Items behind most `cfg` conditions | no | F28 |
| `extern` blocks | no | F29 |
| Items made by macros | no | F34 |
| Imports that do not resolve | no | F30 |
| Types and traits that do not resolve | no | F31 |
| `?Sized`, const arguments, negative impls | no | F32 |
| Generics and associated items, edition 2015 | no | F10 |
| Repeated parameter types, extra attributes, import edges | no | F38 |
| Method parameters and generics | no | F40 |

`unsafe`, `async`, `const` and `extern "C"` on functions have no field in the model.
They remain only in the stored text.

## Type and trait resolution

Handles paths, `use`, renames, globs, `self`/`super`/`crate`, generic parameters and `Self`.
Does not handle names reached through a glob re-export, `<T as Trait>::X`, or other crates.
Results: F36 and F37.
