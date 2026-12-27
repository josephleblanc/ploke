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
lost, and whether the old tests still compile.

**F5. Which `syn_parser` tests run depends on the cargo command.**
`ploke-tui` turns on `typed_type_graph` by default. In a whole-workspace build that
flag also reaches `syn_parser`, which swaps `type_use_resolution` for
`type_relations_v2` and drops the `type_alias` and `unions` test modules.
`cargo test -p syn_parser` does the opposite. Neither command covers both.

**F6. Live network tests are on by default** in `ploke-tui`, `ploke-embed` and
`ploke-eval` through `live_api_tests`. This conflicts with
`crates/ploke-tui/AGENTS.md`, which describes default tests as offline.

**F7. Flags with no `cfg` use in their crate.**
`ploke-tui`: `ploke-llm-refactor` (default), `llm_refactor`, `json_visitor`, `xxx`,
`flakey_test`. `ploke-transform`: `type_bearing_ids` (default).

**F8. `not_wip_marker` hides unfinished code.** With this default flag off,
`SyntacticRelation::traverse_pub` (all `todo!()`) and `resolve::traversal` are compiled.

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
To check: whether such a crate still parses.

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
