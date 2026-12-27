# Findings

Each entry says what was seen and how. Nothing here has been fixed yet.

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

**F23. Edition-2015 crates keep only their root file. No error is given.**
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
