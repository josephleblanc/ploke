# Work order for Wren

**Active since 2026-12-29.** Branch `wren/run`, machine `ploke-agent`. The owner asked for the same task set as [RUN.md](RUN.md), done with sub-agents that have their own machines, to compare the two ways of working later.

Read [RUN.md](RUN.md) as well as this file at the start of every session, after every context summary, and before choosing a task. Its direction, queue, checks, "for each task", stop conditions and limits hold here.
This file adds what differs. Where RUN.md says branch `nomon/pipeline-tests`, read `wren/run`.

## Ground rules of the comparison

- Start: `69c448be0`, where that work order began. Do not pull, merge or read `origin/nomon/*` from here on.
- Known to me before the start, so not independent: the summary of nomon's design for task 2 (rules by type, real values in place of counts, a small crate for tables), its log up to `e562981f0`, and findings F111 to F116.
  Designs are therefore proposed by sub-agents that have seen none of it. A finding of nomon's is used only once it is found or proved here.
- Record for each task: start and end, sub-agents used, what was tried and dropped, rework.

## From the owner, sharper than in RUN.md

- What was wrong with the first unattended run was a poor solution, not that work was chosen without asking. Too much caution is a fault too: the list should grow.
- A design that limits later improvement is bad even if it is fast.
- Do not flatten details to make a decision easy. Functions, structs and methods differ.
- Understand a flaky test; do not let it lie. Before changing an old test's expectation, find out why it was written.
- Tests share read-only databases; do not make one per test, and make no embeddings per test.
- New reading or writing of files in the pipeline: show the tradeoff.
- **Type IDs may change (2026-12-29):** "Finding a fix for the typed ids is fine, I'll allow changing those ids to address those problems this time. I think as long as the issues are effectively address tweaking the id is fine in this case."
  This is about type IDs and the problems in [the review](review-type-ids.md), this time. How node IDs are made and how changes are found stay parked.
- Reports: give the total for one action of a user first, then the parts. Before and after, not the present state. Plain, exact words. No praise and no apology.

## Orchestration

- I plan, brief, review, merge and look after the machines. Sub-agents build and test.
- **Parallel only where the parts do not depend on each other**, and each file has one owner at a time. At most 4 sub-agents that build at once, until `vwt stats` shows room for more.
- A sub-agent that changes code commits on a branch `wren/<task>-<part>` in its own worktree and does not push. I read the whole diff, run the affected suites on the merged result, and merge.
- Each brief says: goal, what is known, files owned, exact test command, what counts as done, and the rules of RUN.md that apply. For a design, the problem without my solution.
- Warm the build cache after a merge that changes a crate many others use (skill `build-machines`). Test databases are made on the base machine, so every copy has them.
- After every two tasks, a new sub-agent reviews the diff, as RUN.md says.
- Push `wren/run` after each merged part.

## State

| Task | State |
|---|---|
| 0 Test data on the base machine, baseline of the suites | done: [baseline](test-baseline-wren.md), 1,426 passed, 27 failed, all with a known cause |
| 1 Measure | [design](design-measuring-wren.md) chosen: a driver outside the measured commits, counts at the borders to Cozo and the file system. Steps 1 and 2 merged: `cargo xtask perf compare <A> <B> --counts` shows what indexing and a one-line edit cost in two commits. Steps 3 to 7 under way |
| 2 Tests along the pipeline | [design](design-test-coverage-wren.md) chosen: rules by field type. P0a merged (structs in full, corruption test, hash rule). P0b merged: crate `ploke-test-tables`, a test that names every item without a row (none left), and every enum variant occurs in a fixture. Parts C and B merged: structs, enums, unions, methods, impls and associated items in full. A, D, E merged: every table is complete. F (relations) and I (merging, both editions) under way, then H, J, G, K |
| 3 Typed type IDs | [review](review-type-ids.md) proved by tests (`type_meaning.rs`, `type_facts.rs`); [design](design-type-ids-wren.md) chosen, 7 steps. Step 1 merged, with the fixes for 3.3, 3.5, 3.7, 3.11 and names like `f16`. Missing rows of generic parameters merged. Steps 2 and 3 merged (associated types; paths and arguments). Step 4 under way, then 5 and 6 side by side, then 7; the default flag last |
| 4 Macro expansion | [plan](design-macros-wren.md) made, corrects the design of 2026-12-28. S2 merged: `compare-rustc` names a cause for each of 5,960 missing items. M1 to M6 merged: `ploke-mbe` expands `macro_rules!` as rustc does, not yet used by ploke. M7 (built-in derives) can start when a place is free; the rest waits for task 3 steps 5 and 6 |

## Log

- 2026-12-29 08:54: Branch made from `69c448be0`, with one commit of mine on where builds run. Three sub-agents started: design for task 1, design for task 2, review for task 3. They only read, and depend on nothing of each other.
- 2026-12-29 09:02: Review of the type IDs and design of the tests are in (8 minutes each, side by side). I checked in the source: the ID collision of function types (review 3.1), `Self` skipping the type parameters (3.3),
  the lost `!` of `impl !Trait`, the missing uses for defaults (3.5) and the skipped fields of the derive. All are there as described. Not run yet.
- Decision, task 2: rules by field type, as designed. It won over a snapshot of the graph (values made by the tool), directives in the fixtures (a field nobody names stays silent), the present match on names with an error at the end
  (needs an arm per field and node again), and rustdoc (conflicts with values written by hand). The designer had not seen nomon's design; I knew its summary.
- Decision, task 3: where two different types get one ID, what goes into the hash was parked. The owner has since allowed changing it (see above), so it will be fixed properly.
- Order: tasks 2 and 3 both change `syn_parser`. Production code belongs to task 3, tests and the derive to task 2, except for the marks on the node structs.
- 2026-12-29: Design for task 1 is in (12 minutes). Decision: the driver outside the commits. It won over measuring code inside each commit (cannot show an old regression, and a change of the tool looks like a change of ploke), criterion benches (time only),
  and counters written into ploke (about 180 direct calls of the database would be missed in silence). The patched copy of Cozo belongs to the driver only; ploke's own dependencies do not change. rust-analyzer is not installed, so the comparison with it waits for the owner.
- Three builders start: task 1 steps 1 and 2; task 2 part P0a; task 3 failing tests. They own different files.
- 2026-12-29, my proposal for the type IDs, written before the independent one came back:
  - A type node stays "this written type inside this scope", so two equal types in one signature still share a node. The scope and the file stay in the ID.
  - The ID is made from the node's own content by one constructor per node kind. It takes the payload and returns the node with its typed ID; nobody can pass a kind and a payload that differ, and nothing refines afterwards.
  - Each payload writes itself into the hash with a fixed kind byte, and for each field a label and a length. It takes itself apart without `..`, so a new field does not compile until it is hashed. Not the derived `Hash`.
  - The nodes gain what they lack: arguments per path segment as lifetime, type, const or named associated item; parenthesized arguments with their return; bounds with `?`, `for<..>` and lifetimes; variadics.
  - An ID that exists with a different payload is then an internal error, since only a fault in the encoding can cause it.
  - Losing alternative: an ID for each written place (owner, slot, path inside the type). It cannot collide at all, but makes a row for every occurrence, and an inserted parameter would move the IDs of those after it.
- 2026-12-29: All five type graph databases made on the base machine. Baseline of the suites with data started.
- Decision, task 3: the independent design for type IDs. Same core as mine (content of the node, labelled, plus scope; one constructor; no derived `Hash`). Better than mine: only the scope besides the content, since it already holds namespace and file;
  a typed scope, which also fixes a collision that the review missed (`U` of two associated types in one trait); a derived encoder without a way to skip a field; the conflict error at the file's border;
  and a test that prints each node back to tokens and compares with the source. It lost to neither an ID per written place (an inserted parameter moves all later IDs, and lost parts stay hidden) nor a hash of the text (hashes one thing, stores another).
- 2026-12-29: Baseline merged. `ploke-db` went from 72 failures to 2 with the databases present. Two notes: a plain `cargo test -p ploke-tui` runs tests that would call a live model if a key were there (`live_api_tests` is a default feature), and F19 hides about 130 `xtask` tests.
- Proof of the type ID defects merged: 57 tests, 47 of them ignored with the finding they show, each seen to fail. Nearly all claims hold in both visitors. Corrected: `A<u8>::C` is no valid Rust in stable, and `Self` in a trait has no node to link to.
  New: `dyn Tr<X = u8, Y = u16>` and `dyn Tr<Y = u8, X = u16>` share an ID; `T: ::parts::Tr` is unlinked in edition 2021 too; the const argument in `A<N>` is stored as a type.
- Added, small: F19, the two help tests of `xtask`. Real (tests hidden without a word), an oversight, nothing depends on it.
- 2026-12-29 09:22: Check. Four builders at work (measure; field checks; type IDs step 1; links and uses), none stuck. Design work for task 4 started beside them, since it only reads.
- 2026-12-29: Plan for task 4 is in. It found faults in the older design by reading: items whose module is not in the same small graph would be dropped with a warning, repeated impls from two calls would share an ID, and the rule for editable items would refuse tokio's `cfg_*!` wrappers.
  Decision: ploke's own flat tokens, stored as text and lexed again when expanded. `proc_macro2` tokens cannot leave their thread, and expanding to text loses the grouping around fragments. The bridge to `syn` by filler positions is unproved; its first test must prove it.
- Questions for the owner, collected and not blocking the steps under way (background and recommendation in section 10 of the plan): running `cargo metadata --offline --locked` while indexing; one version with two feature sets; macros of the standard library;
  numbers for repeated items made by calls; compiler-internal impls; a call that may hide a module; when a build script's result counts as current.
- 2026-12-29: P0a merged after reading it. `syn_parser`: 602 to 621 passed, the same 20 failures. The derive went from about 1,200 lines to 190. A field without a rule does not compile; `grep -rn 'expected(todo' crates/ingest/syn_parser/src` lists what is not compared by value yet.
  Kept in mind: `checked_by = TypeSlots` names the test that checks types, and does not prove that it has a case for each row. An item with an active `cfg_attr` is hashed with the attributes it stands for.
- Orchestration: starting several sub-agents in one step can fail, because the hook that gives each a worktree changes the call after the permission check. `isolation: worktree` written into the call avoids it.
- 2026-12-29 09:49: Fault in `vwt`, found by a warning about clocks and fixed (`45aedb6` in `~/src/vwt`): uploaded files kept their local time, so a worktree older than the base machine's last build looked already built, and tests could run other code without a word. It hit two sub-agents at their start: S2, which was told to repeat its first runs, and M1 to M3, which saw a compile error and built everything again before its test runs. The other machines were copied while the base machine held the same code or older code.
- 2026-12-29: Type IDs step 1 merged after reading it. On 935 packages no node ID, tracking hash or resolved link changed; types that differ no longer share an ID where the node can tell them apart (first case found in real code: `fn() -> T` and `fn(T)` in one struct of `loom`). Parsing speed is the same, and `typenum` went from 875 to 360 ms, since each new type no longer scans the whole list.
- Link fixes merged: 1,171 more types linked on the same packages, none lost, two corrected (`Self` in `impl<D> Dims for D` pointed to `enum D`).
- Added: rows for generic parameters of traits, methods, aliases and associated types (real: links point at missing rows; under way). To look at later: type nodes of pruned items stay in the merged graph, about 850,000 of 2.1 million over all packages; dead code for edition 2015 (`normalize_rewritten_graph`).
- Existing databases, also those of a user, have to be made again after this merge, since all type IDs changed.
- 2026-12-29 09:54: S2 merged after reading it. Of 13,595 items that rustc sees in the 12 crates, ploke lacks 5,960: 4,157 from the crates' own macros, 1,253 from built-in derives, 455 behind a `cfg` of a build script (450 in `rustix`), 77 internal to the compiler, 14 from another package's macro, 3 from the standard library's, 1 in a file that a build script writes.
  So the crates' own macros and the built-in derives are 91% of the gap, and other packages' macros matter little for these 12 crates (they do for others: 19,339 calls over all packages). Before impls from macros are stored, `ImplNode` must hold the `!` (type IDs step 6).
- Added: type nodes that no item uses, and file texts that stay in memory. Both real (850,000 of 2.1 million type nodes; `invalidate_current_thread_spans` is never called), and both grow with the crate. Under way.
- 2026-12-29 10:04: M1 to M3 merged after reading them. The open question of the macro plan is settled: positions by filler hold, for 1.78 million items in 26,407 files with the same bytes as `syn` gives. The new rule reader reads 6,914 of 6,918 macros in 1,034 packages (old: 6,846); the other 4 have no rules.
  For S1: clear the span map only where no caller holds positions, or the caller's become wrong without a word.
- 2026-12-29 10:12: P0b merged after reading it. `every_row_is_as_expected` checks all rows of all tables, and an item of `fixture_nodes` or `fixture_types` without a row must stand in a list that only gets shorter: 234 items, 0 of them structs. No old test was lost, the 16 new ones were seen to fail on a fault. The feature `typed_type_graph` of `syn_parser` switches only its own tests, so the crate changes no normal build.
- Candidate: two `mod inner {}` in different const or static blocks of one module are valid Rust, but ploke rejects the whole package (`ModuleTreeDuplicateDefnPath`). First count how many real packages it hits.
- Six sub-agents at once is more than the four I had set. Build machines were seen at half their speed, so no more start until places are free.
- 2026-12-29 10:12: Measuring steps 1 and 2 merged after reading them. One driver is built against each commit, with counters in a patched copy of Cozo that lives in `~/.cache/ploke-perf` only; no dependency of ploke changed. It shows known changes as expected: `2b7c5b301` takes the scripts of one edit in petgraph from 55,107 to 65. 29 known numbers are checked after each build of the driver.
- Candidate, seen by the counters: a rescan after one edit opens `Cargo.toml` 25 times in semver and 175 times in petgraph.
- Not shown by the tool yet: time, peak memory, and which part of ploke the work belongs to (steps 3 to 10).
- 2026-12-29 10:16: Suites on the merged `b1a0a7b21` (type IDs step 1, link fixes, S2, M1 to M3): syn_parser 653 passed, 20 failed; ploke-transform 39, 0; ploke-db 236, 2; ploke-tui 467, 3; ploke-rag typed 44, 9; xtask 195, 3; ploke-mbe 50, 0. All failures are the known ones, `cargo check --workspace --all-targets` passes. Pushed up to that commit. P0b and the measuring tool, merged after it, are being tested now.
- 2026-12-29 10:23: Rows of generic parameters merged after reading them. Before, 58 of 62 downloaded packages had links or type uses that named an ID without a row (11,604 in all, only parameters of traits, methods, aliases and associated types); now none, checked over every ID column of every table (`named_ids.rs`). At most 1.5% more rows, storing time the same. In the same branch: the limit on related items in a search now counts items that can be shown; before, 33 of 48 came back on average.
- Next in the queue, both seen in this work: (1) finding related types takes 1.5 to 3 s for a search with 12 hits in a release build; (2) `is_const_generic_alias` asks whether the name starts with "ConstGeneric", and can now ask for the row. Also to prove: related items without an embedding are dropped, even in keyword search.
- Order for free places: search speed with (2), measuring steps 3 to 10, tables A, D, E.
- 2026-12-29 10:34: Test tables C and B merged after reading them. 69 rows more, each change of each value is seen to be reported, IDs of fields, variants and generic parameters are made again from the row. One wrong value in the parser, marked as a known fault: `ParamData.is_mutable` is true for `&mut self` and false for `self: &mut Self`, which means the same. **Question for the owner:** what should this flag say?
- Turned down: `mod` of one name in two const or static blocks. It hits none of 938 packages.
- The suites of `eaf687525` showed that two merged branches did not compile together (roles of type uses, `d42239d45`). Since then I compile the tests on the base machine right after each merge.
- 2026-12-29 10:37: Suites of `d42239d45` (P0b, measuring tool, rows of generic parameters, search limit): no new failure, no test gone; ploke-db 240 passed, 2 failed; ploke-rag 45, 9; ploke-tui 468, 3; ploke-transform 39, 0; syn_parser (on `eaf687525`, unchanged since) 667, 20. Pushed up to that commit. Tables C and B are being tested now, with the tests of `xtask`.
- The base machine had 2.2 GB of disk left after builds of several versions (17 GB in `target/debug`). Cleaned and built again. After about three merges in widely used crates, clean first.
- 2026-12-29 10:43: Tables C and B pushed: syn_parser 675 passed, 20 failed; ploke-db 240, 2; ploke-transform 39, 0; xtask 195, 3; nothing new among the failures. The times in this log had been guessed, up to 21 minutes off. They are now those of the commits that wrote them.
- 2026-12-29 10:51: M4 to M6 merged after reading them. Over the sources of 1,034 packages: 73,529 calls of a package's own macros gave 198,264 items without a failure, in seconds. Against rustc's lists for the pinned crates: all of `indexmap` (216), `itertools` (470) and `petgraph` (576), and 2,048 of 2,059 in `syn`; the other 11 need `cfg` to choose between two macros of one name. The cases from rustc are saved with the command that made them.
  For S6: the output has no limit in size, only in depth, as in rustc. ploke may read code that nobody ever compiled, so it needs a limit with a clear error.
- 2026-12-29 11:24: Unused type nodes merged after reading it (first half of that task; file texts in memory follow). One cause: pruning a file that no target uses left its types, 848,114 of 2,142,759 over 935 packages. A type now goes with the item whose names it sees. `type_usage.rs` follows every type from the items, and a new field that holds a type does not compile until it is listed.
- Check at 11:22: type IDs steps 2 and 3 and the type search are committed on their branches, reports to come; measuring steps 3 to 7 under way.
- 2026-12-29 11:34: Type IDs steps 2 and 3 merged after reading them; five places in other branches had to follow. `A<3>` and `A<4>`, `Iterator<Item = T>` and `Iterator<T>`, `::a::B` and `a::B` are now different types, and every argument is stored with its place. Node IDs and hashes are the same on all 935 packages, 104 more types are linked.
  The layout of section 6 of the design lost when it was measured (typenum: file 32% larger, storing more than 50% slower). The one chosen costs 0 to 7.4% in size and 1 to 10% in storing time; `serde_core` and `typenum` are at the limit that I had set.
  `type_round_trip.rs` prints 2.2 million types of the packages back and compares them with the source. Still lost, by cause: `?Sized` 9,203, parameter names of function pointers 4,714, `dyn Tr + 'a` 2,103, `for<'a>` 549, macro brackets 150, `use<>` 18, `...` 6, parentheses around a bound 1. Steps 4 and 5 take most of them.
  One call of that sub-agent was not routed and ran on this machine for 14 minutes. It deleted what it had made; I checked that nothing else is gone.
- Databases have to be made again after this merge, since the schema changed.
- 2026-12-29 11:37: Dropping file texts merged after reading it. `proc_macro2` kept the text of every parsed file for as long as its thread lived. 22 large packages parsed 8 times in one process: resting memory 1,377 to 1,395 MB before, 64 to 108 MB after; time 75 to 84 s before, 51 to 54 s after. `syn::Error` can carry a position out, so errors are converted inside.
  Both halves of this task together, in a release build: tokio stores 25,531 rows and not 71,750 (157 to 81 ms), rustix 3,683 and not 31,072 (57 to 15 ms), syn 46,755 and not 59,785 (165 to 142 ms). The rows gone are types of files that no target uses.
- Candidate: `ploke-io/src/read.rs::parse_tokens_from_str` and `insert_rust_item.rs` in `ploke-tui` also parse on threads that live on, and never clear the text. Small, same rule.
- Two sub-agents ran builds on this machine by mistake, both through a script file: the hook looks only for a build tool in the command. Suggestion for the owner: a line on this in AGENTS.md, or a check in `vwt`.
- 2026-12-29 11:46: Search for related types read, not merged yet. 12 hits, release build: itertools 2.0 s to 9 ms, petgraph 3.7 s to 11 to 25 ms, ash 18 to 24 s to 52 to 81 ms (it finds 6,200 items). 1,753 sampled searches gave the same results. It needs four tables that hold links in the reverse order, as Cozo's own indexes give wrong rows on tables that keep history. The price is 19 to 41% more rows, and ash stores in 1.6 s and not 1.0 s. Sent back to look for a cheaper layout, and to follow the type ID merge, with which it conflicts.
  In the same branch: const generic aliases are told by their parameter, and related items are shown without an embedding too (an oversight of 2026-05-14, proved from history).
- 2026-12-29 11:59: Suites of `f73db2b80` (type IDs steps 2 and 3): 19 tests that were ignored for known faults now pass, none is gone, two new failures. Both were gaps in tests that met in the merge: the test that changes every value did not know the bounds of associated types, and no stored fixture had `Fn(A) -> B`, `Tr<X = A>` or `Tr<X: B>`. Fixed. I should have run the tests of the lists after the merge, and not only compiled them; from now on I do.
- 2026-12-29 12:07: Test tables A, D and E merged, after comparing a sample of rows with the source and reading the changes to the comparison code. All tables are complete: no item of the three fixtures is without a row, and no field has a `todo` mark. Rows: functions 21 to 52, traits 20 to 30, aliases 0 to 39, consts 9 to 12, statics 3 to 9, macros 0 to 8, imports 40 to 60, modules 20 to 111. A module's row now names its items and imports in order, where it had their number. `syn_parser` on the merge: the 20 known failures.
  Faults found and marked, not repaired: `use std::fmt::{self as format}` keeps `self` in its path and is not marked as a self import (a repair can change the ID of the import: owner); a macro call in an `extern` block lacks the condition of the block (small, after the work on bounds, same files). Also for the owner: the IDs of the generic parameters of an alias leave out the alias's own conditions, unlike those of other items.
- 2026-12-29 12:09: Suites of `d15108b29`, passed/failed: syn_parser 701/20, ploke-transform 39/0, ploke-db 244/2, ploke-rag 45/9, ploke-tui 468/3, xtask 195/3. No test gone, no new failure. Pushed: type IDs steps 2 and 3, dropping file texts.
- 2026-12-29 12:23: Half-hourly check. Measuring steps 3 and 4 are committed on `wren/1-measure-2`; relations (part F) are committed on `wren/2-relations-merging` and read. Nothing merged.
- **Task added: indexing asks for each batch of items to embed as if it were the first** (found by the growth measurement). `IndexerTask::next_batch` calls `get_rel_with_cursor` for each batch and kind of item. That query reads all links, all embeddings stored so far and all items of the kind, and the cursor is compared as text (`to_string(id) > to_string($cursor)`), so it cannot start there. Cost: batches times graph, so it grows with the square of the crate. The five questions: 1 real, in the code and in a measurement; 2 the cursor was added so that items that fail are not asked for again, which has to stay; 3 speed is a goal; 4 flattens nothing; 5 indexing and the re-embedding after an edit. Starts when a place is free. First idea, to be compared with others: read the wanted IDs and their files once, then fetch the data in batches by ID.
  Beside it: `get_unembed_rel`, now used only by tests, reads items without `@ 'NOW'`, so it also returns deleted ones.
