# The app from outside: four versions

Lane `app` of [the merge](MERGE.md). Checks type commands into the real app, with its services wired as at start-up and a stand-in for the embedding service, and ask what a user or a model would ask. No provider is called.

- Checks: [`tools/app-checks`](tools/app-checks). `D1` to `D15` are the 170 of the comparison of 2026-12-29 (151, and 19 for made items). `D16` to `D25` (91) are new.
  `D26` to `D36` (61) are what a user does in a day: files renamed, another branch, edits during indexing, cancel, moved folders.
- Results, one line for each check: [`results.tsv`](tools/app-checks/results.tsv).
- Those that need no save or second package are also ordinary tests: `crates/ploke-tui/tests/integration/made_items.rs` (11 tests, 6 ignored with the reason).

## After the join of `attrs`, `derives` and `tools`, 2026-12-30

323 of 327 are right on `d319bf73b`, twice the same. Wrong are the four of the section below: D4 (3 checks) and D28.3. D1.11 was not run.
Four checks are new, for the gap `BuiltIn` (D23). Three of D23 wanted the cause `Attribute`, and now also take the true one, `NotFound`; the attribute may
be written `#[rustversion::since]`. D15.12 and D15.4, a made item after an edit of its macro, are right.

## Lane `leftapp`, 2026-12-30

319 of 323 are right on `3b4b1335e`. Wrong: D4 (3 checks, needs a dependency for globs: none that does this is in `Cargo.lock`), and D28.3: a run during which a file is saved fails, see below. D18.2 is right since the repair of lane `vectors` is merged; it depended on chance before, and was run once here. D5.2 was changed: `/workspace update` beside an unloaded member is refused again (lane `strict`), so the check wants that (D5.8), and that the scan before the next message reads the edit. In `results.tsv`, the older versions have `-` for D26 to D36, which were not run there. D1.11 was not run again (its data is not in git) and is not counted.

Repaired, each with a test in the suites:

| Checks | Before | After |
|---|---|---|
| D10.1 | Each start and each run of the indexer added a row to `embedding_set`, each save one to `active_embedding_set`. The current row was the right one, so only the history grew | A row is written if it differs |
| D12 | Docs of files (`//!`, of every module and not only the root) and of impls were stored and not in the keyword index | Found by their words, shown with file and path, without the code. They have no vector |
| D30 | `/index pause`, `resume` and `cancel` did nothing. The sender for them was never kept | They work from the next batch on. A cancel is told with the number of items left |
| D28.5 | An edit or a second `/index` during a run started another one that embedded the same items (18 requests instead of 10) | One run at a time |
| D33, D36.2 | Word search answered `bm25 index not ready` until all vectors were made, and for good if the service failed | The keyword index is made first |
| D31.1 | A member added to the workspace was passed over without a word until `/workspace status` | Told once, at the next message |
| D34.5 | A save whose folder is gone was loaded as a success | A warning with the way out |

Found by reading, repaired with these: a paused run would have skipped items; a cancelled run counted as completed if an earlier run of the session had done enough items.

### Errors of before: two stay, one is told otherwise

| Before | Now | For the owner, on `wren/m-leftapp-owner` |
|---|---|---|
| The task that watches a run of the indexer panicked after 20 minutes, with `Test timed out without completion signal`. The run itself went on | The same limit. The user gets an error: `Indexing has no end after 20 minutes. The run itself goes on: ..`. The run keeps its turn, so the next `/index` waits for it | An error only if there was no progress for some minutes |
| A run that found fewer items than it counted at its start ended as cancelled, shown as `Indexing failed`. Only in the first run of a session, since the items of all runs were added up | Failed, in each run: `` N items were deleted while indexing ran; run `/index` again `` | Completed, with a note |
| A cancelled run was shown as `Indexing failed` | `Indexing cancelled`, with the number of items left | |

Repaired after that, from the list of what was left:

| Checks | Before | After |
|---|---|---|
| D33.3 | `code_item_lookup` and `code_item_edges` gave an item whole: 409,060 bytes for a table of 60,000 numbers | Cut at 32 KiB, as `read_file` is, at the end of a line. The last line says how much is shown and with which `start_line` `read_file` goes on. For an item that a macro made, that no file has the rest |
| D32.6 | A package that did not parse when it was indexed was not read by later messages, and nothing said so | The next message says it once, with the command |
| D31.4 | A deleted member repeated a parse error with the advice to run `cargo check` | Still an error at each message: the package is not there any more, and `/index` reads the workspace without it |
| D35.7 | `/index crate <name>` said `Internal state error` | No such crate is loaded, and there is no such folder |
| D36.1 | `Temporary stopgap; fix the underlying setup issue before the next release` | `Indexing failed: <cause>`. The old text is still in the log. The two tests that wanted its words want the cause now, one the whole message and one the file |
| D35.8 | The search tool without a package named a missing table | `No workspace is loaded.` (by the merge, not by this lane) |

### A panic in a task (F144)

A panic was planted in each place by a test. Nothing in the product makes one.

| Where | Before | After |
|---|---|---|
| Parse, store, or the rest of `/index` | No message, a progress bar without end | `Indexing failed: .. while reading <package>: <file>: <text>`. The rows stay, the next `/index` works |
| A run of the indexer, and an error of its first or last step | Only in the log, or not at all | `Indexing failed: <text>` |
| Any command | No command was taken any more until a restart | An error with the name of the command, and the next one is taken |
| A tool | The model waited until the limit of the tool | The tool has failed, with the text |
| The keyword index | Each later `/index` failed until a restart | This run fails, the next one makes it |
| The other 31 places where the app starts a task that nobody waits for | Nothing | An error that says what stopped (`spawn_told` in `ploke-tui/src/panics.rs`) |
| The hook for panics | Put the terminal back for a panic of any thread, and printed nothing | Only for the thread that runs the app, and prints it. Others go to the log |

Can still end without a message: the thread that watches files in `ploke-io` (the app does not start it), and the keyword service by a panic in a search: that search and the later ones fail with an error. An overflow of the stack ends the app, and no code can catch it. The long tasks, such as the manager of the language model, are told and not started again.

Left: `#![doc = include_str!(..)]` is not read, and docs of `use` items are stored and not searched.

## Merged at `2fe536c83`, 2026-12-30 02:12

253 of 261 are right, with two checks corrected and one message of the app repaired. As the checks were: 244.

| | start | nomon | wren | merged |
|---|---|---|---|---|
| ok | 95 | 151 | 138 | 253 |
| wrong | 166 | 110 | 123 | 8 |

**No check that is right in nomon's or Wren's version is wrong in merged.** One check looked like that, and was outdated:

- `D13.1` wanted all 30 functions with a type among the related items. 30 structs have it too and are shown now, and 48 is the limit. It wants 48 of these 60 now (21 functions and 27 structs). Wren's version shows 30, no structs, so it is wrong there now.
- `D23` "told" wants the name of the macro with its `!`. Before, "what they make" passed for the macro `make`. For an attribute macro it wants the attribute, since that is what is not expanded. No older version told anything, so their results stay.

Repaired: the message after indexing said "no `macro_rules!` with this name is in scope" and not which name (8 checks of D23). It names up to 3 macros for each reason: `gaps_note` in `ploke-tui/src/tools/macro_info.rs`.

### Items that search by meaning loses after an edit (D18.2)

New in merged, from lane `vectors`. The check is wrong in all versions, in nomon's for another reason: there, the unchanged item was found.
After the edit of a macro in `lamps_pkg`, the unchanged function `desk` of the package `other` is not found by its own code. In one run where it was looked at, the written function `written` could not be reached either. Lookup and word search find `desk`. `/workspace status` says `fresh`.
D18.2 depends on chance: wrong in 16 of 18 runs, right in the last full run. It counts as wrong.

Cause: an old vector now leaves the index (`step_without_items` in `ploke-db/src/multi_embedding/vector_index.rs`). Cozo removes its links and does not join the vectors that hung on it (`hnsw_remove_vec`, with the remark "this still has some probability of disconnecting the graph"). A search starts at one vector and follows links, so it never comes to a part that is cut off. In the same session, dropping and making the index again brought `desk` back each time (4 of 4).

Measured with Cozo alone, debug build, vectors of 64 numbers. Three edits, each replaces a third of the vectors:

| Vectors | Not found after the edits | With `keep_pruned_connections: true` | Time to make the index, without and with |
|---|---|---|---|
| 20, random, 10 times | 20 of 200 | 0 | 0.11 s, 0.17 s |
| 60, random, 10 times | 60 of 600 | 0 | 1.1 s, 3.1 s |
| 300, random | 0 of 300 | 0 | 3.3 s, 39 s |
| 300, in 10 groups | 142 of 300 | 0 | 2.3 s, 34 s |

Not repaired: that setting costs 12 to 15 times the time at 300 vectors, and nothing was measured with real embeddings or in a release build. The other way is to make the index again after vectors were removed. That is for lane `vectors`.

### Wrong in all versions

| Checks | Fault |
|---|---|
| D4, 3 checks | Members written with `**` in the middle, `?` or `[ab]`: indexing fails with an error. Needs a dependency for globs (asked before) |
| D10.1, 2 checks | Each `/index` adds a row to `embedding_set` (2 -> 3) |
| D12, 2 checks | Docs of a crate (`//!`) and of an `impl` are not found by word |
| D18.2 | Above |

The results below, and the two sections on faults, are of the earlier state.

## Results at the earlier state

| | start `69c448be0` | nomon `796c51eca` | wren `789265879` | merged `49b44c4f9` |
|---|---|---|---|---|
| ok | 95 | 151 | 139 | 151 |
| wrong | 166 | 110 | 122 | 110 |

Merged is at this commit nomon's version with lanes `review`, `links` and `types`, and gives the same result for each check. It gave the same at `7e044228e` (`review` only). Between repeated runs of one version no result changed.
The target for merged: the 44 checks that only Wren's version passes, the 56 that only nomon's passes, and the 95 that both pass. That is 195 ok; the other 66 are wrong in both.

A check of Wren's version or the start that needs a made item is `WRONG` there, since those versions do not store them.

## Run it again

In a worktree on the commit to be checked (`git switch --detach wren/merged`), as separate commands. `git` never goes into the same call as `cargo`.

```bash
bash docs/active/agents/2026-12-27_project-survey/tools/app-checks/put.sh .
```
```bash
cargo test --locked -p ploke-tui --no-run --test app_checks > /tmp/m-app-build-merged.log 2>&1; bash crates/ploke-tui/tests/run.sh merged; cp target/app-checks/merged.tsv /tmp/m-app-merged.tsv; cp target/app-checks/merged.log /tmp/m-app-merged.log
```
```bash
bash docs/active/agents/2026-12-27_project-survey/tools/app-checks/table.sh /tmp/m-app-start.tsv /tmp/m-app-nomon.tsv /tmp/m-app-wren.tsv /tmp/m-app-merged.tsv > /tmp/m-app-results.tsv
```

About a minute for the checks, and 5 to 35 s to build. `run.sh merged D17` runs only the tests with `D17`'s name in small letters (`d17`). What was seen for a check, right or wrong: `grep -a "RESULT | D17.2" /tmp/m-app-merged.log`.
If the `/tmp` files are gone, columns 2 to 4 of `results.tsv` have the results of the three fixed versions.
On an older version, run `put.sh` from a copy of the folder outside the checkout, and build with `CARGO_INCREMENTAL=0` to save disk.

`D1.11` needs a database that the start version saved, which is not in git: on `69c448be0`, run the test `save_load::old_make` once. It writes `tests/app_checks_data`. Without it, D1.11 is missing and `run.sh` names the test that did not end well.
`put.sh` leaves untracked files under `crates/ploke-tui/tests`; do not commit them.

## What both versions do wrong

Faults with a lane, in the order of what they cost a user:

| Checks | Fault | Lane |
|---|---|---|
| D15.4, D15.12, D17.4, D18.3, D19.3, D24.3 | Vectors of the old text of made items are still found. Wren's version has the repair for written items | `vectors` |
| D15.10, D16.3, D16.4, D17.1, D17.2, D22.5 | Made items after save and load. The load is what fails, as in D1.1; whether calls and gaps survive can only be seen after that | `save` |
| D1.6 | A damaged file stops the app from taking any command, without a message | `save` |
| D14.1, D18.4 | After `/workspace rm`: vector search fails until the next `/index`, and the keyword index still returns IDs of removed items | `save`, `vectors` |
| D13.0 | The app never shows related items: its search service looks at the empty database at start-up and turns them off for good | `related` |
| D20.4 to D20.6 | A struct or enum with the type in a field is not related | `related` |
| D5.2 to D5.6 | Status and update after a member was taken out, added or renamed | `save` |
| D10.1 | Each `/index` adds a row to `embedding_set` | `vectors` |
| D4 | Members written with `**` in the middle, `?` or `[ab]` | none, needs a dependency for globs (asked before) |
| D11, D12 | A missing module file is not told; docs of a crate and of an `impl` are not searched | `items` |

## Faults that no lane has

1. **An edit of a macro in another package is not seen** (D18.2, D18.5, D19.2). `house` calls `lamps_pkg::lamp!`, and the macro is edited in `lamps_pkg`. A rescan parses only packages whose own files changed, so `house` keeps the old items, and lookup shows code that rustc no longer makes. `/workspace status` says `fresh`.
   This is so when both packages are loaded, and when `lamps_pkg` is only a path dependency. `/index` repairs it.
   Smallest case: `an_edit_of_the_macro_of_a_path_dependency_is_seen`. Place: `inputs` in `syn_parser/src/discovery/mod.rs:229` ("Everything the parse reads") has the manifests, `build.rs` and the source files of the package, and since macros of dependencies are read that is no longer everything. `is_crate_current` in `ploke-db/src/store_crate.rs` compares the hash of these.
   By reading, not tested: `Cargo.lock` is not among them either, so a new version of a dependency is not seen.
2. **Nothing tells the user or the model that a call made nothing** (D21.1, D21.2, all of D23). The graph stores the cause for each of the ten kinds of gap that were tried, and no code of the app reads `macro_gap`. An edit that makes a macro no longer fit its calls removes every item it made; the app says `Indexing Succeeded`, and a lookup says `No code item named desk found`.
   Smallest case: `the_user_is_told_of_a_call_that_makes_nothing`. Places: `index_workspace` in `ploke-tui/src/app_state/handlers/indexing.rs` and `scan_for_change_target` in `app_state/database.rs`, which pass on `skipped_targets` and nothing of macros; the error of `code_item_lookup`. Lane `tools` answers questions about gaps, which helps only someone who asks.
3. **After `/index start` of a second package, search still finds items of the first** (D22.7, D22.8), which is no longer open and whose files the app refuses to read. Vector search finds its written items in all three versions. Word search finds its made items in nomon's and merged: their text comes from the database, not from the file, so nothing refuses it.
   Smallest case: `d22_two_packages_in_one_session`: index one package, `/index start <folder of another>`, search for the code of a function of the first. The rows of the first package stay in the database (seen: its functions are still in the table `function`). Places: `index_workspace` in `ploke-tui/src/app_state/handlers/indexing.rs`, which leaves them there, and `read_all_snippets` in `ploke-embed/src/indexer/mod.rs`, which feeds all of them to the keyword index.
   Wren's version only refuses to save such a database (D22.2). Whether the rows should go, or search should be limited to what is open, is a choice for whoever takes it.
