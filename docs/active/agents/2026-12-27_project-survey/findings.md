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
visitor handles all of these. *Fixed 2026-12-28:* generics with F89, associated items with F64.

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
the process: the threads that parse have 2 MB of stack, and 8 MB are enough for it. *Fixed 2026-12-28:* they have 64 MB now, of which only what is used costs memory. That is enough for more than 1,000 levels of nesting in a debug build.
Far deeper nesting still aborts, for example a type alias 2,500 levels deep, which `cargo check` accepts. rustc grows its stack, for which ploke would need a new dependency. (An earlier version of this text said that rustc accepts 128 levels. That is wrong.) Test: `deeply_nested_type.rs`. `typenum` now ends in an error (F98). `serde_with` and `term` hit an `assert_eq!` in `ParsedCodeGraph::prune`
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

**F27. A package with both `lib.rs` and `main.rs` loses its library.** **Fixed 2026-12-28**, see the end of this entry.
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

*Fix:* `ParsedCodeGraph::merge_targets` builds one module tree per target and stores one graph, with every file that some target
reaches kept once. Functions and methods kept, before and after: `ploke-eval` 5 and 7,558 of 8,064; `ploke-tui` 1 and 1,929 of 1,939;
`lalrpop` 13 and 2,544 of 2,546. All 21 published packages with several targets now keep each one, and the other 915 fail or pass as before.
- Pruning a file now also drops the files declared inside it from the tree. Before, they stayed listed without contents.
- `merge_new` refuses files from two targets instead of choosing one.
- ~~**Not done:** a binary's `use my_lib::X` is not linked to the library. Tests, examples and benches are still not ingested.~~ Both done 2026-12-28 (F68).
- **Slow:** merging `ploke-eval` takes 10 s and storing it 31 s, because node lookups scan whole lists.

**F28. Items behind most `cfg` conditions are dropped, active or not.** **Fixed 2026-12-28**, see the end of this entry.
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

*Fix:* conditions are evaluated as `rustc` does for one platform (`$TARGET`, or x86-64 Linux), the dev profile and the package's
default features. `cfg-expr` supplies the platform tables. Items for test builds and for normal builds are both kept (ADR-021).
- `ploke-egui` keeps 1,097 of 1,106 functions and methods, up from 744; `ploke-eval` keeps 7,812, up from 7,558.
- Of 936 published packages, 928 now parse, up from 924. 155 keep more functions and 110 keep fewer.
- Packages whose default features are few keep much less: `tower-http` 62 functions instead of 1,212, `tokio` 34 files instead
  of 45. That is what a plain `cargo build` compiles. Choosing features is not possible yet.
- If the package has a build script, what it set comes from the output that Cargo saved (since 2026-12-30). Without one,
  names that only it could set count as unset. They are in `ParsedCodeGraph::undecided_cfgs` and the table
  `build_script`, and the app says to run `cargo check`.
- A malformed condition is now an error with its location.
- Conditions on fields, variants and associated items count since 2026-12-28 (task 11), and `cfg_attr(a, cfg(b))` too (F85).
- **Not done:** conditions on whole files (`#![cfg]`) are not applied (question 5 in test-targets.md). Dependencies made optional for one platform only are not seen as features.

**F29. `extern` blocks are not visited.** 12 of 294 sample crates have them, with 113
functions. The graph has no node for them and nothing is reported. *Fixed 2026-12-28*, see F90.

**F30. Failed imports are recorded and then lost.**
`link_definition_imports` runs after pruning has already taken the `unresolved_nodes`
list (`resolve/module_tree.rs:2316`), so the list callers get is always empty, and the
transform never writes these nodes. The label is also wrong: outside the root module,
imports from `std` and dependencies are marked unresolved. In the sample, of 15,138
unresolved links about 11,400 are external and 1,865 are local paths, in 93 crates.
Local causes seen: a module and a function with the same name, enum variants,
re-exports, and targets dropped by F28.
*Fixed 2026-12-28:* `ModuleTree::unresolved_imports` has each one with its cause. They are no longer nodes.

**F31. Type resolution reports only successes.**
`TypeRelationSummary` has one field, `resolved`. Names that are external, unsupported or
simply missed all return `Ok(None)` (`resolve/type_resolution_v2.rs`). The caller cannot
tell a gap from a correct answer.
*Fixed 2026-12-28:* `TypeRelationReport::unresolved` has every path without a link and its cause.

**F32. Some type information is dropped or reversed.** *Fixed 2026-12-29 with task 3, see F126.*
In `parser/visitor/type_processing.rs`:
- `T: ?Sized` is stored as the bound `Sized`, the opposite of its meaning.
- Const arguments are ignored, so `A<3>` and `A<4>` in one scope share a type ID.
- `impl !Trait for X` is stored without the `!`.

**F33. The 2015 converter hides failures.** **Fixed.** `parser/utils.rs:146` turns an unknown type
into `{}` tokens, a const argument that does not parse becomes `_`, and
`attribute_processing_syn1.rs` drops attributes that fail to convert, including `cfg`.
Such a file now fails with the location and text of the type or attribute (`visitor/supported_syntax.rs`).

**F34. Macro calls that produce items leave no trace.** The sample has 5,664 at module
level, 597 in impls and 80 in traits. Expanding them is out of scope for `syn`, but
the graph does not say that code is missing there.
This spreads: a macro can hide `mod` lines, and with them whole files. `serde_core` parses "successfully"
with no functions, impls or traits, and `tokio` keeps 45 of 286 files. See
[compilation-model.md](compilation-model.md).
*Reported since 2026-12-28:* `macro_calls` lists each one with the module, impl or trait it stands in. They are still not expanded.

**F35. `TypeNode::Unknown` is never used in practice.** **Fixed: removed.** 0 of 1,005,609 type nodes across
674 published crates. An unsupported type is now an error, and the `unknown_type` table is gone. Of 936 published crates, 920 finished
within 10 seconds, with the same result before and after. Still dropped silently: trait bounds `syn` cannot classify, such as
`~const Trait`, and `use<..>` captures.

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

## Resolution, storage and search

Items marked *proved* were reproduced on a small crate (tool: `tools/db_audit.rs`).
*Read* means the code was read at both ends but not run.

**F36. Some valid crates parse but cannot be stored.** **Fixed.** The whole crate failed. *Proved.*
- `use name;` with one segment, as in edition-2015 `mod s { use V; }`, links the import
  to itself. Type resolution then stops with "import chain depth limit of 100".
  `base64`, `proc-macro2`, `cassowary` and `basic-cookies` fail this way.
- A local module and a glob import with the same name count as ambiguous. Rust prefers
  the local one.
- `struct S<'a, 'b: 'a>`: the lifetime bound is a name, written to a column of UUIDs. The
  pattern appears in about 49 of 936 published crates (text search).

In the 300-crate sample, 6 of the 185 crates that got as far as type resolution failed there.
The third cause comes later and is not in that count.

All three are fixed. On 184 of those crates, the six failures are gone, no link was lost, and `ena` gained 23.
One gap remains: a type imported by name from another crate does not hide the same name from a glob, because
it could be a derive macro (`bytemuck` does this). Telling them apart needs the other crate's items.
*Measured 2026-12-28* on 1,240 packages: hiding it would remove 10 type links that look wrong (`windows-core`, `windows-registry`, `google-cloud-wkt`) and lose 119 that look right (`zvariant`, `zbus`). So it stays as it is. A package can also be
refused with "multiple type candidates" when two glob imports offer the name; none of the 1,240 is.

**F37. Trait resolution is mostly right for direct paths and has one clear gap.** *Proved.*
19 probe crates cover same module, paths, `use`, rename, globs, re-exports, bounds, `where`,
supertraits, `dyn`, `impl Trait` and associated bounds. 18 of the 19 resolve.
The failure: `pub use a::*;` at the root, then `use crate::Tr`. In the sample, 1,499 of 1,564
impls whose trait name matches one local trait resolve (96%). Some misses are correct, such as
`StdError` in `anyhow`, which is an alias for a standard trait.
What does not exist: finding which impl satisfies a bound, which trait a method call
uses, or anything across crates.

**F38. Table keys discard rows.** **Fixed.** The last write won. *Proved.*
`schema/mod.rs:185` makes keys only from a fixed list of ID column names.
- `param`: `fn f(a: i32, b: i32)` stores only `b`, because both have the same type.
- `attribute`: an item with two attributes stores one.
- `syntax_edge`: each import's `Contains` row is replaced by its `ModuleImports` row.

The three tables now include `param_index`, `index` and `relation_kind` in their keys. Keeping the `Contains` edge also means
that `retract_file_descendants` now reaches the imports of a changed file, which it used to leave behind (read, not tested).
Saved databases from before this change are refused with a message (`DbError::BackupLayout`), because Cozo
would load them and misread the columns. Eval starting databases are rebuilt (cache version 4).

**F39. Re-export and import links are not stored.** `ImportedBy`, `ResolvesToDefinition` and
`CustomPath` stay in the in-memory `ModuleTree`. `ReExports` is never built: the call to
`process_export_rels` is commented out (`parsed_graph.rs:495`). *Read.*

Checked again 2026-12-28 with `tools/mod_links.rs`. The parser builds the links and the schema accepts them, but `transform_parsed_graph` writes only `code_graph.relations`; the module
trees are used for type resolution and then dropped. For `ploke-db`, 30 `ResolvesToDefinition` and 659 `ImportedBy` links are built and none is stored. Storing them is not enough for `code_item_edges`:
`graph_resolve_edges` keeps only targets that have a `Contains` parent, and a file module has none (read). *Proved, except the last point.* *Fixed 2026-12-28*: every relation that a tree has and the graph does not is stored. Test:
`the_links_of_the_module_tree_are_stored`, also after a rescan. `ReExports` is still never built.

**F40. Methods lose most of their detail.** The `method` table has no parameters, generics or
attributes. Traits and type aliases lose their generics. *Method proved; others read.* *Fixed 2026-12-29, see F120.*

**F41. Methods were never embedded.** **Fixed 2026-12-28.** The indexer looped over `primary_nodes()`, which leaves out
`Method`, and the count of pending items left methods out too. Both now use `primary_and_assoc_nodes()`, and a rescan
retracts method embeddings. *Proved: `methods_are_embedded` failed before.* On 114 published packages and
`syn_parser`, `ploke-db` and `ploke-tui`, the items counted as pending are exactly the ones the indexer can fetch
(`tools/pending_reach.rs`).

**F42. Keyword search in the TUI did not see what was indexed.** **Fixed 2026-12-28.** The indexer filled one BM25 service, while
`RagService::new_full` started a second, empty one and searched that, so search fell back to dense. `new_full` now takes
the service as an argument, so the caller has to share it. When indexing finishes, the keyword index is rebuilt from the
stored graph with each item's code, so deleted items also go. *Proved: `keyword_search_finds_words_in_code` failed before.*

**F43. The count of pending embeddings included retracted ones as done.** **Fixed 2026-12-28.** The indexer's own query was
already right, but the count beside it ignored time, so after an edit it said there was nothing to do and the item stayed
without an embedding. *Proved: `edited_code_is_embedded_and_found_again` failed before.*

**F44. Storing is not atomic, and nothing checks it afterwards.** Rescans retract old rows, then
write new ones one script at a time. No check looks for edges to missing rows; the audit
found 230 type edges pointing at generic parameters with no row, in 25 of 43 crates.

**F45. Call resolution in PR 74.** It resolves 24% of 29,149 calls in 85 sample crates: 58%
unsupported, 10% unresolved, 7% external, 0.5% ambiguous. It counts every outcome and adds no
guessed targets, which fits the project's rule. About 21,000 of its 160,000 added lines
are parser source. It also needs the F23 fix, and inherits F27, F28 and F36.

**F46. 114 disabled tests, not 103** (corrects F4). See [test-triage.md](test-triage.md).

**F47. The eval owner database can lose rows.** Each write loads the whole file, changes it and
renames a new copy into place, under a lock that covers one process
(`eval_store/cozo_store.rs:344`). Parent, child and walk server all write to it. *Read; loss not observed.*

**F48. A run can be marked complete without its record.** If writing `record.json.gz` fails, the
runner logs a warning and marks the run completed (`runner/msb_single.rs:458`). *Read.*

**F49. Lifetime and const parameters are stored with `kind: "Type"`.**
`transform/secondary_nodes.rs`, in all three branches of `process_generic_params`. Each kind has its own table, so
nothing is lost, but the column is wrong. *Read.*

**F50. The committed seed `ws_fixture_01_canonical_2026-03-21.sqlite` is out of date.** The registry names a
`2026-05-17` file, and the seed lacks `trait_bound_type`. Nothing loads it. *Proved.*

**F51. Impl IDs change when anything above the impl changes.** `name_impl` in `code_visitor.rs` adds the byte span to the
impl's name, which is hashed into its ID, and methods hash the impl as their parent. Adding a comment at the top of a file
changed the IDs of an impl and its method; a free function kept its ID. *Proved.*
*Fixed 2026-12-28.* An ID uses the header of the impl and, among impls of one module with the same header, a number in source order. As in rustc, adding such an impl above another shifts the number.

**F52. A macro defined twice in one module crashes or loses a definition.** Rust lets a later `macro_rules!` replace an earlier one
of the same name. Both get the same ID, because an ID has no position in it. If their file is not part of the target, the count check in
`ParsedCodeGraph::prune` panics: `serde_with` 3.20.0 (3 repeated macros, off by 3) and, since F28, `matrixmultiply` 0.3.9 (2 and 2).
If the file is kept, the second row overwrites the first in the database. `term` 0.7.0 fails the same check: it has two versions of one function behind `#[rustversion::before(..)]` and `since(..)`, an
attribute macro that ploke does not evaluate. In all, 9 of 936 packages have clashing IDs: 15 macros, 3 modules (`cfg_attr` with
`cfg`), 2 functions and 1 method (`rustversion`), 1 import (`tools/dup_ids.rs`).
*Crash proved; overwriting read.*
*Fixed 2026-12-28.* A repeated macro or import gets a number in its ID; the first keeps the ID it had. After merging, one pass checks that every ID and relation is there once, and a clash is an
error that names both items (`SynParserError::SharedId`). `prune` compares sets of IDs and returns an error. Of 936 packages, `ahash` 0.7.8, `matrixmultiply`, `serde_with` and `term` now parse; `self_cell` and `strum_macros` 0.26.4, which lost an item
in silence (`#[rustversion]`), are refused.

**F53. Rebuilding the keyword index covered names only, and the loop relies on it.** **Fixed 2026-12-28.** `ploke-eval` rebuilds at
setup and after every applied edit. A rebuild now reads each item's code first, if the service can read files. Items whose
file changed since it was stored are found by name only, and one warning gives their number. Reading all code and rebuilding took
5 s for `ploke-tui` (2,705 items) in an unoptimised build; `ploke-eval` pays this after every edit.

**F54. After indexing, keyword search limited to one crate found nothing.** **Fixed 2026-12-28.** `FinalizeSeed` emptied the table that
the crate filter looks in. *Covered by `keyword_search_finds_code_in_one_crate`.*

**F55. `count_complete_embeddings` always returns 0.** Its query says `at: 'NOW'` instead of `@ 'NOW'`, which matches nothing
(`multi_embedding/db_ext.rs`, `script_complete_nodes_rhs`). Only debug output uses it. *The query form is proved; the function was read.*

**F56. Search returns an item together with what contains it.** Traits and inline modules are searched with everything inside them,
so a trait and its method, or `mod tests` and one test, can both be returned. Results are only checked for equal IDs;
`AssemblyPolicy::allow_overlap` does nothing. Impls are not searched, so an impl and its method cannot both match. Keyword search,
10 results a query: `ploke-db` 30 of 59 queries, 76 of 590 results (46 function in module, 29 method in trait);
`petgraph` 13 of 44 queries, 30 of 440 results. Functions in modules did this before; methods in traits are new to dense search since
F41. The repeated text uses up the token budget (2,048 a file by default). *Measured with `tools/overlap.rs`; dense search not measured.*

**F57. A method was shown without its type.** **Fixed 2026-12-28.** `Lamp::new` appeared as `crate::lamps::new`, a path that does not
exist and that the edit tool cannot use. The path now names the type or trait (`helpers::method_owner`), and items in inline modules
show their real module. The exact lookup tools accept these paths. Two impls of one type can still share a path
(`From<u8>` and `From<u16>` for `Lamp` are both `Lamp::from`), and the text is still the method alone, without the `impl` line.

**F58. The edit tool ignored the type in a method path.** **Fixed 2026-12-28.** `crate::m::PrivateStruct::new` edited `SimpleStruct::new` if
that was the only `new` in the module. If several types had the method, every edit was refused as ambiguous: `FanOut::run` in the runs
of 2026-05-25 and 2026-06-01 (7 candidates in the second). Methods of types at the crate root were always refused. Refusing was a deliberate stopgap from
2026-04-08, because the type could not be checked then. Several real matches are still refused.

**F59. Lookup by path matches enclosing modules.** `graph_resolve_exact` and `resolve_nodes_by_canon` accept any module that contains the
item, so `crate::Hidden` finds `crate::tests::Hidden`, and an edit would change it. The same rules find the file of an item in an inline
module, and find a module by its own path, so they cannot just be removed. *Proved with a small package; not fixed.*

**F60. Some shown paths are still not real paths.** A method's path uses the module of the impl, not of the type: with `Lamp` in
`crate::kinds` and its impl at the root, `crate::Lamp::new` is shown (9 of 49 impls of local types in `ploke-db`, 19 of 324 in `petgraph`).
Associated consts and types are shown without their owner. *Measured; not fixed.*

**F61. Rescanning a changed file drops its associated consts and types.** After any code change in a file, `scan_for_change_target` keeps
only items found through `Contains` and module lists. Associated consts and types are kept in the general lists and are reached only by their impl or trait
edge, so `retain_all` removes them. Their old rows are retracted and the new ones never written. Their edges are written, so they point at nothing (5 from impls and 2
from traits in the test package). Methods survive because they are inside the impl. Indexing the crate again restores them. *Proved with
`tools/rescan_probe.rs`. Fixed 2026-12-28, see F63.*

**F62. Comment and formatting changes are not noticed, so edits can hit the wrong code.** The file check before reading, writing and rescanning
hashes tokens, which leave out comments and whitespace, but the stored positions are in bytes. After one comment was added at the top of a file, the
rescan reported no change and reading `second` returned part of `first`. With a comment as long as the line it displaced, editing
`second` **replaced `first` and reported success**. Otherwise the edit was refused, but only because the result did not parse. Running `cargo fmt` or adding a comment
outside ploke is enough. ADR-017 describes this problem and its fix; ADR-018 assumes the token hash detects it. *Proved with `tools/stale_probe.rs`. Fixed 2026-12-28:* `file_mod.file_hash` holds the
`FileHash` of the bytes that were parsed, and every read or edit by position and every rescan compares it. A changed file is refused with `ContentMismatch`. The two
hashes are different types, so neither can be passed for the other.

**F63. Rescanning does not handle added or deleted files.** A function in a deleted file stayed in the database, even after indexing the crate
again: only changed files are passed to `retract_file_descendants`, not removed ones. A function in a new file was not added by the scan, because
only files already stored are kept; a code comment leaves that to a later indexing step. A full index does add the new
file. *Proved with `tools/rescan_probe.rs` and `tools/reindex_probe.rs`. Fixed 2026-12-28, with F61 and F66:* a rescan and a full index now take the same path (`Database::store_crate`). The parse
is turned into rows in memory, compared with the stored rows of the crate, and only the differences are written, in one transaction (`ploke-transform/src/transform/replace_crate.rs`).
A table, `id_crate`, records which crate owns each ID, so "the rows of this crate" is known and not worked out from edges. `rescan_equals_index.rs` compares every row with those of a fresh
index after each kind of change.

**F64. A trait's `type Item;` has no node.** `trait_associated_type_node` returns nothing if there is no default. The bounds are kept on the trait, but the
name cannot be looked up, and nothing reports it. *Proved with `tools/rescan_probe.rs`.* *Fixed 2026-12-28*: associated consts and types have their own IDs, nodes and tables (`assoc_const`,
`assoc_type`), and a type without a default has a node without a type. On 936 packages 8,891 consts and 11,731 types moved out of the free lists, and 1,339 items have a node that had none, those of edition 2015 included. Keyword
search now covers them, and `Self` in an associated const is linked. Test file: `associated_items.rs`.

**F65. Three queries in `ploke-db` leave out `@ 'NOW'`.** `ANCESTOR_RULES`, `get_embed_rel` and `get_nodes_by_file_with_cursor` in `database.rs`.
None of them runs: the only caller of `get_embed_rel`, `get_embedded_node_data`, has no callers itself. *Read.*

**F66. A full index never removes old rows.** It writes what it parses and retracts nothing. If code changed since the last index and no scan ran in
between, deleted items stay, and an impl that moved is stored twice with its methods and consts, because its ID changed (F51). *Proved with `tools/reindex_probe.rs`. Fixed 2026-12-28, see F63.*

**F61, F63 and F66 are not time-travel mistakes.** Checked 2026-12-28 by reading every version of each row with `tools/hist_probe.rs`. The lost consts
have an `ASSERT`, a `RETRACT` and no later `ASSERT`; a free const in the same file has one. The deleted file's function has no `RETRACT`. In F62 no row changes
at all. One slip was found: `retract_relation_rows_by_id` read without `@ 'NOW'`, so it could retract a row twice. That was harmless, and the function is gone since the fix of F63.

**F67. An array length that is not a plain number is lost.** The parser keeps the text (`[u8; N]` has size `N`), but `transform/type_node.rs` parses it as an
integer and stores null if that fails, so `[u8; N]` and `[u8; M]` look the same in the database. *Read.*

**F68. Code in `tests/`, `examples/` and `benches/` is not indexed** when a package has a library or binary (`build_parse_inputs`, "legacy parse mode", `49257c860`). Before that
commit only `src/` was read. The owner calls this close to a dealbreaker, because an agent cannot find or edit those tests. 386 of 936 packages have `tests/*.rs`; ploke has
about 830 tests there. `cfg(test)` code in `src/` is indexed (ADR-021). *Fixed 2026-12-28*, design in [test-targets.md](test-targets.md). Every target has a tree of its own, built from the files it reaches. A test, example or bench that cannot be read is left out, listed in `skipped_targets`
and reported to the user; a broken library or program is an error, as before. On 936 packages: 23,494 more functions, 3,534 types, 2,215 impls and 5,560 modules. The same 929 packages parse, and the links of their libraries and programs are the same in all but three,
where a root file outside `src/` now has the path `crate`, which changes the IDs of its items. In a second step, their `use my_library::Item` and `my_library::Item` lead to the library, also under a name from `extern crate`.
With F94 that is 33,686 more import links and 27,782 more type links, and none of the earlier links is gone. Test file: `test_targets.rs`.

**F69. A file mounted with `#[path]` is stored under the wrong module path.** For `#[path = "other.rs"] pub mod p;`, the file's module is stored as `crate::other`; rustc calls it `crate::p`. The module tree has
the right path, but it is not written back. Exact lookup compares the stored path, so asking for an item in `crate::p` should fail. *Path proved with `tools/mod_links.rs`; the lookup was read.* *Fixed 2026-12-28*, together with worse cases found on the way: a module declared inside such a file was lost
without a message (`tokio`, `serde`, `jiff`, `getrandom`), as were the modules of a program whose root is not `main.rs`. Paths now come from the declarations (proposed ADR-026). On 936 packages, 13 gained modules (37 in all), with 45 functions and 48 types.
Only `regex-automata` 0.1.10 has fewer import links, five, and those had been right by accident (F94). Test file: `module_files.rs`.

**F70. Where the typed IDs prove less than they seem to.** An ID's type says what kind of thing it names. These are the gaps (`tools/id_gaps.rs` for those marked proved):

- `UnresolvedNodeId` is in `PrimaryNodeId`, so a failed import can be the source of an `ImportedBy` link as if it were an item (*proved*). The comment on the type says it is not a primary node. The only reason
  ever given is `PathNotFound`. None of this is stored. *Fixed 2026-12-28 (task 4):* the ID type is gone.
- `ConstNodeId` and `TypeAliasNodeId` serve both module items and associated items, so `Contains` could take an associated const. The code does not do this today (*proved on a small package*). rustc has separate
  kinds: `Const` and `AssocConst`, `TyAlias` and `AssocTy`. ploke already separates functions from methods.
- `test_ids::TestIds::new_test` is public, and the rescan uses it to turn a database UUID into a `ModuleNodeId` (`app_state/database.rs:1566`). The kind is never checked.
- Every typed ID derives `Deserialize`, so a module's ID can be read back as a `FunctionNodeId` (*proved*).
- The database returns plain UUIDs, so the types end there (read).
- The visitor asks for an ID by a runtime `ItemKind`, gets an `AnyNodeId`, and narrows it, often with `unwrap` (read).

**The uniqueness check, run on published packages.** `tools/dup_rels.rs` applies the `validate` rule in linear time. Of 936 packages, 931 could be checked and nine have repeated
edges, the same nine as in F52. `ahash`, `matrixmultiply`, `portable-atomic`, `serde_with` and `term` already fail to index; `litrs`, `self_cell`, `sqlite` and `strum_macros` succeed, and one item
replaces another. No repeated edge has an impl as its cause. *Proved, except the overwriting, which was read.*

**F71. Positions were wrong in a file that starts with a byte order mark or a `#!` line.** `syn::parse_file` and `syn1::parse_file` cut both off before parsing, so every stored position was
too small by their length (3 bytes for the mark), and the file hash cannot notice because the file has not changed. Two of about 34,000 files in the local registry have a `#!` line and none has the mark,
which some Windows editors add. *Fixed 2026-12-28 with F62:* both are replaced by as many spaces before parsing. Test: `positions_count_a_byte_order_mark_and_a_shebang_line`.

**F72. Four queries for listing nodes read old rows.** `get_unembed_rel`, `get_embed_rel`, `get_nodes_by_file_with_cursor` and the unused half of `get_unembedded_node_data` read tables without `@ 'NOW'`, so after a
rescan they also return deleted items and replaced file hashes. Only tests and `xtask` call them; indexing uses `get_rel_with_cursor`, which is correct. *Read; not fixed.*

See [eval-storage.md](eval-storage.md) and [ui-performance.md](ui-performance.md).

**F73. Removing or exporting a crate left its type rows out.** `remove_namespace` and `export_namespace` found rows by following `Contains` edges from the crate's files. Type rows, type uses, and
associated consts and types are not reached that way, so a removed crate left them behind and an imported crate came back without them. *Read, then covered by
`a_crate_can_be_removed_and_imported_without_loss`. Fixed 2026-12-28 with F63:* all three use the `id_crate` table.

**F74. A crate that leaves a workspace keeps its rows.** Indexing a workspace replaces the rows of each current member. Nothing removes a former member. `workspace_drift_status` does report it.
*Read; not fixed.*

**F75. A rescan does not update the workspace row.** A change to `resolver`, `exclude` or the shared package version in a workspace's root `Cargo.toml` causes its members to be parsed again, but the
`workspace_metadata` row stays as it was until the next full index. A member that was added is reported by `workspace_drift_status` and not indexed. *Read; not fixed.* Found by the review of tasks 1 and 2.

**F76. Renaming or moving a package left it stored twice, or refused.** A crate's ID comes from its name, so after a rename the old rows were not found and stayed under the same folder. After a move the
new folder was refused, with advice that could not be followed when it was the only crate loaded. *Fixed 2026-12-28:* a parsed crate replaces every crate stored from its folder, and one of the same name whose
folder no longer has a `Cargo.toml`. Two folders that both exist are still refused. Tests: `a_renamed_package_takes_the_place_of_the_old_one`, `a_moved_package_takes_the_place_of_the_old_one`.

**F77. Embeddings could stay outdated after a failure.** Graph rows and search rows were written in two steps. If the second did not happen, for example because a later member of the workspace was refused, a
changed function kept its old vector and no later scan noticed. *Fixed 2026-12-28:* both are in one transaction. Test: `embeddings_are_dropped_even_if_a_later_member_is_refused`.

**F78. A crate counted as current although newer parser code would store other rows.** *Fixed 2026-12-28:* the stored hash also covers the source of `syn_parser` and `ploke-transform`, computed when they are
built. After a change to either, every saved crate is parsed again on its next scan.

**F79. Saved proposals that cannot be read were ignored, then replaced by the next save.** Task 1 changed a field of saved semantic edits, which would have triggered this. *Fixed 2026-12-28:* the file is
renamed to `proposals.unreadable.json` and an error is logged. The proposals in it are not converted: they refer to positions that task 1 made invalid. Test: `proposals_load_corrupted_file_is_graceful`.

**F80. A dependency with a hyphen was not recognised.** `use proc_macro2::Span` was compared with the name in `Cargo.toml`, `proc-macro2`. The import then counted as a missing local item. No wrong links came of it.
*Fixed 2026-12-28* (`ParsedCodeGraph::is_dependency`), with dev-dependencies, which test modules name. Found by the report of task 4.

**F81. A module called `tree` was skipped in import paths.** `resolve_path_relative_to` had a rule for the prefix `tree::`, left by a rename of `crate` in May 2025 (`60d5ea1ad`). `use tree::branch;` looked for `branch` in the
wrong module. *Fixed 2026-12-28.* Test: `every_gap_has_a_cause`.

**F82. `use crate::hex` was taken for the external crate `hex` when a dependency has that name.** *Fixed 2026-12-28.* `crate::` always means this crate. Same test.

**F83. Linking takes time that grows with the square of the crate.** `find_node_unique` reads every list of the graph for one ID, and the module tree and the type resolver called it for each candidate name. In a debug build,
building and linking `syn` takes 16 s and `ash` does not finish in 100 s. *Fixed 2026-12-28 for types,* which now look names up in an index of the modules: `petgraph` went from 7 s to 0.06 s with the same links.
*Fixed 2026-12-28 for imports too* (task 14): the items are put in one table by ID for each tree, and the modules that a glob import reads are found once and not at every lookup. In a debug build `syn` takes 1.7 s for everything, before 32 s with its tests; `petgraph` 0.8 s, before 5.3 s; `ash` 11.4 s, of which nearly
all is parsing 3 MB of source, and before it did not finish in two minutes. The results for the other packages are the same, byte for byte.

**F84. A type path through a file module had no link.** In `file::Type`, with `mod file;`, the resolver looked for `Type` in the declaration, which has no items, and never in the file. It also took every path that starts with the
name of a dependency for external, even if a local module has that name. *Fixed 2026-12-28:* 421,308 type links in 936 packages became 428,030, in 259 packages, with none fewer. Found by the report of task 4, as "missed".
Test: `a_type_path_follows_file_modules_and_prefers_local_names`.

**F85. `#[cfg_attr(a, cfg(b))]` is not evaluated.** rustc adds `cfg(b)` when `a` holds, so the item may be gone; ploke keeps it. Three modules in `portable-atomic` 1.11.0 are then there twice, and the package is refused with "Duplicate
definition path". An item that should be gone and has no twin stays without a message. *Seen 2026-12-28; the second part read, not proved.* *Fixed 2026-12-28*: the attributes of an active `cfg_attr` are added after it, also `path`, which 22 packages use to choose a file. On 936 packages, 15 gained
modules, with 218 functions and 63 impls. Not for fields and variants, where `cfg` is not evaluated either (F28). Items inside a const were left out by mistake at first; added after the review.

**F86. `use a::B as _;` was stored with the path `a::B::_`.** The `_` was added to keep IDs apart, and went into the path too, so the import never linked. *Fixed 2026-12-28.* Test: `repeated_macros_and_imports_are_all_kept`.

**F87. The hash that says a stored crate is current did not cover the code that makes the IDs.** It covered `ploke-transform` and `syn_parser`, and not `ploke-core`, the parser's macros or `Cargo.lock`. After a change there, a crate
with the old IDs would have counted as current. *Read by a reviewer; fixed 2026-12-28* (`ploke-transform/build.rs`).

**F88. An import whose path goes through `mod name;` was often not linked.** `resolve_path_relative_to` looked for the next name in the declaration, which has no items, as in F84. It also gave up when a module and a function
share a name, as in `use crate::algo::astar::*`. An index of paths hid this for most items, but the index does not hold modules. *Fixed 2026-12-28.* On 936 packages: 915 more imports and 4,517 more type paths have a link, none fewer. Test:
`an_import_path_goes_through_file_modules`. Left: `use crate::EitherOrBoth::*` in `itertools`, where the enum is itself imported.

**F89. In edition 2015, generic parameters were never stored.** `process_generics_syn1` was a TODO that returned nothing, so each use of `T` was a name that nobody defines. *Fixed 2026-12-28*: 2,816 more type links in 49 packages. Test:
`both_editions_have_the_same_generic_parameters`. Associated consts and types were missing there too; fixed with F64.

**F90. `extern "C" { .. }` blocks are not visited.** Functions, statics and types declared there have no node and no message. rustc has them as items of the kinds `ForeignItemFn`, `Static` and `ForeignTy`. *Read by a reviewer.*
*Fixed 2026-12-28:* functions and statics are items of the module around the block, as in rustc, without a body or value. The `cfg` of the block counts for each. `unsafe`, `safe`, the ABI, `#[link]` and a final `...` are not stored. Tests: `extern_blocks.rs`.
`type Name;` has no fitting node: in nightly Rust it is a type of unknown size, and under `#[wasm_bindgen]` a macro makes a struct of it. It is listed in `foreign_types()` of the graph, like the macro calls that are not expanded, and `cargo xtask unresolved` shows it. *Question for the owner:* should it get a node of its own?

**F91. `use a::*` links only `pub` and `pub(crate)` items.** rustc takes everything the importing module may see, so `use super::*` in a child module also brings the parent's private items and imports. ploke leaves these out without a message
if at least one other item was linked. *Fixed 2026-12-28*: a glob links what the importing module may see, also for `pub(super)` and `pub(in path)`. On 936 packages 235 more imports and 1,340 more type paths have a link, none fewer. Test: `a_glob_brings_in_what_the_importing_module_may_see`.

**F92. A dense search returns bare associated items before better matches.** `type Output;` is embedded as that text alone, without its trait, so it is near any short generic query. The test for `GenericUnion` found the union among the first 10
results and now finds it at place 13, behind two such types. Trait methods without a body have the same problem. *Proved with `test_search_unions`, which asks for 10 and fails.* Not fixed: what to embed for a short item is a design question.

**F93. A library outside `src/` loses its modules.** With `path = "lib.rs"` in the manifest, `mod foo;` is `foo.rs` beside it, but discovery reads only `src/` and the root file. `gl_generator` 0.14.0 loses two modules. Now logged for each `mod` line. It is the only one of
936 packages. *Proved.* *Fixed 2026-12-28 with F97:* `gl_generator` now has 630 links in its library, before 20.

**F94. An import through a glob re-export is not linked.** For `pub mod dense { pub use dense_imp::*; }`, `use dense::DenseDFA` finds nothing, since the item is not in `dense` itself. rustc follows the glob. `cargo xtask unresolved` counts these under "perhaps from a
glob import" or "through an import". *Proved with `regex-automata` 0.1.10 and a small package.* *Fixed 2026-12-28.* A second pass over the imports that the first one left follows other imports and glob imports, and repeats until nothing new is found. As in rustc, a glob import gives a name only to modules that may see it, a module's own names hide those of its glob imports,
and an import is never linked in a circle. Test file: `test_targets.rs`.

**F95. Faults of tasks 6 and 7 that a review found.** Each has a test that failed first. *Fixed 2026-12-28*, except the last two:

- A package path with `..`, as for the workspace member `../other`, lost every module but the root, with only a log line. New with task 7, and not seen in the 936 packages, which have plain paths.
- A glob import could make a valid package fail, if an item in the module is `pub(in path)` and the path goes through a `pub(super)` module or meets an import of the same name. The module after `in` is always one around the item, so it is now found by counting.
- `use m::*` brought nothing if `m` is mounted with `#[path]`, and was not reported.
- `cfg_attr` was not applied inside `const _: () = { .. }`.
- A new `const _` changed the IDs in later `const _` blocks of the file. They are now numbered in their own module, as rustc does.
- The modules of `src/bin/tool.rs` had paths such as `crate::bin::tool::helper`; rustc says `crate::helper`. A test of task 7 had fixed the wrong value in place.
- Task 6 had raised the limit in `test_search_unions` from 10 to 15 results to make it pass. That loosened a check, so it is back at 10 and the test **fails** until F92 is decided.
- *Open:* a file mounted twice loses the children that only its second place has (now logged; see ADR-026).
- *Open:* a `mod` line without a file is only logged. rustc stops. In the 936 packages there are 9 such lines, so refusing is possible (question for the owner).
- *Open, read but not tested:* `[target.*.dependencies]` entries replace a main dependency of the same name, with its `optional` flag (`discovery/mod.rs`). A trailing comma in the `where` clause of an impl probably changes its ID. `#[cfg_attr(not(test), cfg(..))]` is judged for a normal build only.
- ADR-026 replaces the mechanism of the accepted ADR-025, and the owner has not accepted it yet. The uniqueness check runs once, after merging, and no longer after files are removed.

**F96. The names of struct and union fields were stored wrong, and fields after the 255th were lost.** The code that makes a field's ID wrote into the name itself, so `lamp` was stored as `idunnamed_fieldlamp` with a zero byte. Fields were counted with a `u8`, and `zip` ended with it. Old, and met while doing task 11.
*Proved, fixed 2026-12-28* (`fields_keep_their_names_and_none_is_lost`). Field IDs change, so a stored workspace has to be indexed again.

**F97. Faults of tasks 8 and 9 that a review found.** *Fixed 2026-12-28*, each with a test that failed first, or with the reviewer's package as proof. Tests are in `test_targets.rs`.

- A valid package could be refused with "multiple type candidates": names behind nested glob imports were taken without asking who may see them. For the same reason `Result` in a test could lead to a private alias of the library.
- `use my_lib::connect` led to the private module `connect` and not to the function or macro of that name. In 936 packages 27 had such a link, for example `use syn::parse_quote` and `use crossbeam_channel::select`.
- A file used by the library and by a program, reached through the name of the library, was looked up in the program.
- `use ::core::fmt` could lead to a local module `core` (`indexmap`). Older than task 9.
- With `autotests = false`, or with a target outside `src/`, `tests/`, `examples/` and `benches/`, the modules of the target were lost with only a log line. Files that a `mod` line names are now read wherever they are in the package, in a further round of parallel parsing: 2,451 functions more in 936 packages.
- A test file that does not parse was handed on as an empty graph. It is now an error in the results, and `ParsedFiles` carries it to the merge.
- The function that resolved types without knowing the library is gone.

All lookups of names now go through one function, `Place::lookup` in `resolve/unresolved.rs`. A `Place` is a module together with the target that looks at it, so a file of two targets cannot be looked up in the wrong one by mistake.
Known difference from rustc: a glob import that brings nothing visible counts as reading no module.

**F98. Items inside a block of an initializer are stored as items of the module.** In `static A: X = Lazy::new(|| { let a = { static B: .. }; let b = { static B: .. }; .. })`, both `B` get the same ID, as if they stood beside `A`. This is valid Rust. `regex-automata` 0.4.9 has it in a generated test, so its integration test is left out, with a message.
Items inside function bodies are not modelled at all (ADR-024). rustc gives each block with items its own scope.
The same in `const _: () = { pub struct Null; .. }`: there the IDs differ, since the const is part of them, but the names count for the whole module. `typenum` has two such `Null` in one module, and with enough stack to parse it (F24) it is refused with "multiple type candidates". An import could also lead to such an item, which rustc
does not allow. *Proved.*
**Fixed 2026-12-28.** A new relation `InitializerItem` goes from the const or static (`InitializerId`) to each item directly in its block, `use` lines included, which were dropped before. Names are looked up in the block, then in the blocks around it, then in the module, as in rustc. Nothing outside sees them.
Items deeper in the value are in executable code and no longer in the graph, as ADR-024 says for function bodies. Test: `initializer_items.rs`.
If the block imports a name whose target ploke does not know, such as one from another crate, the lookup stops there. The name then has no link and is reported, instead of leading to an item of the module that rustc would not take. Glob imports in modules still have the gap described under F36: there such a name does not hide the one from the glob.

**F99. A file outside the package that `#[path]` names is not read.** rustc reads it. An existing test, `test_path_attribute_handling`, expects that there is no link. Published packages cannot have such files, so the 936 packages say nothing. Reading them would let ploke index files outside the folder that the user chose, so this is a question for the owner.

**F100. Faults of tasks 11 to 14 that a review found.** *Fixed 2026-12-28*, each with a test that failed first (`name_lookup.rs`, `extern_blocks.rs`, `cfg_attributes.rs`). The first two are regressions of this branch.
A review of the first version of these fixes, and the full tests, found four more faults in it, repaired before the commit: trees of a single target had no import links; an import that was only half linked could lead to a wrong item; an import hid the module that its own path goes through; built-in attributes such as `#[link_name]` counted as macros. A run on 1,240 packages then found a fifth (`h2`).

- An `extern` block under an attribute macro such as `#[wasm_bindgen]` was read as if the macro were not there. `js-sys` has two `new` in such blocks, which become methods, and was refused for a shared ID. The block is now listed as a macro call that is not expanded, as `cargo xtask unresolved` shows, and its content is not read.
- A module's own `enum Error` did not hide `struct Error(String)` from a glob import, since the struct is a value too. The package was refused with "multiple type candidates" (`combine` 4.6.7).
- Imports were linked in two passes, and the first did not ask who may see an item (`jni`, `crossterm`), and stopped at the first of a module and a function with one name. There is now one pass, `ModuleTree::link_imports`, which repeats until nothing new is linked. As in rustc, that an import has no name of some kind counts only when nothing else can be linked.
- `cfg` on parameters and generic parameters was ignored. Not covered: parameters inside a type `fn(..)`, and `cfg_attr` on a parameter.
- Macro calls in the block of a const or static were not recorded. They are now, with the const or static as owner.

Names are now looked up for types, values and macros apart, as in rustc. On 936 packages the same ones parse. A glob import no longer "brings in" `impl` blocks, which have no name: 70,646 links fewer. Of the other links that are gone, those I looked at were wrong or now go through the `use` that re-exports the item.

**F101. A `cfg` whose name starts with `target_` but is not a known one is refused.** `not(target_abi_macabi)` is valid, but the `cfg` parser expects `= ".."` after such a name. `objc-sys` 0.3.5 and `objc2` 0.6.4 do not parse for this reason. *Proved.* Not fixed.

**F102. `syn` 1 does not read a parameter without a name.** Edition 2015 allows `fn add(&mut self, Self);` in a trait. `fxhash` 0.2.1 is refused for it, with "expected `:`". *Proved.* *Fixed 2026-12-30:* a file that `syn` 1 cannot read is read again with `_:` in front of such types, as tokens at the place of the type, so no position changes (`visitor/unnamed_params.rs`).

**F103. Modules in the block of a const or static keep the path of the module around it.** Two blocks that each have `mod imp { .. }`, or one beside a module `imp`, are refused with "Duplicate definition path". This is valid Rust and older than F98, whose repair does not cover it. None of the 1,240 packages has it. *Proved.* Not fixed.

**F104. An `impl` deeper in the value of a const or static is left out without a message.** In `const _: () = unsafe { impl Tr for A {} };` rustc counts the `impl` for the whole crate. Since F98 ploke leaves out everything in executable code, as ADR-024 says. For `impl` blocks that is a real gap, also in function bodies. *Proved.* *Question for the owner:* should they at least be reported?

**F105. Lookups, searches and navigation read the whole graph several times.** To find the file of an item, the queries built the ancestors of every item and then kept the wanted one. The links added on 2026-12-28 (imports, modules, tests and benches) made that slower still. *Fixed 2026-12-29:* the queries start from the wanted items and read the link table once, and a dense search asks the vector index once for all kinds of items, not once for each.
The stored tables are the same. On two databases (`ploke-tui`; and `ploke-tui`, `ploke-eval`, `ploke-db` and `syn_parser` together) 13 recorded outputs with 1,269 lines are identical before and after; for one of them, only the first 128 lines could be compared.
An index by `target_id` would have been faster still, but Cozo 0.7.6 then gives wrong rows. See `docs/dependency_details/cozo/time-travel-in-ploke.md`.
Release build, median. The first three columns are `ploke-tui` alone, the last two the four crates together:

| | before 2026-12-28 | before this | now | four crates, before this | now |
|---|---|---|---|---|---|
| lookup by path | 58 ms | 99 | 1.4 | 580 | 2.3 |
| lookup without file | 58 | 99 | 16 | 569 | 75 |
| edges of an item | 70 | 211 | 34 | 673 | 177 |
| neighbours | not there | 170 | 38 | 946 | 179 |
| 15 items by ID | 190 | 210 | 18 | 2,694 | 78 |
| dense search, all kinds | not comparable | 1,610 | 18 | 8,711 | 85 |

`paths_from_id` (6.5 s) and `get_unembedded_node_data` (1.6 s) are unchanged; only tests use them. What still grows with the graph is the one pass over the link table.

**F106. Two integration tests of `ploke-tui` disturb each other.** `targeted_scan_refreshes_changed_member_independent_of_focus` renames `nested_value` in the tracked `ws_fixture_01` for a moment, and `workspace_load_crates_conflict_preserves_runtime_state` reads that name. Each file has its own `fixture_lock`. On 2026-12-29 the second one failed in 5 of 9 runs; without the first, in none of 8.
*Fixed 2026-12-29:* the three tests in `workspace_status_update.rs` edit a copy in a temporary directory, so nothing changes `ws_fixture_01` any more.
The same fault in the library tests: `insert_rust_item_stages_file_scope_edit` read `structs.rs` of `fixture_nodes` while the edit tests changed it. It failed in 1 of 16 runs beside two of them, never in the whole suite. It now holds their lock, `FixtureRestoreGuard`. Of F22, `fixture_nodes` and `fixture_update_embed` are left: tests still edit and restore the tracked files.

**F107. The database cache of `ploke-eval` did not notice the new tables and IDs.** An old cached database was opened, and then lookups and searches failed with an error. *Fixed 2026-12-29:* `STARTING_DB_CACHE_VERSION` is 5, before 4, so each task is indexed once more. Raise it with every change to the stored tables, the IDs or what gets indexed.

**F108. Values that are stored wrongly or not at all.** Found 2026-12-29 by printing every table for a small package (`source_to_rows.rs` in `ploke-db`) and reading the rows against the source. *Proved. Fixed 2026-12-29, all four; the last three with task 3.*
- `generic_lifetime.kind` and `generic_const.kind` were always `"Type"` (`transform/secondary_nodes.rs`). No query in the workspace reads them. *Fixed 2026-12-29.*
- `import.vis_kind` of `extern crate` is always `"public"` (`transform/imports.rs`). The parser treats the same import as private, and `ImportKind::ExternCrate` has no place for a `pub`.
- `array_type.size` is a number only for a literal. For `[T; N]` it is empty, although the parser has the text.
- Of `Trait<Name = u8, SIDES = 1>` only `u8` is kept: neither the name nor the constant (`visitor/type_processing.rs`). Lifetime arguments and the default of a const parameter are left out too.
Now: `extern crate` keeps its visibility, `array_type.length` is the text, and `type_argument` has one row for each generic argument.

**F109. `use a::b::{self}` also links to a function named `b`.** `self` in braces imports only the module. In `rayon-core`, `use crate::broadcast::{self, …}` links to the module and to the function `broadcast`. Found 2026-12-29 by comparing links with rustdoc's output for 9 crates. *Proved. Not fixed.*

**F110. The tests of `syn_parser` do not compile with its default features.** `tests/common/type_use_resolution.rs` and others import `resolve::type_resolution`, removed in `2bda59c9b` (2026-06-07). They compile only with `typed_type_graph`, which switches off the tests of type aliases and unions, so those run in neither setting. *Proved with `cargo check`. Fixed 2026-12-29: `typed_type_graph` is a default feature.*

**F111. A rescan costs more than indexing the whole crate again.** Found 2026-12-29 with the measuring program, release build, one comment added to `src/lib.rs`:

| Crate | Full index | Rescan |
|---|---:|---:|
| semver 1.0.27 | 26 ms | 46 ms |
| syn 2.0.100 | 435 ms | 694 ms |
| tokio 1.52.3 | 624 ms | 982 ms |

Two causes, read in the code: every file is parsed and linked again, and `differences` (`replace_crate.rs`) reads every stored row of the crate to compare it. An unchanged crate costs 0.5 to 7 ms, since only the files' hash is compared.
*Not changed: how changes are found is parked by the owner.* Options for that talk, not worked out: compare only the tables' rows that belong to files whose hash changed, plus the links; keep the parsed files in memory between rescans;
or the owner's plan of a kept module skeleton with synthetic and canonical IDs. rust-analyzer keeps a summary of each file ("item tree") and parses only the changed file again, but computes names for the crate anew when a file's items change.

**F112. The cost of finding one item grows with the crate.** `graph_resolve_exact` for a function in the crate root: 0.9 ms in `semver`, 33 ms in a generated crate of 400 files; allocations grow by the power 0.95 of the number of files. `neighbors` the same (0.94). *Corrected 2026-12-29:* the figure for `neighbors` is no evidence. The function measured is in the crate root next to all `mod` items, so the answer itself has 400 siblings. To be measured on an item in a small module.
The rules walk from the module down through everything in it (`item_rules`, `ABOVE_WANTED_RULES`) and `READ_LINKS_ONCE` reads all links. *Not looked into yet.* rust-analyzer keeps a map from name to item for each module.

*Fixed 2026-12-29 (task 3b), see [design-item-lookup.md](design-item-lookup.md).*

**F113. Parsing grows faster than the number of files.** Allocations grow by the power 1.37 between 100 and 400 equal files, measured with `cargo xtask measure`. Something is done again for each file. *Fixed 2026-12-29:* `debug_mod_stack` runs for each `mod` line and made a text of all modules so far, also when that log is off. Now it returns first unless the log is on. Growth 1.37 -> 1.23; with 400 files 27% fewer allocations while parsing and 16% while indexing. Time: no difference that can be told from noise. No test guards it but the measurement.

**F114. A package with a `[workspace]` section of its own is not indexed.** `resolve_index_target` (`ploke-tui/src/parser.rs`) and `parse_workspace` take only the packages listed in `members`. Cargo always counts the package of the same `Cargo.toml`
as a member too. With no other members nothing is stored, without an error; with members the root package is missing. *Proved 2026-12-29* with `semver` and an empty `[workspace]`. First in the queue, since items are lost without a message.

**F115. `Cargo.toml` is read again for each file.** `crate_effective_edition_inner` (`parser/visitor/mod.rs`) parses the manifest for the edition, once for each file, and `ActiveCfg` with its default features is built once for each file too. *Fixed 2026-12-29 (task 3a): discovery reads both once, into `CrateContext`; linking, which read the manifest for each target, takes them from there too.*
An unreadable manifest gave no edition, without an error.

*F114, cause and scope, 2026-12-29:* the rule "only what `members` lists" has no reason in the history. It affects checkouts: published packages have the section removed. A path dependency inside the folder is a member too (`criterion` lists none and has `plot`), so adding only
the root package would still lose one without a message.

**F116. Workspace status with one loaded package does not look for new members.** `collect_workspace_status_report` compares with the manifest only if more than one package is loaded. *Turned down 2026-12-29: ploke cannot tell a new member from one that the user left out. See the log in RUN.md.*

*F114, limits found by the review of 2026-12-29:* `members` with `crates/*/*` or `crates/**` is not expanded (one `*`, last part only), and since F114 this also stops the parsing of selected packages and the status. `workspace_root_from_pwd` and `resolve_loaded_crate_target` drop the error of an unreadable member (`.ok()`), so the user hears that the target is missing. Path dependencies under the old spelling `[dev_dependencies]` may be missed: not checked. *Task 1b.*

**F117. With several crates loaded, the crate in focus depends on where the project lies on disk.** `SystemStatus::focused_crate` returns the first entry of a map sorted by crate ID, a hash of the absolute path. `set_loaded_workspace` works out the crate that was asked for, and only returns it. The `cargo` tool, saving and the prompt use it. *Proved: `workspace_load_crates_restores_removed_member_and_snapshot_metadata` passes in one folder and fails in another.* *Fixed 2026-12-29 (task 3d), see [design-crate-focus.md](design-crate-focus.md).*

**F118. A TUI test edits a tracked fixture in place** (`fixture_update_embed/src/main.rs`) and puts it back at the end. If it is stopped in between, the change stays. *Seen while it ran. Not fixed.*

**F119. The default of a const parameter is lost.** For `struct Lamp<const N: usize = 2>` the parser keeps the name and the type of `N`, not `2`. For a type parameter it keeps the default. Found 2026-12-29 while writing rows for `fixture_lamps`. *Fixed 2026-12-29:* `generic_const.default`. The test that reads each fixture as edition 2015 showed that the converter for that edition lost it once more; fixed too.

**F120. Parsed, but not stored.** `param` has rows for functions only: the parameters of a method are in no table (their types are, in `type_use`). `transform_impls` and `transform_traits` also store no attributes and no generic parameters of methods, and `transform_traits` no generic parameters of the trait. No error says so. Found 2026-12-29 by reading, after the expected rows of `fixture_lamps` had none for `glow(&mut self, mut level: u8)`. The full list, from a test that takes each node apart without `..`: also the generic parameters of type aliases and associated types, and the attributes of fields and variants. *Fixed 2026-12-29.* The test holds for the fixtures and for 155 downloaded packages (every eighth).

**F121. Edition 2015 gave another graph for the same source, in two places.** (1) The trait of `impl Trait for X` was a `TraitBound` type, and a `Named` type in later editions. The queries take both, so no search was wrong. (2) `self: Box<Self>` or `self: Pin<&mut Self>` was a parameter that is not `self`. Found 2026-12-29 by reading every fixture with both visitors, and 269 downloaded packages of edition 2018 (251,498 nodes): 246 parameters. *Fixed; now no difference.* The type IDs of (1) change for packages of edition 2015 when they are indexed again.
rustc has one `TraitRef` for both places, so `TraitBound` would be the better kind for (1), in all editions. That changes the type ID of each implemented trait: *allowed by the owner 2026-12-29, part of task 3; done:* `trait_ref_type` is the one kind for a trait, wherever it is written.

**F122. The types of a file that linking leaves out stayed in the graph, and in the database.** Known since 2025-07-28 as a limitation of `prune`. *Fixed 2026-12-29 in `merge_targets`: the ID of a type is made from its file, so the types of such a file are its own.*

**F123. Doc comments and attributes that the parser drops.** `FieldNode` and `VariantNode` have no place for a doc comment, and `ImplNode` and `ImportNode` none for docs or attributes. So `/// Its name.` above a field is in no table and cannot be searched. No error says so. Found 2026-12-29 by the review of task 2; for variants I had seen it before and only put it in the log. *Shown by an ignored test, `every_doc_comment_is_stored`.* *Fixed 2026-12-29:* columns `docstring` on `field`, `variant`, `impl` and `import`, rows in `attribute` for impls and imports. The test runs now.

**F124. `/status` with two or more loaded packages calls a package "added" that was left out on purpose.** The members that were not chosen are not stored, so it cannot tell. The same reason for which F116 was turned down. *Read only, by the review of task 2. For the owner, with F116.*

*F116 and F124, fixed 2026-12-30 on `wren/merged`:* the row in `workspace_metadata` has a column `left_out` with the members that were unloaded with `/workspace rm`. The status and the update compare the manifest with both lists, also with one member loaded.

*The update is refused again (2026-12-30, `wren/m-strict`), until the owner decides.* **Now**, `/workspace update` stops while a member is unloaded and names it as unloaded, not added; edits in the loaded members are read by the scan before the next message, and until then a lookup there answers that the index is stale. **If updates ran**, `/workspace update` would read the edits of the loaded members and leave the unloaded one out of the graph. **No longer seen** would be that the update covered a part of the workspace only: code in the unloaded member that uses what changed is not in the graph, and only `/workspace status` would say so. (If yes: drop the refusal for `unloaded_member_roots` in `workspace_update`; the tests `an_update_does_not_list_an_unloaded_member` and `an_update_works_beside_an_unloaded_member` are ready and ignored.)

**F125. A plain `cargo check --workspace` did not compile** from `89e613eaa` to the commit of this entry. My fault: the helpers of the tests became a library, which without `typed_type_graph` contains a module that needs the removed `type_resolution` (F110). The suites always turn the feature on, so they could not show it. *Fixed: the feature is a default of that library.*

**F127. An edit made outside ploke was noticed in one of the loaded crates only.** Before each message ploke scans for changed files, but only in "the" crate in focus (F117). Edits in the other members stayed out of the graph without a word, until the workspace was indexed again. Edits that ploke makes itself were always scanned in the right crate. Found 2026-12-29 by the design for F117. *Fixed with it: all loaded crates are scanned, and what changed is embedded again once, not once for each crate.* Two faults of the first version, found by the review and fixed: a crate that parsed cleared the recorded failure of another one, and embedding again without parsing took new members of the manifest for loaded, after which every scan stopped.

**F128. `[lib] edition` is ignored without a word.** Cargo lets a target have an edition of its own (deprecated). ploke uses that of the package. It matters only if one of the two is 2015. *Read only; seen by the design for F115. An ignored test shows it (`processing/edition.rs`).* *Fixed 2026-12-30* (lane `onefile`): each target is read with its own edition. A file that targets of different editions share has that of the first one.

**F129. Storing a crate costs as much as the whole database, not as the crate.** Found 2026-12-29 on ploke's own workspace of 30 crates, release build: parsing and linking takes 2.1 s, storing 94.8 s. With all of it stored, a comment added to the smallest crate takes 3 ms to parse and 3.5 s to store, for 3 rows. `Table::crate_rows` (`ploke-transform/src/transform/replace_crate.rs`) runs once for each table, and each time reads all IDs of all crates and then the whole table, to keep the rows of one crate. The first storing of a workspace does that for each member, though there is nothing to compare with. *My fault: `859bac6bd`, 2026-12-28. It was measured on single crates only, and `xtask measure` has no workspace either, so nothing showed it.* *Fixed 2026-12-29 (task 3f), see [design-store-cost.md](design-store-cost.md): 1.9 s, and 2 ms.*

**F130. Storing a workspace writes its metadata again even if nothing changed.** `transform_workspace_metadata` (`ploke-transform/src/transform/workspace.rs`) puts the row each time, in a transaction of its own, so the history grows without a change. One row for each indexing. *Seen by the design for F129. Fixed 2026-12-29: the row is written only if it differs from the stored one.*

**F131. The links of a trait leave out its own items.** `graph_resolve_edges` (`ploke-db/src/helpers.rs`) shows an item only with the module right around it. A method, constant or type of a trait has the trait around it, so asking for the links of the trait drops them without a word. Asked from the other side, the link is there. An impl is not named at all. *Seen by the test for 3b, which leaves these out by name. Not changed there, since 3b gives the same answers as before.*

**F132. `Database::get_crate_name_id` ignores the name it is given** and returns the first crate, also one that was removed (it reads without `@ 'NOW'`). *Read only; nothing calls it, so it can go.*

**F133. Every parse thread keeps a copy of all files it has read.** `proc_macro2` stores the text and the line starts of each parsed file in a map of the thread, for its spans. The threads of `PARSE_THREADS` (`parser/visitor/mod.rs`) live as long as the program, and nothing calls `invalidate_current_thread_spans()`. So memory grows with each rescan. `ploke-io` did the same where it checks an edited file. **Fixed (task 4a):** both let go of the text after each file. Memory at rest of `tokio` after a rescan: -82%, together with 3b. *Found by the design for task 4.*

**F134. Outdated embeddings are found by changed files.** `write_update` (`ploke-db/src/store_crate.rs`) removes the embeddings of removed items and of all items in changed files. Right today. Once macros are expanded, a change of a macro in one file changes items in others, and those would keep their old embeddings without a word. *Fixed 2026-12-29: an item whose `tracking_hash` changed loses its embedding too, whatever its file. The rule about files stays, since how changes are found is parked. Test: `an_item_that_changed_in_an_unchanged_file_loses_its_embedding`.*

**F135. Which names are dependencies is not complete.** `DependencySpec` drops `package = ".."`, so nothing knows which package a renamed dependency is. A library can also have another name than its package (`md-5` is `md5` in the text). The effect today is only the reason given for a name without a link. *Checked by reading. Fixed 2026-12-29 for macros (step 9 of task 4): a renamed dependency leads to its package. The name of a library that differs from its package is read from its manifest there. An earlier version of this entry said that dependencies of `[target.'cfg(..)']` are left out too; that was wrong, discovery adds them.*

**F136. An attribute macro is recorded only on `extern` blocks.** `#[tokio::main]` or `#[async_trait]` on a function, impl or trait can change or add items, and nothing says so. *Checked by reading the design's reference, `code_visitor.rs:953`. Step 11 of task 4.*

**F137. A thread that waits can drop the text of the file it is parsing.** `open_file` hashes a file while its syntax tree is alive. With `parallel-hash` (on in the app, off in the suites of `syn_parser`) a large file is hashed by several threads, and a waiting one can parse another file in between. Since task 4a each parse dropped all texts of its thread at the end, so the positions of the first file were lost and ploke stopped. *My fault of 2026-12-29, fixed the same day: `with_texts` drops them only at the end of the outermost read. Test: `a_text_stays_while_another_one_is_read_in_between`.*

**F126. Types: what the review for task 3 found.** Letters as in [design-type-ids.md](design-type-ids.md), section 1. *Each has a test. Most pairs in `different_types_have_different_ids` had one ID before; those for D and E are told apart by the path and were so before, so E has a test of its own, `arguments_of_a_trait_are_not_those_of_its_item`.*

| | Before | Now |
|---|---|---|
| A | `fn(u8, u16)` and `fn(u8) -> u16` had one ID, so the second in a function was stored as the first. So had `A<3>` and `A<4>`, `A<'a>` and `A<'b>`, `dyn B` and `dyn ?B`, `fn(u8)` and `fn(u8, ...)` | Each has its own |
| B | `Item: X` and `Item = impl X` had one ID; the name `Item` was stored nowhere | Own IDs, and the name is in `type_argument` |
| C | `?`, `for<'a>`, `+ 'a`, `use<..>` and `...` dropped without a word; so was a bound that `syn` does not know (`~const`) | Stored; an unknown bound is an error that names it |
| D | `T: ::shapes::Lit` never linked in edition 2015, or through `extern crate self as` | Links, as `impl ::shapes::Lit for X` did |
| E | In `<S as Tr<A>>::X`, `A` was an argument of `X` too | Of the trait only |
| F | Each new type searched all types of the file, and each `where` predicate all of the crate | A map |
| G | `N` in `A<N>` was "not found" | Its cause is "const parameter". Not linked: `syn` reads it as a type |
| H | `where T: 'a` was left out, which moved the numbers of the predicates after it | Kept; `lifetime_bound` has the lifetimes of items |
| - | `impl !Send for X` counted as an impl of `Send` | `impl.is_negative`; the search for impls of a trait leaves it out |

Not covered: `A<{1 + 2}>` and `A<3>` stay two types, since nothing is computed; the arguments of a binding (`Item<'a> = T`) are text.

**F138. One module with a file for tests and another for the rest fails the package.** `#[cfg(test)] #[path = "a.rs"] mod imp; #[cfg(not(test))] #[path = "b.rs"] mod imp;` is valid, but stops with "Duplicate definition path 'crate::imp'". The two `mod` lines have different IDs, and the tree of modules allows one definition per path. *Found by the reviewer of macro steps 7 and 8, repeated by me. None of the 1,237 packages has it. Files that only some builds have belong to the parked question of build targets.*

**F139. `/save db`, `/load crates` and all `/workspace` commands do nothing, and `/load workspace` loses the code.** `exec.rs` sends `StateCommand::Workspace(..)`, but the dispatcher (`app_state/dispatcher.rs`) has no arm for it and ends with `_ => {}`; `handle_workspace_cmd` has no caller. Since `22df286bd` (2026-04-05). `load_db` clears every table and then imports the tables that are left. *Found and repaired on `wren/run` (`ed810841b`, with tests). Checked here by reading only. Not fixed on this branch: the owner decides first which branch goes on.*

*Fixed 2026-12-29 on `wren/merged`* (from `ed810841b`), with tests in `tests/integration/load_workspace.rs`, also for items made by macros. The saved database is opened and checked as one of its own (`Database::open_backup`), and its tables take the place of the open ones in one transaction.

**F140. The app never shows related types.** It looks for the tables of types once, at the start, when nothing is indexed. *Found on `wren/run`, not checked here.*

**F141. Odd files and targets that ploke read wrongly or lost without a word.** *Fixed 2026-12-30* (lane `onefile`), each case compared with rustc or Cargo in `odd_files.rs`:
- `mod name;` in an included file was a gap for the whole file. It is followed now, and starts at the folder of that file. A byte order mark or `#!` line in one is skipped.
- A target whose file is missing was dropped without a word. For a library or program that is an error now, as in Cargo, with the name of the file; a test, example or benchmark is left out, and the user is told.
- A rescan did not notice a change in a file that only the parse finds: outside `src` and the like, or behind a link on disk. (For included files lane `seams` has built it, with the table `included_file`.)
- An error in a file of edition 2015 named line 1 or none.

Left: `strum_macros` 0.26.4 has two functions with one name under `#[rustversion::before(..)]` and `#[rustversion::since(..)]`. They share an ID, so the package is refused. The same in tests of `anyhow`, `bitflags` and `num_enum` costs that test only. A file that a `mod` line names outside `src` and that is made only later is noticed when something else changes.

**F142. A file of edition 2015 that needs `syn` 2 is read by the rules of later editions.** `syn` 1 reads edition 2015. A file that it cannot read, for instance because of `impl Send + use<'a>`, goes to `syn` 2 if that can read all of it. Then `async fn`, `async move { }` and `if let .. && ..` in the same file are accepted, and rustc refuses them. They are accepted without `use<..>` too, as in nomon's version. The other way round, a valid file with `use<'a>` and `fn g(u8);` in a trait, or `mod async`, is refused, since neither parser reads both. *42 sources compared with rustc, see [merge-seams.md](merge-seams.md). Not changed: `use<..>` in 2015 is valid.*

**F143. `c"x"` in a file of edition 2015 made `syn` 1 panic.** In both versions. Indexing ended without a word; a scan caught the panic and told the user, but without the file. *Fixed (`ca0ce24f9`): an error with file and line, or a gap in what a macro makes. Tests: `a_c_string_is_an_error_in_edition_2015`, `a_file_that_a_parser_cannot_take_is_told`. Still open, by reading: edition 2018 accepts `c"x"`, which rustc refuses, and inside a macro call of 2015 or 2018 rustc reads two tokens where ploke reads one.*

**F144. Indexing has no answer to a panic of the parser.** A scan catches one (`scan_for_change_target` in `app_state/database.rs`), but `index_workspace` does not: its task ends, and no message comes. Also when a panic is caught, the hook in `try_main` has already put the terminal back, so the screen is broken until the next start. *Seen with F143; the hook by reading. No known source leads to it now.*

**F145. Four checks that could be looser: the owner decides.** Each is one commit on `wren/m-onefile-owner` and can be taken or left alone. The numbers are of 1,079 downloaded packages. Published packages are complete, so (b) to (d) are about code that is being worked on.
- **(a) A `.rs` file in `src` that no `mod` line leads to, and that does not parse.** Now the whole package is refused, although rustc never reads the file. It would be indexed without the file, and the user would be told its name and the reason. No longer an error: a broken file that somebody forgot to declare, or one that only a test uses. *Concerns 1: `erased-serde` 0.4.6, a list of values for `include!`.*
- **(b) `#[path = "x.rs"] mod x;` in `src` without that file.** Now the package is refused, while any other `mod x;` without a file is a listed gap. It would be such a gap too, and all of them would name the missing files. No longer an error: a wrong path in the library or a program, which rustc refuses (E0583); a test with one would no longer be left out as a whole. *Concerns none.*
- **(c) A member of a workspace that does not parse.** Now no member is indexed. The others would be, and the user would be told which one failed and where; what was stored of that one before stays, and is old. No longer an error for the whole: search and links between members would work on a workspace that is not complete. *Concerns none: the packages are single ones, and all members of `axum` and of ploke itself parse.*
- **(d) A source file whose name is not UTF-8.** Now the package cannot be stored. It would be, with the name written in a readable form, and the package would be read again at each scan. No longer an error: nothing says that the file is there, but no `mod` line can name it. *Concerns none.*
