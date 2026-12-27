# Findings

Each entry says what was seen and how. Fixed entries say so; the rest are only logged.

## Structure

**F1. The run viewer depends on the whole application.**
`ploke-egui` uses `ploke-tree`, which uses `ploke-records`, which uses `ploke-tui`
for its tool contract types (`crates/ploke-records/src/tool_contracts.rs:16`).
That brings in the parser, database, search and embedding crates: 706 packages.
This affects build time. Whether it affects UI speed is not known.

**F2. The application has a normal dependency on `ploke-test-utils`.**
`ploke-tui` lists it under `[dependencies]`, not `[dev-dependencies]`. The uses
seen so far are in test modules. Check for others before moving it.

**F3. Four libraries are not used by anything in the workspace.**
`ploke-mbe`, `ploke-ty-mcp`, `ploke-selection-score`, `ploke-tree-browser`.

## Feature flags

**F4. 103 `syn_parser` tests are turned off by default.**
They are gated on `not(feature = "type_bearing_ids")`. The flag is in the default
set, and first appeared in `Cargo.toml` in May 2025 (`1b058b8ee`). Affected files
include discovery, macros, structs, traits, re-exports, edge cases and shortest
path. Some have macro-based replacements. Not yet known: how much coverage was
lost. They cannot be run by turning the flag off, because the library then fails to
build (F16).

**F5. `cargo test -p syn_parser` does not compile.**
It gives 43 errors, because `type_use_resolution` tests import
`resolve::type_resolution`, which no longer exists. They are used when
`typed_type_graph` is off, which is the default for this crate. The tests only build
with that flag on. `ploke-tui` turns it on, so whole-workspace builds hide the problem.
With the flag on, the `type_alias` and `unions` test modules are left out.

**F6. Live network tests are on by default** in `ploke-tui`, `ploke-embed` and
`ploke-eval` through `live_api_tests`. This conflicts with
`crates/ploke-tui/AGENTS.md`, which describes default tests as offline.

**F7. Flags with no `cfg` use in their crate.**
`ploke-tui`: `ploke-llm-refactor` (default), `llm_refactor`, `json_visitor`, `xxx`,
`flakey_test`. `ploke-transform`: `type_bearing_ids` (default).

**F8. `not_wip_marker` hides unfinished code.** With this default flag off,
`SyntacticRelation::traverse_pub` (all `todo!()`) and `resolve::traversal` are compiled.

**F16. The default flags of `syn_parser` cannot be turned off.** The library fails to
build without any one of `type_bearing_ids`, `reexport`, `not_wip_marker` or
`cfg_eval`. `public_path` fails when turned on, as does `level_up_relations` in
`ploke-transform`. These flags are no longer real options, and the code on the other
side of them is dead. `validate`, `mod_tree_cfg`, `temp_target` and `typed_type_graph`
build when turned on.

## Duplication

**F9. Two near-copies of the main visitor, and they have drifted.**
`code_visitor.rs` (3,052 lines) handles current Rust and `code_visitor_syn1.rs`
(2,960 lines) handles edition 2015. See F10 for what the older one leaves out.

## Parser

**F10. Edition-2015 crates lose data without any warning.**
In `code_visitor_syn1.rs`, `process_generics_syn1` (line 170) is a stub that returns
an empty list, so generic parameters are never recorded. Associated consts and types
in impls and traits are skipped (`TODO` at lines 1863 and 2078). The current-edition
visitor handles all of these.

**F11. The edition-2015 keyword rewrite cannot be reached.**
`analyze_file_phase2` sends every edition-2015 file to the older parser and returns
(`visitor/mod.rs:774`). The keyword rewrite is called after that point and only acts
on edition 2015 (`mod.rs:117-127`). This is the code behind `convert_keyword_2015`,
which `ploke-eval` turns on by default. It was written for ripgrep's `fn async(...)`.
Such crates do parse through the older parser (its tests pass), so the rewrite is dead
code and not a cause of failures.

**F12. Some error conversions panic.** Converting three `ModuleTreeError` variants to
`SynParserError` hits `todo!()` (`src/error.rs:490-492`).

**F13. One bad crate fails a whole workspace.** `parse_workspace_with_config` returns
`MultipleErrors` if any member fails, and discards the members that parsed.

## Hidden dead code

**F14. Dead-code warnings are switched off for whole crates.** `ploke-tui`,
`ploke-db`, `ploke-rag`, `ploke-embed` and `ploke-transform` have `#![allow(dead_code)]` at the top.
In `ploke-eval`, many `prototype1_state` modules do the same, two of them with
"REMOVE BY" dates in April 2026 (`authority.rs`, `workspace.rs`). With the
suppressions overridden, the compiler reports 633 unused items in `ploke-eval` and 153
in the other library crates. Items used only by tests are counted as unused. Unused
public items are not detected.

**F15. Source files that no module includes:**
`ploke-transform/src/schema/assoc_nodes_single.rs` and `primary_nodes_single.rs`,
`syn_parser/src/config/options.rs` (empty), and
`ploke-tui/src/rag/tests/conversation_only_fallback.rs`.

## Tests and fixtures

See [test-baseline.md](test-baseline.md) for the full run.

**F17. The walk server can mistake a new socket for its old one.** `owns_socket`
(`crates/ploke-eval/src/cli/prototype1_state/walk/endpoint.rs:158`) compares only
device and inode number. Some filesystems reuse an inode number right after a delete.
Four tests fail here for this reason and pass on tmpfs.

**F18. Some `walk_client` tests race on `PLOKE_EVAL_HOME`.** Two failed in the full run
and pass alone. They do not take the lock that nearby tests use when they change it.

**F19. `xtask` unit tests report success without finishing.** Two tests in
`xtask/src/cli.rs` (368, 374) ask the argument parser for help, which exits the whole
process with code 0. With them skipped, two more tests fail: a missing snapshot, and
`pipeline_check_accepts_default_registry`, whose registry names files that were since
split into directories.

**F20. A fresh clone cannot run 208 tests.** They need database snapshots.
`docs/testing/BACKUP_DB_FIXTURES.md` describes the files in `tests/backup_dbs/` as
committed, but `.gitignore` excludes that folder. One file is committed, and it is
older than the one the registry asks for.

**F21. 17 tests depend on the author's machine** through `/home/brasides` paths.
14 are in `syn_parser/tests/full/github_clones.rs` (line 17), 3 in `ploke-eval`.

**F22. Tests edit tracked fixture files and then restore them**, in `fixture_nodes`,
`fixture_update_embed` and `ws_fixture_01`. An interrupted run can leave them changed.

## Found by running on real code

See [parser-corpus.md](parser-corpus.md) and [status.md](status.md).

**F23. Edition-2015 crates keep only their root file. No error is given.** *Fixed in `a55248e4e`.*
A two-file crate keeps all 8 relations in editions 2018 and 2021, but 2 of 8 in 2015.
In published crates, `bincode` 1.3.3 drops from 735 relations to 35.
Cause: `analyze_file_phase2_syn1` puts a `crate_context` on every file
(`visitor/mod.rs`, end of the function). `partition_by_selected_roots` treats any file
with a `crate_context` as a crate root (`parsed_graph.rs:141`), and `merge_for_root`
then keeps just one root. The normal path sets it only on real roots.
The TUI uses this path by default for crates and workspaces, and so does anything in
the loop that indexes through it. A crate with no `edition` line counts as 2015.
Existing 2015 tests use a single file and stop before the merge, so they miss it.
The union mode (`PLOKE_COMPILATION_UNION`, off by default) merges all roots.

**F24. The parser can crash the program.** `typenum` overflows the stack, which aborts
the process. `serde_with` and `term` hit an `assert_eq!` in `ParsedCodeGraph::prune`
(`parsed_graph.rs:793`).

**F25. Modules that differ only by `cfg` cause most parse failures.** Seven of 18
failures are two modules with the same path. This includes `libc` and `rustix`.
Module tree errors are also reported as "Feature not implemented".

**F26. Two tests for databases without typed data no longer test anything.** They
expect a fixture without type-graph rows, but ingestion has always written them since
`2bda59c9b` (2026-06-07). Both fail during setup: `ploke-rag/src/core/unit_tests.rs:1659`
and `ploke-tui/src/tools/request_code_context.rs:390`.

## Code that ingestion loses without an error

The project's rule is that ingestion is correct by construction and fails early.
F27 to F35 are the places that break it. Evidence: small test crates, plus an audit
that counts items with `syn` and compares them with the merged graph, on a random
sample of 300 published crates (294 parsed, 4 timed out, 2 failed). "Active" below
means active on x86-64 Linux with default features.

**F27. A package with both `lib.rs` and `main.rs` loses its library.**
`root_selection_key` (`parser/graph/parsed_graph.rs:79`) ranks `main.rs` first, and
`merge_for_root` keeps one root. Modules declared only in `lib.rs` are then pruned as
unlinked. Success is reported. ploke's own crates have this layout:

| Crate | Functions in source | Kept |
|---|---:|---:|
| `ploke-eval` | 5,390 | 5 |
| `ploke-tui` | 1,068 | 1 |
| `ploke-egui` | 682 | 0 |
| `xtask` | 378 | 373 (its `main.rs` declares the same modules) |

Introduced in `49257c860` (March 2026). Default crate and workspace indexing in the TUI
both use it. Union mode is not a way out: it fails with "Duplicate definition path
'crate'", because both roots get the same path. A library and a binary are separate
crates in Rust, so the full fix is one root and one path space per Cargo target.
Ranking `lib.rs` first would be a small stopgap that loses the binary instead.

**F28. Items behind most `cfg` conditions are dropped, active or not.**
`parse_single_meta` (`parser/visitor/attribute_processing.rs`) understands only
`feature` and `target_os`. Anything else returns `None`, which `should_include_item`
treats as "exclude".
- Dropped although active: `unix`, `target_family = "unix"`, `target_arch = "x86_64"`,
  `target_pointer_width = "64"`, `not(target_arch = "wasm32")`, `any(unix, windows)`,
  `feature = "default"`.
- Kept although inactive: `all(target_os = "linux", target_arch = "wasm32")`, because
  unknown parts inside `all` and `any` are skipped rather than evaluated.
- Enabled features are taken to be every feature named by any other feature, not
  the default set.

In the sample, 359 active items were dropped (61 crates) and 582 inactive ones kept
(59 crates). A dropped `mod` loses its whole file. The module's own header lists
this limit.

**F29. `extern` blocks are not visited.** 12 of 294 sample crates have them, with 113
functions. The graph has no node for them and nothing is reported.

**F30. Failed imports are recorded and then lost.**
`link_definition_imports` runs after pruning has already taken the `unresolved_nodes`
list (`resolve/module_tree.rs:2316`), so the list callers get is always empty, and the
transform never writes these nodes. The label is also wrong: outside the root module,
imports from `std` and dependencies are marked unresolved. In the sample, of 15,138
unresolved links about 11,400 are external and 1,865 are local paths, in 93 crates.
Local causes seen: a module and a function with the same name, enum variants,
re-exports, and targets dropped by F28.

**F31. Type resolution reports only successes.**
`TypeRelationSummary` has one field, `resolved`. Names that are external, unsupported or
simply missed all return `Ok(None)` (`resolve/type_resolution_v2.rs`). The caller cannot
tell a gap from a correct answer.

**F32. Some type information is dropped or reversed.**
In `parser/visitor/type_processing.rs`:
- `T: ?Sized` is stored as the bound `Sized`, the opposite of its meaning.
- Const arguments are ignored, so `A<3>` and `A<4>` in one scope share a type ID.
- `impl !Trait for X` is stored without the `!`.

**F33. The 2015 converter hides failures.** `parser/utils.rs:146` turns an unknown type
into `{}` tokens, a const argument that does not parse becomes `_`, and
`attribute_processing_syn1.rs` drops attributes that fail to convert, including `cfg`.

**F34. Macro calls that produce items leave no trace.** The sample has 5,664 at module
level, 597 in impls and 80 in traits. Expanding them is out of scope for `syn`, but
the graph does not say that code is missing there.

**F35. `TypeNode::Unknown` is never used in practice.** 0 of 1,005,609 type nodes across
674 published crates. It can become an error without failing any of them. It also has
its own database relation, `UnknownTypeSchema`.

Smaller: `src/mod.rs` is skipped when the library root is outside `src/`, even if a
`#[path]` uses it (`build_parse_inputs`; probably why `serde_derive_internals` keeps
0 of 49 functions). Type nodes are not pruned with their items, so `ploke-eval`'s
graph has 5 functions and 47,426 type nodes. `insert_typed_type_node` scans the whole
list for each type, which is quadratic per file.

### Proposal (not started)

1. Give each Cargo target its own root (F27).
2. Evaluate every `cfg` key, with "unknown" as a real answer that is reported (F28).
3. Give imports and types a counted outcome: resolved, external, unsupported or failed.
   PR 74 already does this for calls (F30, F31).
4. Replace the remaining fallbacks with errors (F33, F35). For syntax ploke chooses not
   to model, record "not modelled" with a location rather than nothing (F29, F34).
