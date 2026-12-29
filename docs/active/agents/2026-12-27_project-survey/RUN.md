# Unattended work order

**Ended 2026-12-29: the owner reviews.** Started when the owner said go on the same day. Branch `nomon/pipeline-tests`, from `nomon/ingestion-fixes`. Replaces [last night's](RUN-2026-12-28.md). Read this whole file at the start of every work session, after every context
summary, and before choosing a task. Record state here and in [TASKS.md](TASKS.md), not only in the conversation.

## Direction

ploke should let an agent work on Rust as structure, and in time let a self-editing loop run for a long time safely. What an agent may not edit is defined on the code graph, so the graph has to be right, and has to say
where it is not. The aim for now: good coverage of serious crates such as `tokio` and `serde`.

From the owner:

- When in doubt about a Rust detail, model it as rustc does. A departure usually has a reason: look for it first.
- Correct by construction inside, errors at the borders. Model to copy: `parser/nodes/ids/internal/`. Use the narrowest ID that works.
- **Do it properly, not fast.** Correct is not enough. The rescan through a temporary database (2026-12-28) was correct and still a "C".
- Fixing gaps in correctness, in the database too, is wanted. More of it.
- Quiet errors are the worst kind. No "unknown" nodes. Files are parsed alone, in parallel. No rustc or rust-analyzer inside ploke.

## Queue

| # | Task | Done when |
|---|---|---|
| 1 | **Done.** Track performance and test times (TASKS, phase 10) | One command measures and compares two commits, with counts next to times. Growth with size is visible |
| 1a | **Done.** Index a package that has a `[workspace]` section of its own (F114) [found while measuring; the package is lost without a message] | Members are those that Cargo counts, in the TUI and the parser; checked against `cargo metadata` |
| 1b | **Done.** What the review of 1 and 1a found (log, 2026-12-29) | Each finding is fixed, or written down with the reason |
| 2 | **Done**, with what the review found. Tests along the pipeline (phase 8, with its coverage standard; [design](design-pipeline-tests.md)) | Every node kind, value, edge kind and known edge case is checked once in full; each new test was seen to fail on a deliberate fault |
| 3 | **Done.** Typed type IDs (phase 9; [design](design-type-ids.md)): review, then the default feature | **Type IDs may change here** (owner, 2026-12-29: "I'll allow changing those ids to address those problems this time", if the problems are effectively addressed). Type IDs only, this task only; node IDs stay as they are. In scope: the derived `Hash`, `A<3>` and `A<4>`, lost const and lifetime arguments, `?Sized` stored as `Sized`, one kind for the trait of an `impl` (F121). Change them in one go, so that data is indexed again once. A report on the review; the six alias and union tests ported; the flag is a default outside `ploke-eval`. Removing the flag comes later |
| 3d | **Done**, after a rework. F117: the crate in focus is the one that was chosen, not the first by the hash of its path | The test of removing and restoring a member passes in every folder; the `cargo` tool uses the chosen crate |
| 3a | **Done.** F115: edition and `cfg` once for each package, from the manifest that discovery read | No manifest is read while files are parsed; measured |
| 3f | **Done.** F129: storing a crate does not cost as much as the whole database [found while measuring 3d; my fault of 2026-12-28] | A small edit in ploke's workspace of 30 crates is stored in time that follows the crate; the first storing grows with the lines. `xtask measure` has a workspace, so that this shows |
| 3b | **Done.** F112: the cost of finding one item does not grow with the crate | Growth near 0 for `lookup` and `neighbors` in `xtask measure`, for an item in a module of fixed size |
| 3c | **Turned down.** F116: status of a single loaded package shows new members | See the log, 2026-12-29 |
| 3e | **Done.** F123: doc comments and attributes that the parser drops (fields, variants, impls, imports), `where T: 'a`, the visibility of `extern crate`, the default of a const parameter. With the last commit of task 3, so that the schema changes once | The ignored test of doc comments passes; `nodes_as_rows` covers the new fields |
| 4a | **Done.** F133: threads that parse, and those that check an edit, let go of the text they have read [found by the design for 4; its step 1] | Memory after indexing the same package many times does not grow; measured |
| 4 | **Steps 1 to 9 of 12 built; review of 8 and 9 due.** Macro expansion ([design](design-macros.md), 12 steps; the target is in the [first design](design-macro-expansion.md), "Higher target") | On the 12 pinned crates every item of rustc is in the graph or named with its cause, and no `macro_rules!` is among the causes. |
| 5 | Dependencies as full packages: each locked version parsed once, read-only, links across packages | Size, time and memory are measured before it is on by default. An ADR replaces ADR-003 |
| 6 | Trait resolution: which impls apply to a type, with the type inference that calls need | Design first, then checked against rustc |
| 7 | Call graph from scratch ([design](design-call-graph.md)) | Needs 4 to 6 |

Tasks found on the way are added below, worst first. They come after task 3 and before task 4, unless they lose data or block a planned task. Finish each step properly before the next, even if fewer get done. Task 4 needs the macros of dependencies: read those first, in a way that task 5 can build on.

## Before adding a task

The list is meant to grow. Write the answers in a few lines, also for tasks turned down:

1. **Is it real?** A failing test, a measurement, or a place in the code.
2. **Why is the code like this?** Git history, design notes, the owner's decisions, and what is parked. Leave alone what is deliberate.
3. **Does it fit the direction?** Closer to rustc, or a silent gap made visible, or more correct by construction.
4. **Does it flatten anything?** Kinds treated as one that differ (functions, methods, structs), a typed ID widened, a type turned into a string, a distinction of Rust lost.
5. **What depends on it?** Search, editing, stored data, speed.

## Before building anything beyond a small fix

1. Write down two or more real alternatives, and why they lose. Look at how rustc and rust-analyzer solve it, and why. Say what fits ploke and what does not: rust-analyzer (salsa) is built for
   fast updates, ploke also needs scans over the whole graph. Their logic is often worth taking where the design is not.
2. Answer: Does it do work only to throw it away? Does its cost grow with the edit or with the whole crate? Does it go around something that should be changed? What does it make harder later?
3. A new sub-agent gets the problem, the code and this file, **not** my solution, and proposes its own. Take the better one.

If there is no good solution yet, leave the gap, with an ignored test that shows it and a short design. That is better than a poor fix that hides it.

## For each task

1. A failing test first, then the fix. Touch only what it needs.
2. Suites through a sub-agent, compared with the baseline. No new failures. Never weaken a test, a check or an error.
3. For parsing, linking or storing: all downloaded packages. Fewer packages or items needs an explanation before the commit.
4. Speed, counts and test time, before and after, in release builds. Peak and resting memory too. Where a stage can be compared fairly, rustc and rust-analyzer are the goal to meet and later beat; memory should be far below
   rust-analyzer. Compare the same stage on the same crate, and say what the other tool does besides. Something clearly slower is undone, or is the first thing in the report.
5. For the report: a small example of before, after, and what stayed the same.
6. One commit for each clear part, pushed. Update the task list, the findings and the log.

After every two tasks a new sub-agent reviews the diff and the added tasks against this file: hidden costs, redesigns, tests that cannot fail, drift, and "would a programmer the owner respects accept this?" A "no" is
reworked before going on. Three failed attempts at one problem: revert, write down what was learned, move on.

## Stop that task, write it up, and take the next

- It touches something parked: how IDs are made or how changes are found, several build targets in one graph, files under `#![cfg]`. `A<3>` and `A<4>` sharing a type ID was parked too, until the owner allowed changes to type IDs for task 3 (see the queue).
- It contradicts a decision of the owner, or has two good designs with a real tradeoff.

**Not allowed without the owner:** `ploke-eval`; live model calls; new dependencies; loosening any check; deleting documents, tests or data I did not create; merges, pull requests, or messages to anyone.

**Settled:** expected values in tests are written by hand from the source, not drafted by rustc. Times are per test suite. Test databases may be made again. The helpers may move to a shared test crate.

## The report

One short Claude doc: what changed (before, after, unchanged), what it cost, faults found, tasks added and turned down, and decisions with their full background. Check each question against earlier answers first.

## Log

- 2026-12-29: Written from the talk with the owner, who said go. Branch created. Next: task 1.
- 2026-12-29: **Task 1 done**, but for suite times (running). `cargo xtask measure`; design of a new sub-agent taken over mine, because it runs the app's own rescan and compares two real commits. Left out of its design: counting queries through a log message of Cozo.
  Found: F111 (a rescan costs more than a full index; parked, options written down), F112 (lookups grow with the crate), F113 (parsing grows faster than the crate), F114 (packages lost without a message; now task 1a).
  Task check for F114. Real: proved. Why so: not yet looked up. Fits: Cargo's rule for members. Flattens nothing. Depends on it: workspace rows, loaded crates, rescans, registry.
- 2026-12-29: **Task 1a done** (F114). Members are counted by Cargo's rule, tests by hand and against `cargo metadata`; `clap`, `crossbeam`, `criterion`, `csv` checkouts agree. A new sub-agent came to the same rule and did three things better than my draft, which was taken: an unreadable member is an error, `.` is tidied, packages outside
  that name the workspace count. Lost: asking `cargo metadata` in ploke (needs cargo; two sources for one package). Not taken from it: two types for a manifest with and without members, since every caller needs all members.
  Before: `semver` with an empty `[workspace]` gave no items and no message. After: it is indexed. Unchanged: a package without the section, and a workspace that lists all its packages. Cost: one more read of each member's manifest. Stricter: one unreadable member stops the workspace, also when only some packages are chosen.
  Suites: no new failures but `nested`, whose own workspace Cargo refuses; its folder name was corrected.
- 2026-12-29: F113 fixed (a debug text for each `mod` line). Fault in my measuring tool found by the test agent: two source folders shared one build folder. Fixed; the acceptance test must be run again.
- Tasks added after the check, before task 4: F115 (manifest read again for each file: real, by reading; no reason in the history; also an unreadable manifest gives no edition without a word), F112 (lookups grow with the crate: measured; task 4 and 5 make graphs larger), F116 (status of a single package misses new members: read only).
- 2026-12-29: **Task 2, step 1.** The rule for a field in a test table follows from its type; the derive went from 1,089 to about 130 lines, the test macros call one function. Before: 10 fields of the nodes were skipped without a word (7 `where` clauses, 3 lists of associated items), spans by a list, and a failure said "see logs". After: each skip is written on its field, and a failure says
  `fixture_nodes/src/structs.rs crate::structs::TupleStruct` and `fields_count: expected 3, found 2`. Unchanged: every test name, argument table and expected value (60 rows write a path as `vec![..]`; 20 module rows have one `module_def` in place of five fields). Same 511 / 19 / 12 as the baseline.
  Dropped: the second search by value, which could only find again what the ID had found, and could not fail on its own.
  Deliberate faults seen: wrong visibility and count in a row; a visitor that loses the attributes of structs; a new field without a rule (E0277); a new field with one (E0063 in six rows). My first try at the visitor fault changed `visit_item_struct` for `not(cfg_eval)`, which is not compiled: a leftover of a feature that is always on, to look at when flags are removed.
- 2026-12-29: **Review of tasks 1 and 1a** by a new sub-agent, which read the code only. F113 accepted, F114 after fixes, the measuring tool and the documents not as they are. I checked its points in the code; these hold and are **task 1b**:
  1. `xtask measure` prints `.` for a steady slowdown below 10% and says that this is noise. Show every change outside the spread.
  2. The peak is the whole heap, loaded database included, so a step that newly needs 9 MB on top of 100 is not shown. Report the peak above the start of the step.
  3. Growth of `neighbors` measures the size of its answer. Use an item in a module of fixed size.
  4. `index rows` is the count of the separate `store` step, so rows lost in the app do not show. Count in the app's database, also after rescans. Growth by allocated bytes too.
  5. Two places in the TUI drop the error of an unreadable member. Globs with more than one `*` are refused, though Cargo takes them: an ignored test, and the owner is asked about a dependency for globs.
  6. Added tasks lacked answers to some of the five questions (below).
  Not run for F114: all downloaded packages. To be done with 1b.
  Cost of F114 corrected: indexing reads each member's manifest twice more (`resolve_index_target`, then `parse_workspace`), not once.
- Task checks completed. F112: the rules are my own of 2026-12-29 (`856b1cd99`), which start from the wanted item but walk down everything in its module; fits (rust-analyzer keeps names by module); flattens nothing if the module's own links are used; search, editing and tasks 4 and 5 depend on it. F115: no reason in the history; fits (one source, errors at the border); flattens nothing; parsing of every package depends on it.
  F116: from `38409528c`, which added the status for each package; whether the condition is deliberate is not known. Stays on the list only if a failing test shows it.
- 2026-12-29: The acceptance test of `xtask measure` was run again with separate builds and holds: storing `syn` 160 -> 1,940 ms, allocated bytes 16 times, seen on all six inputs. Small differences in time there mean nothing, since test builds ran beside it.
- 2026-12-29: **Task 2, step 3, counts.** Rows give the fields, variants, parameters, generic parameters, methods, associated items and imports themselves, written by hand from the fixtures. Types are left to `type_relations_v2`; spans and hashes are still to do.
  Before: `parameter_count: 3`. After: `param("a"), param("b"), param("op")`. The parser was right in every row; three mistakes were mine (a `where Self: Sized` that I missed, a field behind a feature that is off, a bound).
  The 4 alias tests and the union test run again with `typed_type_graph` (step 4 in part): all 9 unions of the fixture have rows, from entries that the author had prepared as comments. The union test expected names such as `i_field_IntOrFloat`, which the parser no longer makes; now `i`.
  Deliberate faults in the parser: discriminants dropped, `self` not marked, field visibility wrong: 49 tests fail and name the field. With counts alone none of the three could be seen.
  Seen in the rows, to add to the fixture in step 5: no parameter is `mut`, no generic parameter has a default, no lifetime has a bound. Lost by the parser: doc comments of enum variants, and `where T: 'a`.
  syn_parser: lib 80 / 1 / 0, mod 525 / 19 / 12 (was 511 / 19 / 12); no test that passed before fails.
- 2026-12-29: **Task 1b done**, but for the suites, which run next. `xtask measure` shows every change outside the spread (`?` below 10%), the peak above the start of a step, rows from the database that the step wrote, growth by allocations and bytes, and asks for a function in a module of its own.
  Two equal versions: no count of allocations, bytes or rows differs by 1%; six of 66 times and three peaks are shown. F112 holds after the correction: with an answer of one size `neighbors` still grows by the power 0.90, `lookup` by 0.85.
  `/index crate X` with an unreadable member. Before: "crate 'X' is not loaded in the current workspace". After: the manifest and its error. `/load` keeps its message, which is true either way.
  Globs beyond one `*` and the old spelling `[dev_dependencies]` are what Cargo accepts and ploke does not; two ignored tests show it. The first fails with an error. The second misses a member without one, if nothing else names it.
  All 1,240 downloaded packages, before F113 and now: the same counts of targets, files, functions and types for each; 1,235 parse and link, the same five do not. These packages have no workspaces, so this says nothing on F114 itself; the checkouts do.
- 2026-12-29: **Task 2, step 3, spans and hashes.** A row gives the text of its item: `text("pub struct SampleStruct {", "\n}")`, `whole("fn process(&self, item: T) -> T;")`, or `whole("HashMap").after("use std::collections::")`. The test finds that text in the fixture, compares the place with the span, and makes the hash again from it.
  Before: a hash had to exist, and spans were not compared. After: both are exact for every row (11 kinds of nodes). The texts of items were found by a script that goes by indentation and braces, without ploke's parser or `syn`, and then read by me; those of imports are by hand. All spans and hashes were right.
  Seen: the hash is made from the text as `syn` prints it, so it changes if a version of `syn` prints tokens another way. That would show here as failing rows.
  Deliberate faults: a span one byte short and a hash that ignores most of the text: 188 tests fail and name the field.
  Step 3 is done but for `exports_count` and `items_count` of modules, `return_type_is_some` and `body_is_some`.
- 2026-12-29: **F116 turned down.** The condition (`targets.len() > 1`) is a compromise, not a slip. With one loaded package ploke cannot know whether the user chose one of many or the workspace has grown: `workspace_metadata.members` holds what is loaded, not what the manifest listed. Without the condition, `/status` would call every package that was left out "added", and `/update` would refuse to run.
  To do it properly, indexing would store which members were there and which were chosen. Worth it only if the owner wants to be told of new packages.
- My own candidate for F112, written before reading the independent design: `syntax_edge` is keyed by the parent, so a step up from an item reads all links, and a scan by name reads all functions. A second table with the containing links keyed by the child, and one with the names of each module, as rust-analyzer keeps. An index of Cozo is ruled out (time travel).
- 2026-12-29: Independent designs for 3a ([edition and `cfg`](design-edition-cfg.md)) and 3b ([finding one item](design-item-lookup.md)) are in, both taken. The first found a second place where the manifest is read again (linking, for each target). The second found the exact cause: Cozo copies a whole table if the known columns have a gap, and a value written inside the braces makes one. So better queries come first, and the new tables only if those are not enough.
- 2026-12-29: The suites ran for the first time in the worktree. Four test databases hold absolute paths and are named after the source folder, so about 170 tests failed for a missing file. They are made again for this folder with `xtask recreate-backup-db`.
- 2026-12-29: **Suites for 1b and step 3 of task 2:** no test fails because of the commits. In the worktree, with its own databases, all results are those of the baseline plus the new tests, except one failure that comes from the folder and shows F117. `ploke-eval` and `ploke-embed` were not run; both are due at the end of task 2, since code beneath them changed.
- 2026-12-29: **Task 2, step 2.** The helpers are the crate `syn_parser_fixtures`. Before: `tests/common` of the parser, and a copy of `ParanoidArgs` in `ploke-test-utils`. After: one; `ploke-db` uses it, and the app no longer compiles what `derive(ExpectedData)` makes. Unchanged: names and results of all 556 tests of the parser. No table changed, only where the macros are imported from.
- 2026-12-29: **F117 added (3d).** Real: `set_loaded_workspace` works out the wanted crate and only returns it; `focused_crate()` gives the first of a map sorted by the hash of the absolute path. A test passes in the main folder and fails in the worktree. Why so: the acceptance criteria of 2026-03-20 keep the focus as a member of the loaded workspace; `988cb275a` two days later removed the field, and left the
  accessor as "backward-compatible". So the rest of that move was never done. Fits: a quiet error. Flattens nothing. Depends on it: the `cargo` tool, saving, the prompt. Relative paths start from the workspace and are not affected. Design first: bring the field back inside the loaded workspace, or finish the move so that each caller names its crate.
- 2026-12-29: **Task 2, step 4.** Rows for all 17 impls of `fixture_nodes`, its 6 associated consts, 5 associated types and 4 `macro_rules!`, and for the three kinds of procedural macros, which no fixture had (new: `fixture_proc_macros`; the ones in `fixture_macros` are behind a feature that is off).
  Before: `nodes/impls.rs` was an empty frame, `nodes/macros.rs` 16 tests that have been switched off since the typed IDs, and associated items had only the names in the row of their trait. After: every field, the span, the hash, and an ID made again; that of an impl from its header. The parser was right in all 35. Six of my rows were not: an item of a trait is as visible as the trait, which ploke does on purpose, as rustc.
  Deliberate faults: `#[macro_export]` ignored, derive macros stored as function-like, values of associated consts lost, trait and `where` clause of impls lost: 16 tests fail and name the field.
  The 16 old macro tests are still there, switched off. The new rows check all that they did but two of them, on macros in inline modules, which the fixture has as comments. For the owner: may they go?
- 2026-12-29: **Task 2, step 5, first half.** A test compares the items of `fixture_nodes` with the rows, so an item without one is named. It found 101: 23 in `new_test_module.rs`, which no `mod` names and linking drops, and 78 others, mostly modules and type aliases. All have rows now (78, and 2 for `fixture_proc_macros`), in a shorter form: `item_rows!` keeps the ID and the expected values of an item in one place.
  Before: an item that nobody had written a row for was not checked, and nothing said so. After: `structs.rs: Struct ForgottenHere` has no row. Unchanged: the old tables. The parser was right in all 80; two of my rows were not (the root of a crate is public).
  Seen again: `where T: Clone + Send + 'static` keeps two bounds; the lifetime is lost.
- 2026-12-29: **Task 2, step 5, second half.** The small package that was text inside `source_to_rows.rs` is the fixture `fixture_lamps`, with rows for the parser too (36 tests; the function inside `const _` is named as the one item without a row).
  rustc rejected the old text with six errors (`pub(super)` in the root, `dyn` of a `Sized` trait and others). It compiles now, and each kind of syntax is still there, except `dyn Trait<CONST = 1>`, which stable Rust does not have.
  Before: stored rows were compared as a set, so equal ones counted once. After: one by one; six rows were hidden, all right.
  Found: F119, F120.
- 2026-12-29: **Task 2, step 6.** Each variant of 9 enums occurs in `fixture_lamps` (procedural macros in `fixture_proc_macros`), or is listed with the reason why not. A new variant does not compile until it is listed; a reason that is out of date fails.
  Three have a reason: the relations `Sibling` (nothing makes it) and `ReExports` (only `process_export_rels` makes it, which only switched-off tests call), and the type `Inferred` (`_` is only valid inside bodies, whose types are not parsed).
  Added to the fixture: a type made by a macro, `pub type Byte = byte!();`. It becomes `u8` with task 4.
- 2026-12-29: **Task 2, step 7.** Edition 2015 has a visitor of its own, which no table of rows covered. Now a test reads every fixture with both and compares each node, relation and type, so the tables hold for both.
  Before: `fn poll(self: Pin<&mut Self>)` in a package of edition 2015 had a parameter named `self` that was not marked as `self`. After: marked. Unchanged: later editions, and how an ID is made. **Corrected after the review:** the type IDs of traits that packages of edition 2015 implement did change, since the kind of these types did. That was before the owner allowed it, and task 3 changes them again.
  Two faults found and fixed (F121). The fixtures showed one of them; the other came from 269 real packages (a check that is not kept, 22 s), and `fixture_lamps` has such a method now.
- 2026-12-29: **Task 2, step 8, first half: linking.** A test compares every node, relation and type before and after linking, for all fixtures. Linking corrects the name and path of modules and leaves out files that no active `mod` names (8 files, listed by hand, the same as rustc leaves out). Nothing else changes.
  One fault: the types of such files stayed (F122, fixed).
- 2026-12-29: **Task 2, step 8, second half: storing.** A test takes each node apart without `..`, makes the rows that its fields should give, and compares them with the tables both ways. A new field does not compile until it is stored or its place says why not.
  Before: `fn over<L: Clone>(&self, light: L)` in a trait or impl had a row with its name and text; its parameters, `L`, and attributes such as `#[must_use]` were in no table, and nothing said so. After: they are stored. The same for generic parameters of traits, type aliases and associated types, and for attributes of fields and variants. Lifetimes and const parameters had the kind "Type". Unchanged: tables and columns; functions, structs, enums.
  Searches gain by it: `light: L` now leads to `L`, since the queries follow a type only to targets that have a row.
  Checked: five fixtures, and 155 downloaded packages (every eighth, a check that is not kept): no difference. With the new calls taken out, both tests of rows fail. Three tests of `ploke-transform` make their tables by hand and needed two more tables; what they check is the same.
  Cost, in release builds on six inputs: 2 to 3% more rows, at most 2% more memory at rest, a peak 3 to 5% higher while storing. No time differs beyond chance, but for a rescan after a comment in 400 generated files (604 -> 646 ms, +7%, which can be chance).
  Still open: the visibility of `extern crate` (F108), the default of a const parameter (F119, with task 3).
- 2026-12-29: The disk filled up during a release build. Removed: my own release build, and debug builds of ploke's crates from before 08:40 that newer ones had replaced (5 GB). No source was touched.
- 2026-12-29: All 1,240 downloaded packages, `e562981f0` and `c00f1d92f`: the same targets, files and functions; 17 packages of edition 2015 have more types (171 in all), from the kind of the trait of an impl (F121). The same five do not parse or link.
- 2026-12-29: **The owner allowed type IDs to change** in task 3. The independent [design](design-type-ids.md) is taken, with changes noted at its top. It found by reading that `fn(A, B)` and `fn(A) -> B` share an ID, so one is stored as the other; I had found the same on my own. To be proved by a failing test first.
- 2026-12-29: All 1,240 packages, `c00f1d92f` and `fe06c4cf3`: the same targets, files, functions and errors for each. 502 packages have fewer types, all of them packages from which linking leaves files out (F122). 6.27 million types before, 1.63 after; most were of other platforms: `windows` keeps 2 of 999 files on Linux, and 1.1 million types of the others were stored.
- 2026-12-29: **Review of tasks 1b and 2** by a new sub-agent: 1b accepted, 2 after fixes. I checked its points; they hold. Fixed:
  1. `cargo check --workspace` did not compile, by my own commit (F125).
  2. Edges are compared for every fixture package (28), not for one, and so are all values of nodes; before, five packages. The hash of a file is made again from the file. The attributes of files are given, not counted.
  3. Rows that record a wrong value say so, with the finding.
  4. The log said that no type ID changed with F121. Corrected there.
  5. Doc comments of fields, variants, impls and imports are lost: F123, task 3e, with an ignored test.
  Order: F117 now comes before F115 and F112, since it can use the wrong package without a word and F112 is only speed.
  Deliberate faults, noted late: the links of the trees not stored: three rows named; no parameters, generics or attributes for methods: both tests of rows fail; a variant missing in a list: does not compile; a reason for a variant that does occur, or none for one that does not: the test names it.
  Open, and said in the header of `nodes/mod.rs`: IDs of fields, variants and generic parameters are not made again; `type_id_check` cannot fail. Tables of types are compared for `fixture_lamps` only: the first commit of task 3 does it for all, as a guard for the rest.
  Open: "queries only what they add", the last stage of the standard. `type_graph_queries` tests the queries of types; those of items come with 3b, which changes them.
  Not taken: `nodes_as_rows` as a second copy of the transform. It is one on purpose, and `source_to_rows` is by hand.
- 2026-12-29: **Suites for task 2** at `e1ddf5e5a`: no regression in any suite, `ploke-eval` and `ploke-embed` included. Three results of `ploke-eval` differ from the run before, none from these commits: one test needs a branch, one is flaky (F17), one passes that did not.
- 2026-12-29: **Task 3, the types** (F126 has the list, with before and after).
  Unchanged: every node ID, checked in all 1,235 downloaded packages that parse. The links from type names to items are the same in 1,230 of them; five gain 28 links that were missing (`::` in front of a trait), none loses one. The same five packages do not parse or link.
  Changed: every type ID, so existing databases have to be indexed again. The names without a link went from 702,140 to 696,985: names behind `<X as Trait>::` were looked up in scope before, and one of them is no longer counted twice.
  Checked by tests: every row of types and nodes against the parsed graph for all 28 fixture packages; a pair of types for each difference that shared an ID; pinned IDs worked out by a separate script.
  3e is in the same commits, so that the tables change once.
  The three `windows` packages need 2.2 GB to parse and link, 3 to 6% more than before. One of them was killed for memory while tests compiled beside it, and `xargs` then stopped; the packages that were left out ran afterwards.
- 2026-12-29: **Task 3 and 3e done.** Suites at the commit of the types: no regression. One test of `ploke-eval` fails that passed the time before; it shares a variable of the process with other tests and also failed two runs earlier, and passes alone.
  `typed_type_graph` is a default outside `ploke-eval`. Before: a plain `cargo test` built other tables than the app, and two tests failed for it. After: the same tables, and both pass. Unchanged: what the app does.
  Cost, `e1ddf5e5a` against the end of task 3, release builds, six inputs: 1 to 4% more rows, 1 to 2% more memory at rest once indexed, storing 4 to 5% more allocations and up to 10% more time, rescans up to 7% more time; indexing takes the same time but for `syn`, 421 -> 474 ms, where the runs overlap. The peak while indexing `syn` is 21% higher.
  The parsed graph is 8 to 13% larger until it is dropped. A type takes 120 bytes, before about 104, and fields and variants have a place for docs. All of it holds what was lost before. A way to more than win it back: `Box<[T]>` in place of `Vec<T>` in nodes and types, which never grow once they are made. Not done; a task of its own if memory while parsing matters.
  My fault: a cleaning command ran in the wrong folder and removed the 12 files at the top of the worktree. All were in git without changes, and are back.
- 2026-12-29: **Task 3a** (F115). Before: `Cargo.toml` was parsed again for each file and each target, and one that could not be read meant "no edition" without a word. After: discovery reads edition and `cfg` once; an unknown `$TARGET` is one error, no longer one for each file. Unchanged: all 1,235 packages that parse give the same node IDs, links, gaps and types; the same five fail.
  Cost, `66ffbf1cf` against `f64f909bb`, release builds: no input got slower. `tokio` 747 -> 610 ms to index and 39% fewer bytes allocated, 400 generated files 63 -> 32 ms to parse; `syn` and `semver` within the noise. Memory at rest and rows are the same. (The two ran one after the other on a shared machine; the allocations are exact, the times are not.)
  `Deserialize` is gone from `CrateContext` and `ParsedCodeGraph`; nothing used it.
- 2026-12-29: **The peak of `syn`** from task 3, looked at again. With one thread it is 27.6 -> 29.3 MB for parsing and 31.1 -> 33.2 MB for indexing, 6 to 7% more and the same in each run. With four threads the runs of one and the same build lie between 33 and 39 MB. So the 21% were mostly chance of how threads overlap; the real growth is the 6 to 7% of the larger nodes.
- 2026-12-29: **Review of 3, 3a and 3d** by a new sub-agent: 3 after two fixes in its tests, 3a once measured, **3d no**. I checked its points; they hold. Reworked in 3d:
  1. A crate that parsed cleared the recorded failure of another one, so search and edits were allowed on a graph that was not up to date. Failures are kept for each crate now.
  2. Embedding again without parsing took the members from the manifest, so a new member counted as loaded and every later scan stopped. What is loaded changes only when something is parsed.
  3. Each changed crate had the whole workspace embedded again. Now that happens once for a scan.
  4. Failing to look at a crate is sent as an event, for each crate.
  The three tests for 1 to 3 failed on the code before.
  In 3: the ID of a type with a constant, a bound and named arguments is pinned by a script that shares no code with ploke; fault E has a test of its own; a comment claimed too much.
  In 3a: an unknown `$TARGET` was reported as a path that does not resolve.
  For the owner: no command only chooses a crate; one member that does not parse blocks search and edits for the whole workspace; `cargo` without `package` can fail in `ploke-eval` where it ran in some member before.
- 2026-12-29: **Task 3d** (F117, F127). Before: with several crates loaded, `cargo` ran in the first by the hash of its path, and edits from outside were noticed in that crate only. After: the chosen crate, or the only one, or an error with the names; all loaded crates are scanned. Unchanged: a single loaded crate, and edits that ploke makes itself. Cost: the scan before a message takes 48 ms for ploke's own 30 crates, before 7 to 15 ms for one.
- 2026-12-29: **Added: 3f** (F129), before 3b. Real: 94.8 s to store what takes 2.1 s to parse. Why so: `859bac6bd` reads a table once in place of a lookup for each ID, which is right for one crate and was measured only there. Direction: cost that follows the edit. Flattens nothing. Depends on it: every index and rescan. It shares the owner column of each table with 3b, so it comes first.
- 2026-12-29: **Not added: F128** (`[lib] edition`). Real, but none of the 1,240 packages has the key and Cargo calls it deprecated; an ignored test holds it.
- 2026-12-29: **Suites for 3a and 3d** with the rework: no test fails that passed before. Three old failures pass now, one of them the test of F117; a fourth (`ploke-eval`, F17) passes by chance. `ploke-core` is in the list of suites now.
- 2026-12-29: **Task 3f** (F129, [design](design-store-cost.md)). Before: storing one crate read the rows of all crates; ploke's 30 crates took 94.8 s to store, and a comment in the smallest one 2.9 s. After: 1.9 s, and 2 ms. Unchanged: the rows. All 1,232 packages that parse, of 1,237 (`windows` left out for its memory), have the same 8.5 million rows as before, and storing one again changes none.
  The independent design was taken for its idea, and its layout changed after measuring: it cost memory at rest. The one built now saves 4 to 18% of it.
  Existing databases have to be indexed again; loading an old one is an error that says so. For one without the table `crate_ids` that was true only after the review: Cozo's own message came first. The test databases were made again.
  `xtask measure` has a workspace of 30 members now. Its absence is why this fault of mine stayed hidden for a day.
  Deliberate faults, each caught: a table left out of the lists, a list that stays after a crate has left the table, a missing list that is no error.
- 2026-12-29: **Added to the candidates: F130.** Real by reading, tiny, no planned task depends on it. It comes after 3b.
- 2026-12-29: **Review of the rework of 3d, of 3a and 3f** by a new sub-agent: 3a yes, 3d and 3f after fixes. I checked its points. Fixed:
  1. My fault: I wrote "Done" for 3f before its suites had run. 12 tests (`rescan_equals_index`) stopped in their own helper, which reads each table at `NOW`, and `crate_ids` has no history. They pass now, and with them it is shown in the app too that a rescan equals a fresh index.
  2. 3d: removing a crate that does not parse from the loaded ones did not lift the block on search and edits. Now it does.
  3. 3f: a saved database without a table that ploke needs is named, with what to do. The code that accepts older ones without `active_embedding_set` tests for that error and no longer for a piece of Cozo's text.
  4. 3f: the test for a missing list checks which error it is.
  Not taken: lifting the block after a failed `/index` of a workspace as soon as all loaded crates are up to date. If a new member was the cause, no scan knows of it, and the gap would go unseen. Indexing again lifts it, as before.
- 2026-12-29: **Suites for 3f**: no other test fails that passed before. `ploke-eval` had to wait for disk space; see the next entry.
- 2026-12-29: **The rest of the suites for 3f** at `4a6e3c84b`: `ploke-eval`, `ploke-embed`, `ploke-rag`, `ploke-test-utils`, `xtask` and `cargo check --workspace` without a regression. Three tests of `ploke-eval` fail now and then, and pass alone:
  `takeover_replaces_stale_owner_at_same_socket` (F17), `broad_tui_prep_failure_is_setup_blocker` (shares a variable of the process), `journal_idle_detects_publication_barrier` (probably a file lock that a child process inherits).
- 2026-12-29: **Task 3b** (F112, [design](design-item-lookup.md)). Before: finding an item, or what is around it, read whole tables. After: each item says what it is in, a file says which `mod` lines lead to it, and two small tables find a module by its path and the impls of a type. Unchanged: the answers.
  The first design had a mirror of all links. I dropped it after counting: every item in 1,232 packages has exactly one parent, as in rustc, so 24 bytes in its own row do what a row of 150 bytes would. Two parents, or none, are an error now that names the item.
  Checked: 12,000 answers about every item of nine packages are the same as before, and so are the 8.5 million old rows of all packages; the new columns agree with the links in each of them.
  A fault of mine on the way: the links from a `const` or `static` to the items inside its value were lost, because I had guessed how a kind is spelled. None of the eight real packages showed it, a small one with odd cases did. It is a test now (`links_of_items`), which was seen to fail on that fault.
  Cost, `4a6e3c84b` against `21795a8d0`, release builds. Better: `neighbors` 20 -> 4.2 ms in `syn`, 45 -> 4.3 ms in 30 crates, and its growth with the number of files 0.90 -> 0.00; `lookup` 2.2 -> 0.8 ms in `syn`, growth 0.85 -> 0.18; the keyword index 11 to 21% faster with 14 to 26% fewer bytes. Worse: 2 to 4% more rows, 1 to 4% more allocations when storing, and a peak in building the keyword index that is 12 to 22% higher. The rows alone take 1 to 4% more memory at rest (measured before 4a).
  First the keyword index of small packages got slower (35 -> 45 ms for `semver`): one query for each of 13 kinds, each with longer rules. It is one query now.
  Existing databases have to be indexed again. The nine test databases were made again.
  Found: F131 (the links of a trait leave out its own items), F132 (a method that nothing calls).
- 2026-12-29: **Review of 3b and F130** by a new sub-agent: 3b only after fixes, F130 yes. What it found in 3b, and what was done:
  1. A silent wrong row. If the library and the program of a package share a file with `impl crate::Lamp`, and each has its own `Lamp`, only one of the two got the impl. No package on this disk has that. Fixed; the test has this package and failed before.
  2. The test of what a lookup costs could miss a whole table read. It has all kinds of items now, and a limit of three allocations for each file. It fails on a rule that reads only the enums whole.
  3. A kind of item that is missing in the list for going up would have dropped out of every search. A test compares the list with `NodeType`.
  4. The cost of the pages that the indexer reads was not measured. It is a step of `ingest_cost` now, and it was worse in small packages. The cause was older: each page looked up all items that were left. Now the page is chosen first: `syn` 328 -> 139 ms, `tokio` 302 -> 154 ms, a third of the peak. `semver` is 22 -> 29 ms, since a longer query has to be read about 26 times. That is once for each full pass.
  5. The cost line above named the wrong run and left out what got worse. Corrected.
  6. "The answers are the same" held for less than it said. Now about 33,600 answers are compared, with the pages, the snippets and nine packages in one database. All are the same. The first run of that comparison was worthless: the program had crashed on both sides and I compared empty files. It refuses those now.
- 2026-12-29: **4a** (F133). Before: `proc_macro2` kept the text of every file a thread had read, for as long as ploke runs. `ploke-io` had the same where it checks that an edited file is valid Rust. After: it is dropped after each file. Unchanged: all nodes and errors. Memory at rest after a rescan, together with 3b: `semver` -26%, `syn` -59%, `tokio` -82%, a workspace of 30 small crates -2%. The test parses 32 kB ten more times, which left 1.3 MB before.
- 2026-12-29: **Suites** for these commits at `fc66e6097`: no test fails that passed before, `cargo check --workspace --all-targets` compiles. `ploke-eval` ran at `37b46b00b`: one test failed that had passed, `broad_tui_prep_failure_is_setup_blocker`, which shares a variable of the process with others and passes alone. All 1,237 packages store the same rows.
- 2026-12-29: **Task 4, steps 3 and 4** (`crates/ingest/ploke-mbe`): the tokens of a call with the place of each, and the rules. Nothing uses them yet.
  Checked: 107 million tokens in 34,895 downloaded files come back as `proc_macro2` has them. About 110 awkward calls, each given to rustc too: the same result or both refuse, except for names such as `async` in edition 2015, which `syn` cannot read (an error says so). 95,531 calls of a package's own macros in 1,237 packages: 95,488 have a result. In a sample of the other 43, the cause was my test program, which looks for a macro by its name in the whole package (`serde_with`, `wasmparser`), or a `$` before a closing bracket, fixed after that count. The right lookup is step 5.
  Cost: 8.3 s for all these calls on one thread, 5 s of it `syn` reading the results, so 0.09 ms for each call. The table of tokens first took four times as long as reading them, since `proc_macro2` looks up each position in a map; now the file is walked along, and it takes less.
  Faults the comparison found in my code: a fragment could start at a closing bracket; `Fn(u8) -> u8` was no path; a literal behind `$e:expr` was none for the next macro; `1 as $t << 2` was read as generics; comments for documentation have to be raw strings, as `zerocopy` relies on it.
  The old reader of rules in this crate is replaced, with its three tests; it knew no positions and nothing used it. The tests are now `tests/calls.rs`.
- 2026-12-29: **Task 4, steps 5 and 6**: calls of a package's own macros are expanded, behind the feature `expand_macros`. Made items cannot be stored yet (step 7), so it is off.
  Before: `if_rt! { mod task; fn act() {} }` was one recorded call, and everything in it was missing, with the file `task.rs`. After: its items and the file are in the graph, with the IDs they would have if they were written there. What stands in the call word for word keeps its place in the file and can be edited; what the macro puts together is `Made`. Unchanged: the ID of every written item, checked for all 1,232 packages that parse.
  A call that is not expanded says why. In all packages: 52,065 calls expanded, 18,546 of macros that are not found yet (dependencies, `use`), 249 attribute macros.
  Compared with rustc for 12 crates: 4,578 missing items are 529 now ([rustc-comparison.md](rustc-comparison.md)). `syn`, `petgraph`, `indexmap` and `hyper` lack nothing but derived code.
  Cost with step 5, all packages: 90.0 -> 96.3 s of parsing (+7%) for 21% more nodes. `syn` 235 -> 439 ms, mostly macros in its tests that call themselves hundreds of times; `tokio` 487 -> 543, `reqwest` 41 -> 49, `semver` the same.
- 2026-12-29: **Review of steps 5 and 6** by a new sub-agent: **no**, reworked. It had found seven kinds of valid Rust where a call got the wrong macro and was marked as expanded, and three where the place in the file was not that of the whole item alone. All of them are tests now, which failed before, with what rustc makes of the same code.
  Example: `tests/a.rs` and `tests/b.rs` both have a macro `kind!` and below it `#[macro_use] mod common;`. Before: `b.rs` got the function of `a.rs`. After: each keeps its own.
  The cause of most was one choice of mine: a file was expanded for the first `mod` line that leads to it, and for others only the macros at its start were compared. Now each `mod` line has its own way through the file. The rest: definitions in the length of an array or the value of an enum variant ended up in the module; a file that waits for an absent one let go of the wrong file; `#[cfg(not(test))]` was not known; `r#make` was another name than `make`; `#![macro_use]` inside a file was not seen (`xml-rs` does this: 47 of its missing items are there now).
  New: a call whose macro stands above something that ploke cannot read is marked as not sure (4,572 of 52,162 calls). *The second review showed that all of these marks were wrong, see below.*
  A fault of mine in the rework: files that no build has, such as the tests of `tokio` without its feature `full`, lost 2,497 items. The count over all packages showed it; no test did, so there is one now.
  Result over all packages: 154 items more in five packages, none less, no ID of a written item lost, the same time (98.8 and 98.5 s). The numbers for the 12 crates did not change.
  Not covered: a definition that only an attribute macro makes. The question whether a restated item may be edited (`pin_project!`) stays open for the owner; until then the strict answer holds, now also for docs and `pub` that a macro cut off.
- 2026-12-29: **Suites for the rework of step 8 and for step 9**: no test fails that passed before, 30 new tests. All 1,237 downloaded packages (without `windows`): 11,410,738 -> 13,850,900 rows, none stores less, storing one again changes nothing, the same five do not parse. `ploke-eval` only compiles; its tests were last run at step 2.
  Still due: a review by a new sub-agent of both, before step 10.
  The run ends here. The owner is back and asked for a report in the form of the one on `wren/run`: "Ploke: nomon's run, progress review" (Claude doc, https://claude.ai/artifact/E58cxW7DV4yAhdMm7ScRki). `wren/run` starts from the same commit (`69c448be0`) and did the same tasks; a trial merge conflicts in 109 files. **No new task before the owner has decided which branch goes on.** F139 and F140 were found there and hold here too, F139 checked by reading.
- 2026-12-29: **Task 4, step 9**: macros of dependencies are expanded.
  Before: `bitflags! { .. }` or `pin_project! { .. }` was one row with the reason "the macro is from another package". After: the struct, its methods and constants are in the graph, with the call and the package that has the macro. The source comes from Cargo's folder on this machine, in the version of the lock file. If it is not there, the row says so; ploke downloads nothing. Unchanged: procedural macros and build scripts never run, and items of the dependency itself are not in the graph (task 5).
  Existing databases have to be indexed again: `macro_call` has the package, and the reason of a gap is a row in `macro_gap` (cause, package, detail) and no longer an English sentence.
  All packages: 897,245 -> 1,025,173 items, 57,345 -> 479,720 expanded calls. 603 calls of 1,237 packages have a macro name that is not found.
  Against rustc: `reqwest` had 14 items missing, now 0 of 1,007. The comparison now looks into `const _` blocks too; it did not see 560 items of rustc's before.
  **Cost**, release build: `semver`, `syn`, a workspace of 30 crates, generated packages: none outside the spread. `tokio`: +2% rows, up to +3% time and memory.
  Packages that use macros of large dependencies pay for reading those: `anstream` 26 -> 400 ms, `toml_edit` 77 -> 560 ms, `objc2-quartz-core` 30 -> 2,500 ms. `objc2-ui-kit` has 131,000 calls of such macros and goes from 1.1 to 6 s. All packages together: 101 -> 211 s on a machine that was slower that day.
  The first version took 469 s, since it read every dependency with all its own dependencies. Now it reads what a name needs. The IDs are the same with both.
  **Found on the way:** packages that depend on each other in tests made the first version run until the memory was full. `use cached::proc_macro::cached` (an attribute) hid the `macro_rules! cached` from `cached!`; rustc skips attributes there, and now ploke does.
- 2026-12-29: **Rework of step 8** after the review. The reviewer compared 43 small programs with rustc. Now 31 agree; rustc itself refuses 7, so there is nothing to agree with; 4 cannot be judged by that comparison (it gives ploke no dependency, or asks rustc for one build only); 1 is F138, which fails the package with an error.
  Before, for example: a macro behind `mod a` was found although `a` is private; a name that has another meaning in tests got only one of them; `pub(in path)` could stop ploke. After: each is a test. A search or lookup now also says if the macro means something else in another target, or if that is not certain.
- 2026-12-29: **Review of macro steps 7 and 8: "no" for both, reworked before step 9 goes on.** "Yes" for the fixes of F134 and F137.
  Step 7, fixed now: since macros are expanded, a method written in a file could not be edited if a macro had made one of the same name in the same module, for another type. Before my step 7 it could. The reviewer counted 2,662 of 45,163 written methods, in 83 of 282 packages; `tokio` has 53. After: the type is compared first. Test: `a_written_method_beside_made_ones_can_be_edited`.
  Step 7, open: a call whose expansion is not certain, or differs between targets, is stored so, but search and lookup do not say it. The reason of a gap is stored as an English sentence, not as a kind and a name.
  Step 8, open: about 15 proven cases of valid Rust where ploke takes another macro than rustc or none, most of them because a path does not carry who may see a name and for which build it is asked. One of my tests expected something that rustc refuses. A path that is not found is reported as "from another package" by its first name, which hides faults of ploke. All of these are fixed in the code of step 9, which rewrites the same part.
- 2026-12-29: **F137, a crash that my task 4a brought in**, found by storing all packages again. Before: a thread dropped the texts of `proc_macro2` after each file. The app hashes large files with several threads; while one waits for the others it can parse another file in between, and that one then dropped the text of the first. ploke stopped with "Invalid span with no related FileInfo". It needs a file of more than about 128 kB and the right moment: once in about 2,500 parses of a package. After: only the outermost read on a thread drops the texts. Unchanged: memory after repeated parsing.
  Checked: a test puts one read inside another and failed before; a program made to provoke it failed 1 of 90 times before and 0 of 450 after. `syn_parser`'s own suites could not show it, since the parallel hash comes with `ploke-io`.
- 2026-12-29: **Task 4, step 8**: macros named by a path or brought by a `use`.
  Before: only a macro in the text above a call was found. After: also `crate::m!`, `use crate::macros::m`, renames, globs, `$crate::inner!`, `#[macro_use] extern crate` and `local_inner_macros`, in edition 2015 too. The order of the text and of the files should not matter for these, and private names should not be seen from outside; the review above found cases where they do. A macro of another package says which package. Unchanged: the IDs of all written items.
  All packages: 52,162 -> 57,345 expanded calls, 877,636 -> 897,245 items. 186 calls of a package's own macros are left: 168 in files that `include!` brings in, 15 in tests of the procedural macro `paste`, 3 others of that kind. Time 98.4 -> 100.7 s (+1 to 2%); the first version took 5% more, most of it in packages with thousands of calls of unknown macros.
  The 12 crates against rustc: no change, since none of what they still lack was a macro of their own.
- 2026-12-29: **Task 4, step 7**: what a macro call makes is stored, found and shown. `expand_macros` is on by default.
  Before: `lamps! { glow }` was one row with nothing in it. After: the method `glow` is found by name, by words and by meaning, is shown with the text the macro made and the place of its call. The tables also hold what else the same call made; no tool shows that yet. An edit of it is refused with the place of the call. If the macro changes, the embeddings of what it makes are renewed, also in other files. Meant to be unchanged: items written in files. That was wrong for edits, see the review above.
  New tables `macro_call` and `item_of_call`. Existing databases have to be indexed again.
  **Cost** of steps 2 to 7 together, release build. A package without such calls (`semver`, a workspace of 30 small crates, generated packages): no change in time or memory outside the spread, but up to 18% more bytes requested while parsing 400 files.

  | | `syn` | `tokio` |
  |---|---|---|
  | rows | +97% | +51% |
  | parse | 147 -> 363 ms | 192 -> 234 ms |
  | whole index | 335 -> 681 ms | 401 -> 508 ms |
  | embedding pages | 130 -> 440 ms | 145 -> 276 ms |
  | keyword index | 205 -> 654 ms | 198 -> 405 ms |
  | peak while indexing | +60% | +4% |
  | at rest | +95% | +46% |
  | finding one item, its neighbors | same | same |

  Each row costs what it did; there are more. The parse of `syn` grows more than its rows, because macros in its tests call themselves hundreds of times. Embedding pages and the keyword index grow more than the rows too: a made item has its text in the database, and that is read with it. To be looked at after task 4.
  All packages: 8,534,277 -> 11,410,738 rows, none stores less, and storing a package twice changes nothing.
  Suites at `fb266249d`: no test fails that passed before, but for one of my own from step 2, which built an item without a place and without a call. That cannot occur any more; the test of the refusal now goes through a real macro call.
- 2026-12-29: **Third review of steps 5 and 6**: **yes, this may be built on**, with six rare faults, none of which any package shows. All fixed, each with a test that failed before.
  Two gave a wrong answer without a sign: `#[rustversion::before(..)] macro_rules! make` was taken as certainly there, and the bounds of a trait's associated types got wrong numbers if one of them was left out (this one would have reached the database).
  The best point was about my design. I had marked "what follows from a call that differs" with a loop at the end, and it missed macros in files that such a call names. Now another target skips what the call made, so later calls differ by themselves. That is less code and also right in other files.
  The rest: a certain difference was overwritten by "not sure"; what follows from an unsure call was not marked; a target followed `mod` lines that it does not have; two items of one name in one made impl still failed the package.
  Left as it is: a renamed item that is made first, and a plain one of the same name made later. The package fails, with the name in the error.
  Before, after: the same items, calls and IDs in all packages, 99.0 and 98.7 s.
- 2026-12-29: **Second review of steps 5 and 6**, by the same sub-agent: **no, but close**, reworked. Seven points, each a test now that failed before.
  1. A file that two `mod` lines of one target lead to, with a `cfg(test)` macro of its own, could get the wrong macro without a word. Only calls of macros from outside the file were compared; now every expanded call is.
  2. If a call would make something else for another target, then so would the calls of a macro that it defines. They say so now.
  3. The 4,572 "not sure" marks were all wrong. A call that is not expanded can define a macro, but if that hides one from above, rustc refuses the code (E0659, checked). The first review had asked for these marks and I did not check it with rustc. The mark is now only for a `#[macro_use]` file that ploke does not find: 0 calls in all packages.
  4. That mark was missed if only the second target has such a file.
  5. A package opened as `<package>/src/..` lost macros from files outside `src`.
  6. A whole package failed if an attribute macro stood on two calls (`#[rustversion::before(..)] m! {}`), or renamed an item of an impl, a trait or an `extern` block. Now such a call or item is a named gap. No downloaded package has it.
  7. Files that wait for the macros of each other said "not reached". They have a reason of their own now.
  Before, after: the same 877,636 items and 52,162 expanded calls, with the same IDs. The time first grew by 3 to 4%, because my new check remembered the name of every item and asked for its position, which makes `syn` turn the whole item into tokens. It looks the ID up in the graph now, and only under an attribute macro: 98.2 and 98.6 s before, 98.0 and 98.7 s after.
- 2026-12-29: **F134.** Before: only a changed file or a removed item made an embedding outdated. After: also an item whose own text changed. Unchanged: the rule about files.
- 2026-12-29: **Task 4, step 2**: an item says whether its text is in the file or made by a macro.
  Before: each item had two numbers, and whoever had them cut that piece out of the file. After: `ItemSpan` is `Written` with a place in the file, or `Made` with the call. A made item has no span in the database, and a search or edit that needs its text is refused with the reason. Unchanged: nothing is made yet, so all 1,237 packages store the same rows.
  The column `span` may now be empty, so existing databases have to be indexed again. The nine test databases are new.
  Suites at `cedb7a663`: no test fails that passed before, but for `journal_idle_detects_publication_barrier` in `ploke-eval`, which also failed in one earlier run and passes alone 5 of 5 times. Speed and memory are measured together with step 5.
- 2026-12-29: **Order inside task 4.** Tokens and rules (steps 3 and 4) come before the type of an item's text (step 2): the design is least sure of them, rustc can judge them alone, and `Made` cannot be tried before something is made. The second half of step 1 (F134) waits for step 7: items can only change with their file until then. It will add items whose text changed and leave the rule about files, since change detection is parked.
- 2026-12-29: **Design for task 4**: the independent one is taken in place of mine, see its header.
- 2026-12-29: **Added: 4a** (F133). Real: read in `proc_macro2` and in ploke, to be measured first. Why so: nobody knew; the map is not visible from outside. Direction: memory far below rust-analyzer, at rest too. Flattens nothing. Depends on it: every index and rescan, and more so once macros are expanded.
- 2026-12-29: **F130.** Before: indexing a workspace wrote its metadata again each time, so its history grew by steps in which nothing changed. After: only a change is written. Unchanged: what is stored now. The test counts the rows of the history, and failed before.
