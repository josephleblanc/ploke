# Design history: what was decided, tried and dropped

**2026-12-27.** An index of design reasoning, so that old documents can be deleted without losing the reasons.
Read the section for your topic before proposing a design. It points at sources; it does not replace them.

**Reading a source.** Each source is a path, or `commit:path`. A plain path exists at `f42443079`; if it has since
been deleted, `git show f42443079:<path>` still prints it. For `commit:path`, run `git show <commit>:<path>`.
To find a deleted file by name: `git log --all --diff-filter=D --name-only -- '*name*'`.

**Outcomes** are kept, replaced, abandoned, never built or unclear. "Checked" means the code at `f42443079` was
searched for it. Without that mark, the outcome is what the document says. Dates are when the document or change appeared.

**Branch-only sources.** Commits marked † are not on this branch. If their remote branches are deleted and pruned, git can
drop them. Tag them first. They are listed at the end.

## 1. Item and type IDs

| Decision or attempt | When | Outcome | Why | Source |
|---|---|---|---|---|
| Counter IDs (`usize`) to UUIDv5 made from item facts | 2025-04 | Kept, checked | Counters change between runs, collide in parallel parsing and cannot be merged | `docs/design/adrs/proposed/ADR-001-uuid-for-ids.md` |
| Content hash plus time stamp (`ContentHash`, `TypeStamp`) as identity | 2025-03 | Abandoned; `TypeStamp` is gone, checked | Dropped in favour of a parallel design with channels at the edges; reviewers also feared version bloat | `docs/archive/design_decisions/abandoned_designs/22-03-2025_strategy.md`, `docs/archive/design_decisions/reasoning/ARCH_REVIEW_TRIAGE.md` |
| Source position (span) in the ID | 2025-04 | Replaced by name, kind and parent scope | Any edit above an item would change its ID | `docs/archive/plans/uuid_refactor/thoughts/possible_future_refactoring.md` |
| `Self` and generic `T` sharing one type ID | 2025-04 | Fixed: the parent scope is hashed in | Same text in two impls gave one ID; using spans was rejected because every use would differ | `docs/archive/plans/uuid_refactor/90_type_id_self_conflation_phase2.md`, `docs/archive/plans/uuid_refactor/thoughts/next_steps.md` |
| `LogicalTypeId`, one ID for a type across versions | 2025-04 | Never used: defined only, checked | Not recorded | `docs/design/adrs/proposed/ADR-001-uuid-for-ids.md` |
| One `SemanticId` for nodes and types | 2025-04 | Abandoned | Refactor cost; later work went the other way and separated ID kinds | `docs/design/adrs/proposed/ADR-007_unify_nodeid_typeid.md` |
| Create IDs and relations in one step | 2025-04 | Deferred | A larger change than the bug at hand needed | `docs/design/adrs/proposed/ADR-008_Coupled_ID_Relation_Creation.md` |
| A typed ID per item kind, in a private module | 2025-05 | Kept, checked | `pub(crate)` still let code bypass the types | `docs/design/adrs/accepted/ADR-013-typed-node-ids.md`, `docs/design/adrs/accepted/ADR-014-strict-private-typed-ids.md`, `69c915384:ID_REFACTOR_TRACKING.md` |
| State in the ID type (`ModuleNodeId<State>`) | 2025-05 | Abandoned | Too complex; state on the whole graph was preferred | `docs/archive/plans/uuid_refactor/thoughts/cohesive_graph_structure.md` |
| State on the graph type (unvalidated, validated) | 2025-04 | Accepted, never built, checked | Not recorded | `docs/design/adrs/accepted/ADR-012-state-bearing-types.md` |
| `CanonId` made from the resolved path | 2025-04, revisited 2025-12 | Exists, but only its own tests use it, checked | `TypeId` was to stay structural, with a mapping beside it; typed type relations came later | `docs/active/plans/canonical-type-impl-ids.md` |
| Crate namespace from workspace, version and source (v2) | 2026-02 | Never built, checked: a crate's namespace is its name only, and workspace IDs hash the absolute path | The code comment gives the reason for name only: IDs stay stable across version changes. The v2 plan warns that this lets two versions collide | `docs/archive/plans/workspace_namespace_uuid_v2_plan.md`, `docs/archive/plans/workspace_namespace_uuid_v2_rationale.md` |
| Type IDs in the namespace of the defining dependency | 2025-04 | Never built: dependencies are not linked | Needs exact versions from `Cargo.lock` | `docs/archive/plans/uuid_refactor/thoughts/typeid_consistency.md` |
| Duplicate impl blocks get the same ID | 2025-11 | Known limitation | Options were a salt, byte offsets, or an impl group (preferred) | `docs/design/known_limitations/KL-001-impl-dup-rel.md` |

## 2. Module tree and import linking

| Decision or attempt | When | Outcome | Why | Source |
|---|---|---|---|---|
| Discover, parse files in parallel, then link | 2025-04 | Kept, checked | Files can be parsed without shared state | `docs/archive/plans/uuid_refactor/00_overview_batch_processing_model.md`, `docs/design/adrs/accepted/ADR-002-uuid-phase1-discovery.md` |
| Visitor writes to Cozo directly, no `CodeGraph` | 2025-03 | Abandoned, checked: `CodeGraph` remains | Drop not recorded; linking needs all files in memory first, which this design has no place for | `docs/archive/design/syn_cozo_refactor.md`, `37d6e9208:ai_workflow/deepseek_tasks/remove_code_graph_intermediary.md` |
| Resolve names in the parser, not in the database | 2025-04 | Kept, checked | CozoScript is a poor fit for Rust name resolution | `docs/design/adrs/proposed/ADR-004-Parser-Scope-Resolution.md` |
| One `PendingRelation` enum for all unresolved links | 2025-04 | Replaced, checked: `PendingImport` and `PendingExport` | A later note preferred to defer all links but containment | `docs/design/adrs/accepted/ADR-006-deffered-relation-linking.md`, `docs/archive/plans/uuid_refactor/thoughts/considering_phase3_relations.md` |
| Put off linking to dependencies | 2025-04 | Kept | It would have complicated and delayed linking within one crate | `docs/design/adrs/accepted/ADR-003-Defer-Dependency-Resolution.md` |
| Module path taken from the file location, corrected for `#[path]` later | 2025-04 | Kept, checked | Simple in parallel parsing; it is also the cause of KL-004 | `docs/design/adrs/accepted/ADR-005-derive-logical-module-paths.md`, `docs/archive/plans/uuid_refactor/03b_canonical_path.md`, `docs/design/known_limitations/KL-004-nested-main-rs-logical-path.md` |
| `lib.rs` as the default root when both exist | 2025-04 | Reversed 2026-03 in `49257c860`, checked: `main.rs` ranks first | Not recorded | `docs/archive/plans/uuid_refactor/01b_phase1_known_limitations.md` |
| "Inline module wins" when a file defines the same module | 2026-03 | Rejected; collisions are staged, checked | A file dropped early may turn out to belong elsewhere through `#[path]` | `docs/design/adrs/accepted/ADR-025-module-tree-staged-file-duplicate-definitions.md` |
| Parse only files reachable by `mod` | 2026-03 | Recommended there, not adopted | It is how rustc finds files. ADR-025 calls staging a step towards it; no reason for stopping is recorded | `docs/archive/agents/2026-03/2026-03-30_syn_parser_repro_rca/reports/2026-03-30_cfg_gates_report.md` |
| Parameter relations between function and type | 2025-04 | Removed 2025-04, checked: the type ID sits in the parameter | Two parameters of one type gave duplicate relations | `docs/design/adrs/proposed/ADR-011-FunctionParameter-Relation-Handling.md` |
| Fail on files that cannot be parsed | 2026-03 | Kept | A partial graph looks complete | `docs/design/known_limitations/KL-006-partial-parse-non-compilable-files.md` |

## 3. Re-exports, visibility and public paths

| Decision or attempt | When | Outcome | Why | Source |
|---|---|---|---|---|
| Visibility answer with three cases: direct, needs `use`, out of scope | 2025-03 | Enum left behind, nothing uses it, checked | Not recorded | `docs/active/ADRs/001-visibility-resolution.md`, `docs/archive/plans/visibility_resolution/post_phase2.md` |
| `ModulePath` type with a `VisibilityContext` | 2025-03 | Never built, checked | Not recorded; it was meant to replace bare lists of strings | `docs/archive/plans/visibility_resolution/do_now_module_path_repr.md`, `a7e149007:docs/plans/visibility_resolution/module_path_repr.md` |
| Shortest public path by searching the tree | 2025-04 | Half built: behind the `public_path` feature, which the survey found does not build | The notes judged a full search costly, and proposed walking back from the item | `docs/archive/plans/uuid_refactor/03b_canonical_path.md` |

## 4. `cfg` and compilation units

| Decision or attempt | When | Outcome | Why | Source |
|---|---|---|---|---|
| Leave `cfg` out of IDs | 2025-04 | Replaced within days | Items that differ only by `cfg` would become one | `docs/design/adrs/proposed/ADR-009-Defer-Item-Level-Cfg-Handling.md` |
| Hash sorted raw `cfg` text into the ID | 2025-04 | Kept, checked | Smallest fix; `all(A,B)` and `all(B,A)` still differ | `crates/ingest/syn_parser/docs/plans/cfg_processing/ADR-002-Minimal-CFG-Hashing.md` |
| Store each condition as a graph node, evaluate in Rust after the query | 2025-04 | Accepted as a plan, never built, checked | Keeps every branch without putting boolean logic in Cozo | `crates/ingest/syn_parser/docs/plans/cfg_processing/ADR-001-CFG-Processing.md`, `docs/archive/plans/uuid_refactor/thoughts/cfg_processing.md` |
| Expand conditions into flat rows in Cozo | 2025-04 | Rejected | Row count explodes and queries get complex | `docs/archive/plans/uuid_refactor/thoughts/cfg_processing.md` |
| Evaluate while parsing and drop inactive items (`3ebb4859b`) | 2025-07 | Kept, on by default, checked | Duplicate items from exclusive branches broke the module tree | `8de158821:docs/design/known_limitations/P3-00-cfg-duplication.md`, `docs/archive/plans/uuid_refactor/03a_phase3_known_limitations.md` |
| Always keep `cfg(test)` items | 2025-07 | Kept, checked | Tests are useful context | `docs/design/adrs/accepted/ADR-021-always-cfg-test.md` |
| One union graph with a mask for each compilation unit (`746c2dab7`) | 2026-03 | Built but off, checked: needs `PLOKE_COMPILATION_UNION=1` | Parsing has already dropped inactive items, so the union is not complete | `docs/archive/agents/2026-03/2026-03-27_ingestion-pipeline-variant-catalog.md` |
| Apply `cfg_attr` | 2026-03 | Never built, checked: item filtering reads plain `cfg` only | Affects derives and `#[path]`, so it needs one "effective attributes" pass | `docs/active/reports/2026-03-26_cfg_attr-blast-radius.md` |

The current analysis is [compilation-model.md](compilation-model.md).

## 5. Macros

| Decision or attempt | When | Outcome | Why | Source |
|---|---|---|---|---|
| Own `macro_rules!` expander, modelled on rust-analyzer's `mbe` | 2026-03 | Started: `ploke-mbe` reads definitions and no crate uses it, checked. On the call graph branch (`9f09e8d32` †) `syn_parser` does use it | Serde defines modules and imports inside macros | `docs/active/todo/2026-03-24_macro_parsing.md` |
| Port the matcher and transcriber, not the rust-analyzer stack | 2026-03 | Design advice | Its token trees, spans and hygiene pull in too much | `docs/archive/agents/2026-03/2026-03-27_macro-mbe-adaptation-notes.md` |
| Expand inside the visitor | 2026-03 | Rejected in the notes | Macros and imports depend on each other, so expansion must loop at crate level | `docs/archive/agents/2026-03/2026-03-27_macro-mbe-adaptation-notes.md` |
| Placeholder nodes for unparsable proc-macro input | 2026-03 | Rejected | Fail instead of storing something that looks real | `docs/design/known_limitations/KL-002-proc-macro-pre-expansion-syntax.md` |
| Modules declared inside a macro call | 2026-05 | Known limitation | Needs expansion first | `docs/design/known_limitations/KL-007-macro-wrapped-module-declarations.md` |

## 6. Type and trait resolution

| Decision or attempt | When | Outcome | Why | Source |
|---|---|---|---|---|
| Rewrite each type ID from "synthetic" to "resolved" | 2025-04 to 2026-05 | Replaced by separate typed relations, checked | Rewriting would collapse compound types such as `Vec<T>` | `docs/active/agents/2026-05-10_tt-expr-core_type-resolution-handoff/2026-05-10_current-type-resolution-state.md` |
| Second resolver (`type_resolution_v2`) | 2026-05 | Kept; the only path since `2bda59c9b`, 2026-06 | Faster in small benchmarks, but reached the import depth limit on `syn` and `proc-macro2` | `docs/active/agents/2026-05-05_tt-expr-core_type-resolution-perf/2026-05-05_type-resolution-v1-v2-perf.md` |
| Tighter endpoint rules for type edges | 2026-05 | Open | `slot_index` has several meanings, and the database loses the kinds of the endpoints | `docs/active/agents/2026-05-10_tt-expr-core_type-resolution-handoff/type-graph-tightening-review/synthesis.md`, `docs/design/known_limitations/KL-008-typed-type-graph-constraint-surfaces.md` |
| Record items defined inside function bodies | 2026-03 | Stopped | Same-named locals in sibling blocks got the same ID; giving blocks an identity was the other option | `docs/design/adrs/accepted/ADR-024-skip-executable-path-traversal.md` |

## 7. Call graph (not on this branch, checked)

| Decision or attempt | When | Outcome | Why | Source |
|---|---|---|---|---|
| Call sites as `NodeId`s | 2026-06 | Replaced by a separate `CallId` | A call is an occurrence, not a definition | `6114c8bd1:docs/active/agents/2026-06-22_call-graph-id-domain-correction.md` † |
| Store calls by name and match text later | 2026-06 | Rejected | No string edges from the parser; an unresolved call gets a status row, never a guessed edge | `6114c8bd1:.hermes/plans/2026-06-15_225532-ploke-call-graph-typed-plan.md` † |
| Dynamic calls | 2026-06 | Recorded as unsupported | The target is not known statically | `6114c8bd1:docs/active/agents/call-graph/2026-06-22_dynamic-call-extraction-plan.md` † |
| Follow local bindings to find a method's receiver type | 2026-07 | Planned | Method calls need the type of the variable | `6114c8bd1:docs/active/agents/call-graph/2026-07-14_binding-tracking-proof-carrier-plan.md` † |
| Clean version for review | 2026-08 | Open on its branch | Coverage is listed by call shape | `9f09e8d32:docs/testing/CALL_GRAPH_COVERAGE.md` † |

Start with `6114c8bd1:docs/active/agents/call-graph/README.md` †, which gives a reading order.

## 8. Database schema and Cozo

| Decision or attempt | When | Outcome | Why | Source |
|---|---|---|---|---|
| Schema built by a trait on each parser node | 2025-04 | Not adopted, checked: `define_schema!` is used | Not recorded | `docs/archive/design/ploke-db/trait_based_schema_plan.md`, `docs/archive/design/ploke-db/schema-architecture.md` |
| Update only changed files; keep other embeddings | 2025-08 | Kept in outline, checked | Re-inserting everything would lose embeddings; validity flags on every row were the other option | `bce62f9f7:docs/design/partial_update/overview.md`, `docs/archive/plans/db_persistence/initial_overivew.md` |
| Crate as a field on each node, or as its own node | 2025-07 | Own node (`crate_context`), checked | A bare field cannot answer questions about the crate | `docs/archive/plans/embedding_pipeline/02_ctx_criticism.md` |
| Find an item by exact absolute path | 2025-08 | A looser lookup exists beside it, checked | Backups made in another folder never matched | `docs/archive/queries/canonical_resolution_notes.md`, `docs/archive/reports/db_canonical_resolution_investigation_20250831-213500Z.md` |
| Typed query builder | 2025, revived on paper 2026-04 | Unfinished, checked: `execute` is commented out | The 2026 note says a builder must model relations and time, not join strings | `docs/archive/agents/2026-04/2026-04-15_ploke-db-builder-revival-note.md` |
| Save and load one crate of a workspace | 2026-03 | Built, checked | Whole-database backup would silently replace the other crates | `docs/archive/agents/2026-03/2026-03-workspaces/2026-03-21_c6_subset_db_design_notes.md` |

## 9. Embeddings, search and context

| Decision or attempt | When | Outcome | Why | Source |
|---|---|---|---|---|
| Fixed 384-number vector column on each item | 2025-03 | Replaced 2025-11 by one relation for each embedding set, checked | Every other model has another size; reviewers warned of this in March | `docs/archive/misc/known_issues.md`, `crates/ploke-tui/docs/reports/remote_embedding_trait_system_design_report_2025-11-13.md` |
| Several embedding models, attempt 1 | 2025-11 | Abandoned | Changed schema, database and indexer together, with no migration plan | `a490ae905:agent_report.md` |
| Attempt 2: slices, feature flags, double writes, kill switch | 2025-11 | Abandoned | "So many half-implementations" that it served only as inspiration for a third try | `crates/ploke-tui/docs/plans/remote-embedding/attempt-002/execution_plan.md`, `cec92d826:multi_embedding_progress_report.md` † |
| Attempt 3: start from an earlier commit, database first | 2025-11 | Kept, checked | Migrating old databases was judged a bad idea (commit `57595ce9c`) | `docs/archive/reports/remote_embedding_openrouter_integration_plan_20251215-150400Z.md` |
| Cut long snippets in the indexer | 2026-01 | Moved to the OpenRouter backend, checked | Other callers still sent snippets that were too long | `docs/active/ADRs/006-openrouter-snippet-truncation-policy.md` |
| Restore the embedding set on load | 2025-12 | Built, checked, though the ADR still says proposed | Loads used the default model and seemed to find nothing | `docs/design/adrs/proposed/ADR-022-restore-active-embedding-set-on-backup-load.md` |
| BM25 kept in memory and rebuilt from the database | 2025-08 | Kept, checked: "load" requests a rebuild | Not recorded | `docs/archive/plans/bm25/overview.md`, `crates/ploke-rag/docs/IMPLEMENTATION_NOTES.md` |
| Search limited to a crate or workspace | 2026-03 | Built, checked | BM25 cut its list before any filter could apply | `docs/archive/agents/2026-03/2026-03-workspaces/2026-03-21_c5_retrieval_scope_design_notes.md` |
| Context plan, and sticky or leased messages | 2025-12 | Partly built, checked: no off/light/heavy mode | Keeping every tool result for the next ten requests filled the prompt | `docs/archive/plans/context_management/context-management.md`, `docs/archive/todos/2025-12-30_context-management-grounded-plan.md` |

## 10. Edits, file hashing and IO safety

| Decision or attempt | When | Outcome | Why | Source |
|---|---|---|---|---|
| One hash for both change detection and file safety | 2025-07 | Split into two; edits by item path use the byte hash since 2026-12-28 (F62), checked | A token hash ignores formatting, but formatting moves the byte positions | `docs/design/adrs/proposed/ADR-017-dual-hash-strategy.md`, `docs/design/adrs/proposed/ADR-018-file-level-hash-verification.md` |
| Store a blake3 hash of each file while parsing | 2025-07 | Not in the parser, checked: `FileHash` guards plain-text edits only | Not recorded | `docs/design/adrs/proposed/ADR-019-file-level-hash-tracking.md` |
| Model gives byte positions and hashes | 2025-08 | Replaced by file, item path and new code | Models handle positions badly | `docs/archive/design/rag_edit_tool_review.md`, `docs/archive/reports/code_edit_tool_schema_assessment_20250827-043300Z.md` |
| Byte-splice tool as the fallback for broken files | 2025-10 | Replaced by a patch tool (`ns_patch`, `a48259e95`), checked | Not recorded | `crates/ploke-tui/docs/active/plans/non_semantic_code_edit_fallback_plan.md` |
| Lock files against other processes | 2025-08 | Rejected | IO should check expected contents instead of assuming who else writes | `crates/ploke-io/docs/production_decisions_report.md` |
| Refuse links that leave the project | 2025-08 | Kept, checked | Lowers the risk of writing outside the project; it can be configured | `crates/ploke-io/docs/production_decisions_report.md` |
| Mark our own writes so the watcher ignores them | 2025-08 | Never built, checked | Needs a shared ID in `ploke-core` | `crates/ploke-io/docs/production_decisions_report.md` |
| Edit in a scratch copy, check it, then accept | 2025-08 | Not built in the TUI, checked | No reason recorded | `docs/archive/plans/ploke-rag/NEXT_PHASE_PLAN.md`, `crates/ploke-rag/docs/sota_v2.md` |

## 11. TUI state, tools and the LLM layer

| Decision or attempt | When | Outcome | Why | Source |
|---|---|---|---|---|
| Resolve paths against the current folder or focused crate | 2025-10 to 2026-03 | Replaced by loaded-workspace state, checked: only test helpers keep the name `crate_focus` | Edits landed in the wrong place when started elsewhere | `crates/ploke-tui/docs/active/plans/path_scoping_for_edits.md`, `docs/design/adrs/proposed/ADR-023-refactor-crate-focus.md` |
| Mark dependent crates stale after a re-index | 2025-12 | Built, checked | Otherwise old results look current | `docs/active/ADRs/005-crate-invalidation-state.md` |
| Retry without tools when a provider lacks them | 2025-08 | Judged a fault | It hid the routing error; support must be read per endpoint, not per model | `crates/ploke-tui/docs/archive/feature/agent-system/reports/tool-use-rca-001.md`, `crates/ploke-tui/docs/archive/feature/agent-system/reports/tools-routing-lessons.md` |
| Second LLM module (`llm2`) beside the first | 2025-09 | Merged; the name is gone, checked | Two copies of the same types drifted apart | `69f2cbfaf:crates/ploke-tui/crates/ploke-tui/docs/llm2-refactor-design-07-09-25.md` |
| Item kinds written by hand in tool descriptions | 2026-04 | Replaced by one type, checked | `method` was missing, so models asked for `function` and failed | `docs/archive/agents/2026-04/2026-04-07_tool-node-kind-vocabulary-design.md` |
| Tool errors worded for user, model or log | 2025-12 | Accepted | One raw error served nobody | `docs/active/ADRs/002-audience-aware-tool-errors.md` |
| Own parser for code fences | 2025-12 | Replaced by `pulldown-cmark`, checked | Model output broke it | `docs/active/ADRs/003-syntax-highlighting-tui.md` |
| Live rust-analyzer checks on suggested code | 2025-08 | Never built, checked | Not recorded | `docs/archive/plans/virtual_lint/overview.md` |
| MCP client for git and documentation | 2025-08 | Crate exists, nothing depends on it, checked | Chosen for speed of delivery over native or plugin code | `crates/ploke-ty-mcp/MCP_COMPARISON.md` |
| `flume` channels between Tokio and Rayon | 2025-03 | Leftover, checked: only an unused parser channel | Not recorded | `docs/archive/design/concurrency/flume_vs_crossbeam.md`, `PROPOSED_ARCH_V3.md` |

## 12. ploke-eval, the improvement loop and History

| Decision or attempt | When | Outcome | Why | Source |
|---|---|---|---|---|
| A database copy for every turn | 2026-04 | Rejected | Cozo can query past states of one file | `docs/archive/agents/2026-04/2026-04-09_run-manifest-design-note.md` |
| Parent program judges its descendants itself | 2026-04 | Replaced by building and starting the child | The parent does not contain the child's changes | `docs/workflow/evalnomicon/drafts/runtime/loop-v1-historical.md` |
| Scheduler file, branch list or Cozo as the record of authority | 2026-04 | Rejected: sealed History blocks hold it | Those can be rewritten; they are views | `docs/workflow/evalnomicon/drafts/history/crown-authority-background.md` |
| Treat patch origin, artifact contents and succession as one thing | 2026-05 | Separated | A sealed block paired one artifact's tree with another's file hashes | `docs/active/plans/self-improvement-loop/artifact-surface-authority-design.md` |
| Choose the best child of the latest generation | 2026-05 | Default is now all History, scored with a child-count penalty, checked | From HyperAgents: keep an archive and choose among all of it | `dbd75348f:docs/active/agents/prototype1-hyperagents-design-2026-05-06/12-hyperagents-selection-transfer-notes.md`, `docs/workflow/evalnomicon/drafts/selection/README.md` |
| Name a chosen candidate by its label | 2026-05 | Replaced by occurrence IDs, checked | One label can appear twice with different evidence | `fbcf1ce7f:docs/workflow/evalnomicon/drafts/selection/occurrence-selection-plan.md` |
| Ask one large prompt to find the target and the fix | 2026-06 | A planning step runs first, checked | Children chose noisy targets | `docs/active/agents/2026-06-08_01_prototype1-guided-edit-surface/adr-guided-edit-surface.md` |
| Accept a child once its edits apply, or relax the gate | 2026-06 | Rejected | The harness, not the model, must run the checks after the tool loop | `docs/archive/agents/PROTOTYPE1_ADMISSION_FIX_CHANGELOG.md` |
| Parent identity in History, not a file in the checkout | 2026-06 | Accepted, not finished, checked: the file is still used | Two sources of authority, and the file changes the artifact's hash | `docs/active/ADRs/007-prototype1-parent-identity-in-history.md` |
| Edit strategies built from typed stages | 2026-06 | Never built, checked | Deferred; begin with a few named strategies | `docs/active/ADRs/008-prototype1-edit-strategy-algebra.md` |
| Evaluation records in Cozo instead of files | 2026-06 | Mirror only | Calling the mode `database` implied more than it did, so new tables were paused | `docs/active/agents/2026-06-22_prototype1-eval-store-data-model/2026-06-25_cleanup-before-db-parity-decision.md` |

## 13. UI crates

| Decision or attempt | When | Outcome | Why | Source |
|---|---|---|---|---|
| First egui interface (`ploke-ui`) | 2025-05 | Removed 2025-06 in `4c159797a`; the terminal UI took over | Not recorded | `docs/archive/plans/tui/TUI_planning_overview.md` |
| Browser models exported by ploke-eval (`ploke-tree-browser`, `ploke-tree-egui`) | 2026-05 | Replaced by `ploke-egui`; both crates remain and nothing depends on them, checked | The UI should read the typed graph, not data shaped for a screen | `docs/active/agents/2026-05-09_egui-wasm-observability-plan.md`, `docs/active/agents/2026-05-11_ploke-egui-graph-import-boundary-handoff.md` |
| Order runs by time stamp or journal position | 2026-05 | Rejected as the main order | Sealed History is the only order with authority | `docs/active/agents/2026-05-11_ploke-egui-graph-import-boundary-handoff.md` |
| egui shell rewrite and browser version | 2026-05 | On its branch | See the plan | `f96fa7d25:.hermes/plans/2026-05-26_030139-ploke-egui-shell-refactor-spec.md` † |

## Tried and dropped: read before proposing

1. **Write to Cozo from the visitor and drop `CodeGraph`** (section 2).
2. **Put source positions in IDs** (1).
3. **Merge node and type IDs into one kind**, or reuse `NodeId` for calls (1, 7).
4. **Leave `cfg` out of IDs** (4).
5. **Expand `cfg` conditions into database rows** (4).
6. **Union of all `cfg` branches on top of the current parser.** Inactive items are already gone by then (4).
7. **Expand macros inside the visitor, or import rust-analyzer's macro stack** (5).
8. **Placeholder nodes for what cannot be parsed** (2, 5).
9. **Rewrite type IDs once resolved** (6).
10. **Visit function bodies without giving each block an identity** (6).
11. **Change schema, database and indexer in one step.** This sank embedding attempt 1 (9).
    The first UUID change failed the same way: `docs/archive/plans/uuid_refactor/02a_phase2_error_analysis.md`.
12. **Ask the model for byte positions or hashes** (10).
13. **Fall back silently**, such as retrying without tools or loading with the default model (9, 11).
14. **Treat a mutable file or table as the loop's authority** (12).
15. **Loosen the admission gate so that more children pass** (12).

## Do not delete yet

| File or folder | Why |
|---|---|
| `docs/archive/agents/2026-03/2026-03-27_macro-mbe-adaptation-notes.md` | The main design for macro expansion |
| `docs/archive/agents/2026-03/2026-03-27_ingestion-pipeline-variant-catalog.md` | Lists every ingestion path and how they conflict |
| `docs/archive/agents/2026-03/2026-03-30_syn_parser_repro_rca/` | Weighs several fixes for each parser failure |
| `docs/archive/plans/uuid_refactor/`, above all `thoughts/` | Holds the arguments behind IDs, `cfg` and linking |
| `crates/ingest/syn_parser/docs/plans/cfg_processing/` | The full plan for keeping every `cfg` branch |
| `docs/archive/plans/visibility_resolution/` | Cases that a new attempt at visibility will meet |
| `docs/archive/plans/workspace_namespace_uuid_v2_rationale.md` | Identity risks that still apply |
| `docs/archive/agents/2026-03/2026-03-workspaces/` | Reasons behind search scope and saving single crates |
| `docs/archive/plans/context_management/` | The parts not yet built, with a critical review |
| `docs/archive/agents/2026-04/2026-04-15_ploke-db-builder-revival-note.md` | Formal model for a query layer |
| `docs/archive/agents/2026-04/2026-04-18_ploke-eval-procedure-model.md`, `docs/archive/agents/2026-04/2026-04-18_ploke-eval-canonical-artifact-set.md` | Definitions behind the ploke-eval rewrite |
| `docs/archive/agents/2026-04/prototype1-architecture-gap-audit-2026-04-30/` | Separates what History proves from what it only claims |
| `docs/active/ADRs/`, `docs/design/` | Decision records. Several statuses are out of date: correct them, do not delete them |

**Branch-only (†). Tag before deleting any branch:** `6114c8bd1` (call graph design, detached-process proof),
`9f09e8d32` (call graph for review), `cec92d826` (embedding attempt 2), `f96fa7d25` (egui),
`72419a475` (`72419a475:docs/active/plans/visual-mode-multi-select.md`) and
`fbcf17789` (`fbcf17789:docs/active/how-to/animation-system-guide.md`).
