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
"REMOVE BY" dates in April 2026 (`authority.rs`, `workspace.rs`). Removing these
temporarily would show what is unused.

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
