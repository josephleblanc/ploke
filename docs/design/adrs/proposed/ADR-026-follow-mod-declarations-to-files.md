# ADR-026: Follow `mod` declarations from the root to find a module's file

## Status

PROPOSED (2026-12-28). Built on `nomon/ingestion-fixes`; for the owner to accept or reject. It replaces the mechanism of
[ADR-025](../accepted/ADR-025-module-tree-staged-file-duplicate-definitions.md) and keeps
[ADR-005](../accepted/ADR-005-derive-logical-module-paths.md).

## Context

Files are parsed in parallel, so each file's module path is first guessed from its place under `src/` (ADR-005). The module tree then matched files to declarations by comparing these guesses,
and corrected the guess for files with `#[path]`. ADR-025 added a holding area for files whose guess collides with an inline module, and said to revisit this "if discovery moves to rustc-like
module graph expansion".

The guess is wrong for valid Rust in these cases, each checked with rustc:

| Case | What happened |
|---|---|
| `mod child;` inside a file mounted with `#[path]` (`tokio`, `serde`, `jiff`, `getrandom`) | The child file was dropped without a message |
| `mod helper;` in a program whose root is not `main.rs` | The same |
| `mod r#type;` | The same |
| `#[path]` inside an inline module | The package was refused, or the wrong file was used |
| A nested file called `main.rs` (KL-004) | The package was refused |
| An unused file at the path of a mounted one | The package was refused |

## Decision

After the parallel parse, `ModuleFiles::find` starts at the root file of a target and follows each declaration to its file, as `mod_file_path` does in rustc's `rustc_expand::module`. It keeps a
directory and, for a file `name.rs`, the folder `name` that the next declarations use. A module's path is that of the declarations that lead to it, and its name is that of its own declaration.

A tree is built from the reached modules only. So no file has to be held back, re-keyed or pruned, and an unused file cannot collide with anything.

IDs do not change: they use the file and the guessed path, which are stable and known during the parallel parse.

## Consequences

- Parsing stays parallel. The walk is one pass over the module declarations.
- `path_index` and `ModuleNode::path` are right from the start. There is no order of steps to keep.
- A module that is in no file and no other module is an error.
- A file mounted twice is one module here, with the path that is reached first. rustc has two. If the second place would lead the file's own `mod` lines to other files, those are not reached. This is logged.
- The root file of every target has the path `crate`, also `src/bin/tool.rs`.
- A file used by several targets under different paths has, in the database, the path of the first target.
- `mod name;` without a file is only logged, as before. A `#[path]` to a missing file inside the source folder is an error, as before.

## Tests

`uuid_phase3_resolution/module_files.rs`, `repro/success/file_links.rs`, and the ADR-025 cases in `repro/success`.
