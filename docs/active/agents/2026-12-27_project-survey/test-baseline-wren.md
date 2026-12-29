# Test baseline (Wren)

Run on 2026-12-29 at `688a29c4b`, on a `vwt` build machine (4 cores, 7.8 GB), a copy of
`vwt-build` with a warm cache. No model keys. No code was changed.

The six commands: **1,426 passed, 27 failed, 69 ignored**, doc tests included. The unit
tests of `xtask` did not finish and are not in these totals; see below. No test hung.

The snapshots were present on the build machine (not on the machine that holds the
worktree): five in `tests/backup_dbs/local/` and the five `corpus_*_type_graph` files in
`~/.config/ploke/db_snapshot_fixtures/`. The `corpus_*_openrouter_embeddings` files, which
need a key, were not.

## Commands

One at a time, in this order:

```bash
cargo test --locked -p syn_parser --features syn_parser/typed_type_graph --no-fail-fast
cargo test --locked -p ploke-transform --features ploke-transform/typed_type_graph --no-fail-fast
cargo test --locked -p ploke-db --features ploke-db/typed_type_graph --no-fail-fast
cargo test --locked -p ploke-tui --no-fail-fast
cargo test --locked -p ploke-rag --no-fail-fast
cargo test --locked -p xtask --features xtask/typed_type_graph --no-fail-fast
```

Two extra runs, to fill gaps that the six leave:

```bash
cargo test --locked -p xtask --features xtask/typed_type_graph --no-fail-fast --lib --bins -- \
  --skip test_cli_default_format --skip test_cli_json_format
cargo test --locked -p ploke-rag --features ploke-rag/typed_type_graph --no-fail-fast
```

`ploke-eval` was not run. Free disk on the build machine: 7.3 GB before, 6.5 GB after the
six commands, 6.0 GB after the extra runs.

## Results

Seconds are what libtest reports.

| Crate | Test binary | Passed | Failed | Ignored | Seconds |
|---|---|---:|---:|---:|---:|
| syn_parser | lib | 75 | 1 | 0 | 0.08 |
| | `tests/mod.rs` | 509 | 19 | 12 | 2.96 |
| | `tests/ripgrep_ignore_method_lookup.rs` | 1 | 0 | 0 | 0.00 |
| | `tests/robustness.rs` | 1 | 0 | 0 | 0.00 |
| | doc tests | 16 | 0 | 10 | 0.00 |
| | **total** | **602** | **20** | **22** | |
| ploke-transform | lib | 39 | 0 | 0 | 4.30 |
| | doc tests | 0 | 0 | 0 | 0.00 |
| | **total** | **39** | **0** | **0** | |
| ploke-db | lib | 109 | 0 | 3 | 41.48 |
| | `tests/callsite_logging_tests.rs` | 1 | 0 | 0 | 0.00 |
| | `tests/debug_obsv.rs` | 1 | 0 | 0 | 0.02 |
| | `tests/mod.rs` | 103 | 2 | 12 | 9.55 |
| | `tests/observability_tests.rs` | 2 | 0 | 2 | 0.07 |
| | doc tests | 8 | 0 | 4 | 0.02 |
| | **total** | **224** | **2** | **21** | |
| ploke-tui | lib | 313 | 3 | 9 | 87.52 |
| | `src/main.rs` | 0 | 0 | 0 | 0.00 |
| | `tests/integration.rs` | 145 | 0 | 3 | 16.72 |
| | doc tests | 9 | 0 | 10 | 0.00 |
| | **total** | **467** | **3** | **22** | |
| ploke-rag | lib | 42 | 1 | 0 | 10.84 |
| | `tests/integration_tests.rs` | 0 | 0 | 0 | 0.00 |
| | doc tests | 1 | 0 | 0 | 0.00 |
| | **total** | **43** | **1** | **0** | |
| xtask | lib | did not finish | | | |
| | `src/main.rs` | did not finish | | | |
| | `tests/cli_invariant_tests.rs` | 7 | 0 | 0 | 0.00 |
| | `tests/command_acceptance_db.rs` | 3 | 0 | 0 | 0.17 |
| | `tests/command_acceptance_parse.rs` | 2 | 0 | 0 | 0.01 |
| | `tests/context_tests.rs` | 17 | 0 | 0 | 0.02 |
| | `tests/parse_debug_commands.rs` | 19 | 1 | 0 | 1.06 |
| | doc tests | 3 | 0 | 4 | 0.00 |
| | **total** | **51** | **1** | **4** | |

Extra runs:

| Crate | Test binary | Passed | Failed | Filtered out | Seconds |
|---|---|---:|---:|---:|---:|
| xtask, help tests skipped | lib | 64 | 1 | 2 | 0.05 |
| | `src/main.rs` | 66 | 1 | 2 | 0.05 |
| ploke-rag, typed feature on | lib | 43 | 9 | 0 | 11.01 |
| | doc tests | 1 | 0 | 0 | 0.00 |

**The `xtask` unit tests.** `cli::tests::test_cli_default_format` and `test_cli_json_format`
ask the argument parser for help, which ends the test process with code 0. Cargo counts
both binaries as passed, with no result line (F19 in `findings.md`).

**`ploke-rag` without its typed feature.** The feature is off by default, so command 5 does
not compile 9 tests. Eight more tests fail with it on, one more passes.

## Failed tests

### Hard-coded path: 14, all `syn_parser`, `tests/mod.rs`

`github_clones.rs:17` writes logs to `/home/brasides/code/ploke/logs`: permission denied.
These also need the serde checkout, so correcting the path alone would not make them pass.

- `full::github_clones::build_module_tree_serde_github_clone`
- `full::github_clones::count_modules_in_pruned_ids`
- `full::github_clones::analyze_pruned_module_vs_item_ids_serde`
- `full::github_clones::diagnose_phantom_prune_ids_serde_github_clone`
- `full::github_clones::diagnose_all_serde_workspace_members`
- `full::github_clones::diagnose_prune_count_mismatch_serde`
- `full::github_clones::diagnose_prune_counts_serde_github_clone`
- `full::github_clones::diagnose_serde_crate_root_module`
- `full::github_clones::identify_impls_and_traits_with_orphan_methods`
- `full::github_clones::diagnose_prune_counts_all_serde_members`
- `full::github_clones::identify_the_13_missing_items`
- `full::github_clones::inspect_method_ids_in_pruned_item_ids_serde`
- `full::github_clones::inspect_unmatched_non_method_ids_serde`
- `full::github_clones::merge_serde_github_clone`

### Missing data: 8

No serde or axum checkout under `tests/fixture_github_clones/corpus/`:

- `syn_parser` lib: `tests::parse_workspace_config_handles_non_standard_root_without_duplicate_crate_roots` (serde)
- `syn_parser` `tests/mod.rs`:
  - `full::github_clones::discovery_finds_non_standard_crate_root` (serde)
  - `full::github_clones::discovery_serde_github_clone` (serde)
  - `full::github_clones::parse_serde_github_clone` (serde)
  - `full::github_clones::phase2_serde_github_clone` (serde)
  - `full::github_clones::parse_workspace_axum_github_clone` (axum)
- `xtask` `tests/parse_debug_commands.rs`: `parse_debug_workspace_members_classify_reports_tests_only` (serde)

A memchr checkout exists in the shared source cache, but the test looks under `tests/fixture_github_clones/`:

- `ploke-db` `tests/mod.rs`: `unit::type_graph_queries::corpus_contracts::ordinary_reachability::memchr_iter_return_reaches_iterator_struct`

### Needs a key: 2, `ploke-tui` lib

Both stop because `GOOGLE_PROJECT_ID` is not set, before there is an address to call:

- `app::commands::unit_tests::live_google_harness_router_command_runs_list_dir_through_llm_manager`
- `llm::manager::session::tests::live_google_chat_session_executes_list_dir_tool_call_success_or_quota`

`live_api_tests` is a default feature of `ploke-tui`. On a machine with keys, command 4 calls
live models.

### Real failure: 2

- `ploke-rag` lib: `core::unit_tests::tests::test_search_unions`. The union is not among the
  first 10 results. Known as F92; left failing until the owner decides.
- `ploke-db` `tests/mod.rs`:
  `unit::type_graph_queries::corpus_contracts::method_roots::semver_backup_version_req_matches_method_param_reaches_version`.
  The query expects one `VersionReq::matches` and finds more. `BACKUP_DB_FIXTURES.md` gives the
  cause: ploke does not apply `#![cfg(test_node_semver)]` at the top of a file. Not checked again here.

### Outdated test: 1

- `ploke-tui` lib: `tools::request_code_context::gat_tests::request_code_context_degrades_on_non_typed_db`.
  It expects a snapshot without type-graph tables; ingestion now always writes them (F26).

### Only in the extra runs

- `xtask` lib and `src/main.rs`: `commands::pipeline::tests::pipeline_check_accepts_default_registry`.
  Real failure: lines 8 to 10 of the pipeline registry name `tui_adapter.rs` and `backend.rs`
  in `ploke-eval`, which are now directories (F19).
- `ploke-rag` lib, typed. Missing `corpus_*_openrouter_embeddings` snapshots, which need a key to make (7),
  all under `core::unit_tests::tests::`:
  - `axum_boxed_into_route_sparse_context_emits_nested_trait_type_context`
  - `axum_map_bm25_precise_query_retrieves_map_struct`
  - `axum_map_layer_field_seeded_expands_layer_fn_type_context`
  - `axum_struct_seed_materializes_nested_trait_object_target`
  - `chrono_single_day_bm25_precise_query_retrieves_method_owner`
  - `chrono_single_day_owner_seeded_expands_weekday_type_context`
  - `corpus_type_shape_matrix_expands_db_and_rag_type_context`
- `ploke-rag` lib, typed: `core::unit_tests::tests::type_context_disabled_safely_when_relations_absent`.
  Outdated test (F26). `test_search_unions` fails here too.

## Stability

No failure looked timing-related. Three were run again alone and failed the same way:
`test_search_unions`, `request_code_context_degrades_on_non_typed_db` and the semver test.
The others have a plain cause in their message and were not repeated.

## Compared with `test-baseline.md`

That baseline is from 2026-12-27 at `b4bad0a45`. It built the whole workspace, which turns
on more features, and its ignored counts match only without doc tests, so doc tests are
left out here. Its second run is used where it has one.

| Crate | Then: passed / failed / ignored | Now: passed / failed / ignored |
|---|---:|---:|
| syn_parser | 497 / 20 / 12 | 586 / 20 / 12 |
| ploke-transform | 33 / 0 / 0 | 39 / 0 / 0 |
| ploke-db | 171 / 35 / 17 | 216 / 2 / 17 |
| ploke-tui | 429 / 3 / 12 | 458 / 3 / 12 |
| ploke-rag, typed feature on | 44 / 8 / 0 | 43 / 9 / 0 |
| xtask, integration only | 48 / 1 / 0 | 48 / 1 / 0 |

- `ploke-db`: the `corpus_*_type_graph` snapshots now exist.
- `ploke-rag`: one more failure. `findings.md` says `test_search_unions` began to fail when
  its limit was put back to 10 (F92). The old file does not name its failed tests, so this
  is the likely difference, not a checked one.
