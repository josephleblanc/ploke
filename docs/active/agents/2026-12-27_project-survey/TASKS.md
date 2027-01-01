# Survey tasks

`[ ]` not started, `[~]` in progress, `[x]` done, `[!]` blocked or needs a decision.

## Phase 1: whole-project map

- [x] 1.1 Crate dependency map
- [x] 1.2 Test baseline for every crate: [test-baseline.md](test-baseline.md). Follow-up: rerun with snapshots
- [x] 1.3 Feature flags: `syn_parser` and `ploke-transform` tried on and off (F4 to F8, F16). Other crates: uses counted only
- [x] 1.4 Unused crates and code, by compiler check (F3, F14, F15)
- [x] 1.5 Status of each area: [status.md](status.md)
- [x] 1.6 Check in with the user. Agreed: fix F23, then continue; review after the phases

## Phase 2: ingestion pipeline and core data model

- [x] 2.1 `syn_parser`: stages from discovery to merged graph, and public API
- [x] 2.2 Core data model: node types, IDs, relations, and their invariants
- [x] 2.3 Module tree, imports and path resolution
- [x] 2.4 Trait resolution: what exists, what it gets wrong (known weak)
- [x] 2.5 Call resolution: what is on this branch and what is only in PR 74 (known weak)
- [x] 2.6 `ploke-transform` and the database schema, compared with the parser's model
- [x] 2.7 `ploke-db`, `ploke-embed` and `ploke-rag` as users of that schema
- [x] 2.8 Test inventory: old and new test styles, duplicates, gaps
- [x] 2.9 Dead code behind temporary flags that are now default
- [x] 2.12 Fix F23: edition-2015 crates (`a55248e4e`)
- [x] 2.13 Audit of code lost without an error (F27 to F35)
- [x] 2.10 Run the pipeline on real crates: parsing ([parser-corpus.md](parser-corpus.md)), resolution and storage (F36 to F44). Search on real crates not run
- [x] 2.11 Write the ingestion docs; list proposed fixes in order

## Phase 3: self-improvement loop

- [x] 3.1 Map the loop as the code runs it; check evalnomicon invariants
- [x] 3.2 `ploke-eval` database schema (known weak)
- [x] 3.3 Logs and records: every file written, who reads it, overlaps (known weak)
- [x] 3.4 UI crate performance: `ploke-egui`, `ploke-walk-ui` (known weak). Read only, not run
- [!] 3.5 Live loop run: needs a model key, deferred by the user

## Phase 4: documentation and priorities

- [~] 4.1 Publish the new doc set
- [!] 4.2 Remove stale docs in separate commits. Listed in [stale-docs.md](stale-docs.md), waiting for approval
- [~] 4.3 Ranked list: proposed in [priorities.md](priorities.md), needs the owner

## Log

- 2026-12-27: Branch created. GitNexus rules removed. `cargo check --workspace
  --all-targets --locked` passes with default features. Tests not run yet.
- 2026-12-27: Crate map written. Findings F1 to F9 logged. Feature flags compared
  with their uses in code; turning each flag off is still to be tried.
- 2026-12-27: Workspace test build passes (71 test binaries). Baseline run started.
  Findings F10 to F15 logged.
- 2026-12-27: Baseline recorded: 3,325 passed, 274 failed, 109 ignored. Each
  `syn_parser` flag tried on and off. Findings F16 to F22 logged. Building the
  missing snapshots next.
- 2026-12-27: Second test run with snapshots: 3,488 passed, 111 failed. Parsed 936
  published crates: 918 succeeded. Found that edition-2015 crates lose every file but
  the root (F23). Status page written. Phase 1 ready for review.
- 2026-12-27: F23 fixed, with a multi-file test. The user asked for ingestion to fail
  early instead of using catchalls. Audited 674 crates: the named catchall is never used,
  but code is lost in other ways. Worst: packages with both a library and a binary (F27).
- 2026-12-27: Phase 2 done. Some valid crates cannot be stored (F36) and table keys discard
  rows (F38). Eval storage and UI speed surveyed by reading. Priorities drafted.
- 2026-12-27: Loop mapped. Two design claims are contradicted by the code (edit surface, parent check).
  Survey complete apart from live runs. Waiting on the owner: priorities and doc removal.
- 2026-12-27: Reran `ploke-db`, `ploke-rag`, `ploke-tui`, `ploke-eval` and `xtask` tests after the F23
  fix: no new failures. One F17 socket test failed this time; it varies between runs. Snapshots
  were not regenerated, so tests that read them do not exercise the fix.
- 2026-12-27: Owner rejected the first three decision options as premature. Studied `cfg` history, macros and
  targets against rustc: [compilation-model.md](compilation-model.md). Priorities rewritten to match.

## Phase 5: shared direction and ingestion design

- [~] 5.1 Working definition of `syn_parser` and the code graph: drafted, needs the owner's corrections
- [x] 5.2 Index of past designs ([design-history.md](design-history.md)). `docs/archive/agents/2026-04` was mostly not read
- [x] 5.3 Macro expansion experiment: 99.4% of files found, results in [compilation-model.md](compilation-model.md) (local branch `nomon/mbe-experiment`)
- [x] 5.4 Fixes that do not depend on the design: F36, F38, F33 and F35 done
- [~] 5.5 Design for targets, `cfg`, macros and re-exports: proposed in [ingestion-design.md](ingestion-design.md), needs the owner
- 2026-12-27: Small fixes finished (F33, F35, F36, F38). Measured what build scripts change, and proposed the ingestion design:
  [ingestion-design.md](ingestion-design.md). Building waits for the owner.

## Phase 6: fixes inside the current pipeline (approved 2026-12-28)

- [x] 6.1 Library and binaries of a package are all kept (F27)
- [x] 6.2 `cfg`: standard platform conditions, default features, build-script names reported (F28)
- [x] 6.3 Search: methods embedded (F41), code in keyword search (F42, F53, F54), edited items embedded again (F43)
- [x] 6.4 Local test databases regenerated; no test changed its result
- [x] 6.5 Link the names that programs, tests, examples and benches take from their library (2026-12-28), and imports through glob re-exports (F94)
- [x] 6.6 Merge and link time on large crates: node lookups scanned whole lists (F83, 2026-12-28)
- [x] 6.7 Repeated macros share an ID (F52, fixed 2026-12-28)
- [x] 6.8 `cfg` on fields, variants and associated items (F28, 2026-12-28). Whole files: question 5 in [test-targets.md](test-targets.md)
- [x] 6.12 Give items inside the blocks of an initializer their own scope (F98, 2026-12-28)
- [x] 6.13 Read `extern` blocks (F29, F90, 2026-12-28)
- [x] 6.14 A deeply nested type does not abort the program (F24, 2026-12-28)
- [x] 6.15 Name every file that does not parse in the error (2026-12-28)
- [x] 6.16 Faults the review of tasks 11 to 14 found (F100, 2026-12-28)
- [x] 6.18 Lookup, search and navigation queries start from the wanted items (F105, 2026-12-29)
- [x] 6.19 A test that compares every stored row of a small package with rows checked by hand (F108 lists the wrong ones, 2026-12-29)
- [ ] 6.17 Valid code that is refused: `cfg` names that start with `target_` (F101), parameters without a name in edition 2015 (F102), modules in the blocks of consts (F103)
- [ ] 6.9 Do not return an item together with what contains it (F56)
- [ ] 6.11 Lookups by path (F59, F60). Waits for the owner to check [item-identity.md](item-identity.md)
- [x] 6.10 Show a method with its type, and check the type when editing (F57, F58)

The order of unattended work is in [RUN.md](RUN.md).

## Phase 7: guides, so that changes can be made safely (agreed 2026-12-28)

- [x] 7.1 [Ingestion and data model guide](ingestion.md). No code changed. The owner answered its questions and commented on 2026-12-28
- [ ] 7.2 Database and lookups guide
- [ ] 7.3 Tests for the rules in section 4 of the guide
- [ ] 7.4 Working rules in `AGENTS.md`
- [x] 7.5 Found while writing 7.1: edits can hit the wrong code (F62, fixed 2026-12-28), rescans lose or keep the wrong rows (F61, F63, F66, fixed 2026-12-28). Before live runs
- [x] 7.11 Compare with rustc: `cargo xtask compare-rustc` (2026-12-28). See [rustc-comparison.md](rustc-comparison.md)
- [x] 7.12 Faults the review of tasks 1 and 2 found (F76 to F79, 2026-12-28). F75 is left
- [x] 7.6 Uniqueness check that runs in linear time and returns an error, after repeated macros get their own IDs (F52, 2026-12-28)
- [x] 7.7 Index `tests/`, `examples/` and `benches/` (F68, 2026-12-28). Design: [test-targets.md](test-targets.md). Names that go through the library: 6.5
- [x] 7.8 Follow `mod` lines to files as rustc does, and store the module links (F39, F69, F85, 2026-12-28). Proposed ADR-026 awaits the owner
- [x] 7.15 Navigation: parents, siblings and children in `code_item_edges` (2026-12-28). Open: a separate tool or not (owner)
- [x] 7.9 Report every unresolved name, type and macro with its cause (F30, F31, F34, 2026-12-28): `cargo xtask unresolved`. It led to F80 to F82 and F84, fixed. F83 is half fixed
- [x] 7.13 IDs from the path inside the package, and numbered impls (2026-12-28). A review of tasks 3 to 5 also led to F88, F89 and F91, fixed. F90 is left
- [x] 7.14 Associated consts and types with their own IDs, nodes and tables (F64, 2026-12-28)
- [x] 7.16 Design documents (2026-12-28): [macro expansion](design-macro-expansion.md), [call graph](design-call-graph.md), [parser as checker](design-parser-as-checker.md). They await the owner
- [ ] 7.10 Call graph from scratch, not from PR 74 (owner, 2026-12-28). After macro expansion

## Phase 8: fill the gaps in the parser's node tests (owner wants it soon, 2026-12-29; wait for the go-ahead)

Pattern (owner): the existing macros that regenerate the node ID and compare exact values, such as `paranoid_test_fields_and_values!` with its `ParanoidArgs` and `Expected*Node` tables. Use or extend them for the remaining gaps where possible.

- [x] 8.1 (2026-12-29, see [design-pipeline-tests.md](design-pipeline-tests.md)) Port the switched-off tests worth keeping: type aliases, unions, macros and struct fields first. List and grouping: [test-triage.md](test-triage.md). Delete none without the owner
- [x] 8.2 (2026-12-29, see [design-pipeline-tests.md](design-pipeline-tests.md)) Item kinds without an `Expected*Node`: impls (`nodes/impls.rs` is a stub), macros, associated consts and types
- [x] 8.3 (2026-12-29, see [design-pipeline-tests.md](design-pipeline-tests.md)) Values the macros do not compare: text ranges (`verify_span` in `tests/common/mod.rs` has no caller), names and types of fields and parameters, hash values
- [x] 8.4 (2026-12-29, see [design-pipeline-tests.md](design-pipeline-tests.md)) Expected values for cases the fixtures already contain: functions with a doc comment (`file_dir_detection`, mock `serde`), structs and methods under a `cfg` (`fixture_conflation`)
- [x] 8.5 (2026-12-29, see [design-pipeline-tests.md](design-pipeline-tests.md)) Proposed, not decided: share the tables behind a test-only feature, and compare the stored rows of the same fixtures with them
- [ ] 8.6 Proposed, not decided: compare links with rustc in `cargo xtask compare-rustc`, and add a small fixture for each fault found

Problems in the macros themselves, read from the code on 2026-12-29 (under discussion, nothing changed):

- `derive(ExpectedData)` ignores a field it has no rule for (`_ => {}`). Ignored that way: `where_predicates` on seven kinds; `assoc_consts`, `assoc_types` and `associated_type_bounds` on traits; `fields` on unions is skipped by name
- A failed check says "see logs", not which field differs
- Nothing notices an item without an expected entry, except the total of methods. In `fixture_nodes`: 6 of 15 structs, 9 consts, 3 of 6 statics and no unions have exact values
- The ID check calls the parser's own `generate_synthetic` and takes the parent's ID from the graph, so it checks the inputs and not the recipe
- Methods find their impl by byte offsets, so an edit higher up in the fixture breaks them
- `ParanoidArgs` exists twice (`syn_parser/tests/common`, `test-utils`), and the macros use `$crate::common`, so other crates cannot call them
- rustdoc accepts 23 of the 26 fixture packages tried. Not: `fixture_type_resolution_v2` (unstable feature), `fixture_path_resolution` alone (needs its workspace), `subdir` (no package)

Direction from the owner (2026-12-29), for when this work starts:

- Fix in the macros: fields ignored without a word, items without an expected entry, failures that don't name the field
- Compare values, not counts. A count, or "is there one", is fine only where the value itself is already tested elsewhere for that kind of case. Today: fields, variants, methods, parameters, generics, supertraits, imports, exports, items, file attributes; return type, body, file docs, hash, `type_id`
- Not a fault: rebuilding the ID with the project's own function. Tests of how IDs are derived are separate
- Low priority, a convenience and not correctness: methods that find their impl by byte offsets. Only if there is a good fix
- Move the tables and macros into a shared test utility crate. `ploke-test-utils` itself pulls in `ploke-db` and `ploke-transform`, so the parser's tests would have to build those: use a small crate beside it, or split it
- Types as source text: proposed, "otherwise seems reasonable"
- How rustc fits is still being discussed. rustdoc replaces type aliases that cannot be reached from outside the crate by their contents (in `fixture_types`, `p: Point` stays `Point` on line 13 and becomes `(i32, i32)` on line 104, inside a private module), leaves out code that `cfg` switches off, and gives line and column instead of bytes
- Types are already checked elsewhere, so the node tables should not repeat it (correction, 2026-12-29): 88 tests in `type_relations_v2.rs` give an exact place (parameter, return, field, supertrait, `where` subject or bound, default) and the item it must link to; `ploke-db/tests/unit/type_graph_queries` checks the stored side; `TypeShapeCase` in `ploke-test-utils` checks shapes on saved real crates (those databases are missing on the cloud machine). Left open there: primitives, external types, `Self`, lifetimes and const values, as the header of `type_relations_v2.rs` says
- `fixture_type_resolution_v2` is not valid Rust for rustc 1.101: an associated type default is unstable, and `WhereProjection` and `WhereProjectionMulti` lack the bound `T: LocalAssocBound`

- [ ] 8.7 With the ingestion tests (owner, 2026-12-29): `semver_backup_version_req_matches_method_param_reaches_version` should look its method up by module too, since `tests/` holds a second `VersionReq::matches`. `memchr_iter_return_reaches_iterator_struct` looks for a checkout where `xtask` no longer puts one. See [BACKUP_DB_FIXTURES.md](../../../testing/BACKUP_DB_FIXTURES.md)

Condition on a whole file (question 5 in [test-targets.md](test-targets.md)): built on 2026-12-31 (`48793f880`, `fa4413455`, `resolve/switched_off.rs`). Calls, types and impls leave such a file out, search keeps it. Open: an import of a name in a file that *may* be there is linked as certain, only its calls are a doubt (ignored test in `ploke-db/tests/unit/switched_off_file.rs`).

### Coverage standard for phase 8 (owner, 2026-12-29: tests along the whole pipeline, really complete coverage, but no needless repetition)

Goal: every node kind and every one of its values, every edge kind and its endpoints, and the known edge cases. How, as proposed:

- **Each fact is checked in full once, at the stage that makes it.** Parser: exact values against hand-checked tables (the macros). Later stages check only what they can break
- **Merging:** items are the same before and after, except for a listed set (pruned modules, links)
- **Storing:** every row equals its parsed node, and every edge has exactly one row and no row is extra. Generic, over the whole fixture, so no second set of tables. Extends `source_to_rows.rs`
- **Lookups:** each query against stored fixtures, with its own edge cases
- **The compiler asks for completeness:** a new field without a rule does not compile. A test fails if a variant of the node, edge, `TypeNode` or `TypeUseRole` enums occurs in no fixture
- **Speed:** each fixture is parsed and stored once and shared read-only. No embeddings are made per test
- **Proof that the tests notice faults:** the switchable faults used on 2026-12-29 (77 in storing and queries; none in the parser yet), run on demand and not with the suites
- **Unknown cases:** the comparison with rustc on real crates; each difference becomes a small fixture

Limit: this covers every kind, value and known edge case, not every combination that Rust allows.

## Phase 9: typed type IDs (owner, 2026-12-29)

**Done 2026-12-29** but for removing the flag, which comes later. See F126, [design-type-ids.md](design-type-ids.md) and the log in [RUN.md](RUN.md).

- [ ] 9.1 Review `type_ids.rs`, `type_families.rs`, `type_nodes`, `type_processing.rs`, `type_resolution_v2.rs` and `transform/type_graph.rs` against the standard of `ids/internal/mod.rs`. A first reading found:
  - Good: private inner ID, `From` for widening and `TryFrom` for narrowing, relation endpoints typed as for nodes. The broad `AnyNodeId` in the resolver, criticised in the May review, is now `TypeResolutionScopeOwnerId`
  - `transform/type_graph.rs` takes `owner_id: impl Into<AnyNodeId>` and `root_type_id: impl ToCozoUuid`, so any node can own any type use. `TypeUseOwnerId` exists for this and nothing uses it
  - A type ID hashes `TypeKind` with its derived `Hash`. Rust does not promise that output stays the same between compiler versions. Node IDs write their bytes out
  - Each node is built from a `TypeKind`, a refined ID and the typed node with the same values again, 14 times, with a runtime check (`try_refine(..).expect(..)`) for something known when the code is written
  - Skipped without a word (`_ => {}`, `_ => None`): lifetimes, const arguments, `?` on a bound. See F32 and F108
- [ ] 9.2 Make `typed_type_graph` a default feature of `syn_parser`, `ploke-transform`, `ploke-db`, `ploke-rag` and `xtask`. It already is one in `ploke-tui`. The parser and transform code always build the type graph; only tests are gated there. The flag matters in `ploke-db` (loading backups), `ploke-rag` (type context) and `ploke-eval`
  - First port the six tests of type aliases and unions (8.1), or they stay off for good. Decide what of the other 23 the v2 tests already cover
  - `prior_rels_for_plain_backup_import` leaves the type tables empty on purpose when the flag is on. With one setting there should be one way to load
  - `ploke-eval` has its own flag, off by default, while the `ploke-db` it is built with has it on. So its check of the starting database is compiled out, and its cache records `typed_type_graph: false`. Needs the owner, as that crate is off limits
- [ ] 9.3 Later: remove the flag and the code only used without it

## Phase 10: test times and performance (proposed 2026-12-29)

- [x] 10.1 (2026-12-29: `cargo xtask measure`, see [performance.md](performance.md)) `cargo xtask` command that measures ingestion in a release build on fixed inputs of different size (the fixtures and the five pinned crates): parse, link, store, a rescan after one edit, and the main queries. It should report counts (files read, rows written, queries run, databases opened) next to times, since counts do not vary between runs
- [x] 10.2 (compares any two commits by building both, so results are not saved for each commit) Save the result per commit and show before and after. Growth with size matters most: the rescan of 2026-12-28 did work for the whole crate for one changed file
- [ ] 10.3 Time of each test suite, saved the same way. Per-test times need a tool or an unstable flag; ask first
- [ ] Rule for every task: report before and after, and the cost of a change as well as what it fixes

## Phase 11: dependencies, disk space and build time (owner, 2026-12-30)

Not urgent. List and numbers: `docs/active/agents/2026-12-30_build-size.md`.
