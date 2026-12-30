# Work order: one branch from two

**Active since 2026-12-29 23:50 UTC. No end time since 2026-12-30 02:00 UTC** (the owner: "keep working until I come back to stop you and the sub-agents"). The owner, 2026-12-29: merge the branches of nomon and Wren, test all three versions, above all where both changed the same thing,
and "have the test data for correctness and performance to justify" that the result is the best of both. Work that does not depend on the merge goes on beside it.

Read this file, [RUN.md](RUN.md) from "Direction" to "Settled" (its rules hold; the queue does not), and `AGENTS.md`. The comparison behind the choices: nomon's version stores items made by macros, stores crates and answers lookups at a cost that
does not grow; Wren's has exact type links, safe saving, no outdated vectors, and search ready sooner.

## Versions

| Name | Commit | What |
|---|---|---|
| start | `69c448be0` | where both runs began |
| nomon | `796c51eca` | final, `origin/nomon/pipeline-tests` |
| wren | `789265879` | final code, `origin/wren/run` |
| merged | branch `wren/merged` | starts at nomon's; every lane below lands here |

`nomon/*` and `wren/run` are never changed. All commits are in this repository: read the other version with `git show wren/run:<path>` and `git log 69c448be0..wren/run -- <path>`.

## Rules for every lane

1. Your worktree starts at `wren/merged`. Make a branch `wren/m-<lane>`, commit in small parts, do not push. The orchestrator merges.
2. **Carry over what the commit is for, not its lines.** nomon's structure stays. Where both solved the same thing, take the better one, say why in the commit message, and leave no second way of doing it. A plain `cherry-pick` is right only if the surroundings are the same.
3. Touch only files of your lane. If you need a change elsewhere, make the smallest one and name it in the report; if it is more than a few lines, ask in the report.
4. A failing test first. Bring the other branch's test for each repair, adapted to the helpers that are here. Never weaken a test, a check or an error. The tests of both sides have to pass for what you touch.
5. IDs of written nodes do not change. Type IDs may change only where two different types share one. New tables or columns are fine; say so in the report, since databases have to be made again.
6. When done: `git merge wren/merged` into your branch, solve conflicts, run the suites of the crates you touched, and list each failure that is not in the baseline. The baseline is 42 failures that both branches have; most lack a model key or a checkout of `serde` or `axum`.
7. No `ploke-eval`, no live model calls, no new dependencies, no build script or procedural macro is ever run by ploke, nothing deleted that you did not make. No sub-agents of your own.
8. **Size:** no time limit. Hand back small finished parts: compiled, and with the suites run that they touch. If a part turns out large, hand back what is finished and describe the rest. Run commands that do not depend on each other at the same time in one tool call; limit a test run to what you changed while you work, and run whole suites once at the end. A checking script should take about a minute unless the answer needs more.
9. Builds: `cargo` runs on a build machine by itself ("Where builds run" in `AGENTS.md`). Call `cargo` directly in the command, never through a script or a variable; `git` in a call of its own. One crate per command hits the warm cache: `cargo test --locked -p <crate> <filter>`. Release builds only to measure. Logs under `/tmp/m-<lane>-*`. No `python3`, `jq` or `node` here; `perl`, `awk`, `rg` are.
10. Names have at most three parts (`AGENTS.md`). Plain English in comments and commits. End each commit message with:
    `Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>` and `Claude-Session: https://claude.ai/code/session_017rkJH2egNMVFArxQgsmQ65`.
11. **Report, at most 300 words:** branch and commits; before, after, unchanged with one small example; tests added and suites run with counts; changed tables or IDs; what is left; anything the owner has to decide. Longer material goes into a file in this folder, named `merge-<lane>.md`, only if someone will need it.
12. **Design first** (added 2026-12-30, after the call graph was built without it). For new tables, a new pass or a new way of looking things up, "Before building anything beyond a small fix" in `RUN.md` holds: two real alternatives and why they lose, how rustc and rust-analyzer do it with file and function, and a design by an agent that does not know yours. This stands in the design document before the code. The orchestrator does not merge such a part without it.
13. **A marked gap is not a success** (the owner, 2026-12-30: "the incentives of making unresolved stuff pass"). Results are reported as resolved, open and missed, never added together. Open cases are ranked by how many functions they keep from being cleared. A design that can only mark a thing loses against one that can resolve it later. An open answer has another type than a complete one.

## Lanes

**Carry over (C):** each owns its files until it hands back.

| Lane | What | Owns |
|---|---|---|
| `save` | Saving, loading and the commands that do nothing; refusing old formats; then the faults both versions have there | `ploke-tui/src/app_state`, `ploke-tui/src/app/commands`, saving and loading in `ploke-db/src/database.rs` |
| `vectors` | Vectors of old text leave the index; items with equal text; collecting items and the keyword index in one query | `ploke-embed`, `ploke-db/src/{multi_embedding,bm25_index}` |
| `types` | Exact types: what is read, kept and identified | `syn_parser/src/parser/{type_nodes,types.rs,nodes/ids}`, `visitor/type_processing*` |
| `items` | Words before `fn`, methods without a body, syntax that cannot be read is told | `syn_parser/src/parser/{nodes,graph}`, `visitor/{code_visitor*,mod,state,supported_syntax}`, `ploke-transform` rows of items |
| `links` | Names, imports, exported macros, `Self`, `T::Out` | `syn_parser/src/resolve` |
| `related` | Fast search for related types, shown in the app; two items with one key are an error | `ploke-transform/**/type_graph.rs`, `ploke-db/src/type_graph.rs`, `store_crate.rs`, `ploke-rag` |
| `derives` | Built-in derives (macro step 10), and syntax that the engine refuses | `ploke-mbe`, `syn_parser/src/parser/expand/mod.rs` |

**Prove (V):** tools and results for start, nomon, wren and merged, run again after each group of merges.

| Lane | What |
|---|---|
| `truth` | Correctness: known faults, all downloaded packages, rustc |
| `speed` | Time and memory |
| `app` | The app from outside: 151 checks |
| `review` | nomon's macro steps 8 and 9, a review that is due |

**Go on (N):** new work in files that no lane above owns.

| Lane | What | Owns |
|---|---|---|
| `buildrs` | Settings and files that build scripts gave Cargo, read from its saved output | `syn_parser/src/discovery`, `visitor/cfg_evaluator.rs` |
| `deps` | Dependencies as packages and links between packages (task 5): design, prototype, measured | new files |
| `tools` | Macros in queries and tools: what a call made, where a macro is used, what is missing and why | new files in `ploke-db/src`, `ploke-tui/src/{tools,rag}` |

**Next, as places get free:** macro calls in types (step 12); serde and thiserror derives, attribute macros recorded (step 11); values checked through every stage of the pipeline; comparing more than names with rustc; speed against rust-analyzer, and keeping what was read of a dependency between scans; trait resolution (task 6, design); faults that both versions have in the app.

## State

| Time (UTC) | What |
|---|---|
| 23:50 | Branch made at `796c51eca`. Fourteen lanes start |
| 23:52 | nomon at `796c51eca` checked (`/tmp/cmp-d`): `use bitflags::bitflags; bitflags! {}` is not expanded (review), `$crate` in made items links to the wrong package (review), dependencies are read again after each edit (next). Lane `values` starts: every stage of the pipeline, and signatures against rustc |
| 00:21 | `review` merged: steps 8 and 9 can be built on; the import of a macro with the name of its crate, and `$crate`, repaired. ploke-db 242 passed, the 2 known failures. Lane `cache` starts: dependencies read once, features as Cargo adds them up |
| 00:30 | `links` merged: 577 more imports and 1,498 more types linked on 938 packages, each change in a named group. Lane `traits` starts: `T::Out`, then the design for task 6 |
| 00:40 | `types`, `app`, `items` merged locally, suites running. Bounds of all associated types have new type IDs, also where nothing was shared (one rule in place of a special case). Code that cannot be read and `mod` without a file are now listed in `unread_item` and told to the user. App checks: merged equals nomon on 261 checks, 44 more are to come from Wren. Lanes `typecalls` and `pace` start |
| 00:52 | Suites of `28eeea14e`, passed/failed: syn_parser 955/20, ploke-transform 40/0, ploke-db 246/2, ploke-rag 45/8, ploke-tui 493/2. All failures are known. Pushed |
| 00:56 | `values` merged. Of 22 planted faults the older tests missed 7; six new tests see them. Against rustc on 12 packages: signatures that differ 337 -> 112 with `types`, `items`, `links` (103 are macro calls in types, 7 a dependency version, 2 build scripts); names that lead to the wrong item: 8, all `anyhow` (build script), without a link 32. Lane `attrs` starts |
| 01:05 | `truth`: of 78 facts right start 2, nomon 33, wren 47, merged 68 at `28eeea14e` (`merge-truth.md`). `derives` merged: 1,228 of 1,425 derived items there; costs ploke +50% rows, the lane goes on with that. `related` merged: one table `type_user` in place of three, shown in the app |
| 01:08 | `deps` merged: links between members of a workspace; in ploke 3,559 of 3,860 imports, 4,785 of 5,706 types, 86 of 123 traits. +4% rows. Three decisions for the owner in `design-dependencies.md`. Lanes `seams`, `reach`, `calls` start |
| 01:28 | Suites of `4ab5ec200` (with `derives`, `related`, `deps`), passed/failed: ploke-transform 42/0, ploke-db 291/2, ploke-rag 47/8, ploke-tui 498/2, xtask 191/3. All failures are known. Pushed. ploke-tui must not run beside ploke-db: its edit tests change fixture files |
| 01:28 | `buildrs` merged (missing against rustc: rustix 835 -> 0, anyhow 5 -> 0, thiserror 1 -> 0; `include!`), `vectors` (each different vector once; items of ash that are not found by their own vector 2,549 -> 0), `tools` (macros in lookup, edges, edits; a changed macro reaches other packages). Lane `onefile` starts |
| 01:59 | **All parts of the two branches are merged** (`save` in, `2fe536c83`). Passed/failed: syn_parser 971/20, ploke-transform 42/0, ploke-db 308/2, ploke-rag 47/8, ploke-embed 64/5, xtask 191/3; ploke-tui 530/2 in its two large suites, run at `edcbcc371`, the same code. All failures are known. Pushed. `9853dd641` does not compile ploke-tui: do not use it |
| 01:59 | Done and waiting: `pace` and `cache` (together in `wren/m-fast`, being tested), `traits` `299583257`, `typecalls` `fbc5ee3cc` (885 IDs change in 13 packages, 3 written impls among them). Tables of `truth` and app being rerun |
| 02:10 | App checks on `2fe536c83`: of 261 right start 95, nomon 151, wren 138, **merged 253**. New fault: search by meaning can lose items that were not edited (D18.2, 16 of 18 runs), since removing a vector cuts the graph of the index: lane `vectors`, first of all. `app2` merged (names of the macros in the message after indexing); ploke-tui integration 208/0. Lane `leftapp` starts |
| 02:17 | `calls` done (`wren/m-calls` `296343f26`): uses in bodies that names alone decide, behind the feature `body_uses`, off. rustc on 12 packages: 4,409 links same, 0 wrong. +18% time, +27% rows. Waits for `traits`; goes on with the cost |
| 02:25 | **`cache` and `pace` merged** (`a1ae73697`): all seven suites at `515700b61` only known failures (2,172/40), syn_parser 981/20 and ploke-tui 540/2 again on the result; new test of two scans at the same time. Pushed. Parsing ploke: first scan 8.5 to 9.3 s -> 4.1 to 4.4 s, later 3.0 to 3.3 s (`cache` alone) |
| 02:27 | `truth` at `9853dd641`: of 78 facts right start 2, nomon 33, wren 47, **merged 71**, behind neither in any. Nodes of 945 packages: nomon 1,098,503, wren 813,383, merged 1,283,932. Missing against rustc: nomon 953 (2,378 with derives), merged 112 (235). Nothing real lost |
| 02:35 | **`traits` and `typecalls` merged** (`11683457a`): eight suites at `428495dad` only known failures; on the result ploke-db 310/2, ploke-tui 541/2. Missing against rustc in 12 packages: tokio 4, rayon-core 2; signatures that differ: itertools 12, reqwest 7; links missing or wrong: 0. 885 IDs changed, all with a macro call in a type. Databases must be made again. `traits` goes on with conditions, `pace` with time and memory |
| 02:47 | **Rest of `cache` merged**: a download with a build script stays in memory (rescan of objc2-quartz-core, parsing, 1.42 -> 0.48 s). syn_parser 1007/20, ploke-db 310/2, ploke-transform 42/0. In test as `wren/m-next2`: `traits` (`ab9a5e1eb`) and `seams` (`cc6ea8196`), with a new data format. `speed` at `515700b61`, ploke, nomon against merged: first index 5.4 / 8.8 s, largest scan 2.8 / 4.9 s, small scan 15 / 507 ms, peak 463 / 781 MB, file 148 / 250 MB |
| 02:55 | `derives` part 2 done (`9ba039e8d`): types in derived impls shared, ploke +303,200 -> +226,319 rows, +64 -> +50 MB; built-in derives cost 0.9 s of parsing, all 1.3 s. Three levels for the owner in `merge-derives.md`. Waits for `m-next2`. **`ploke-eval` stays untouched, also `STARTING_DB_CACHE_VERSION`, though the format test asks for it:** `derives`, `reach` and `attrs` take their edit back |
| 03:00 | **`seams` and `traits` (small parts) merged** (`8feaaa243`, code the same as the tested `a03683540`): eight suites only known failures (ploke-mbe 33/0, syn_parser 1008/20, transform 42/0, db 316/2, rag 48/8, tui 549/2, embed 64/5, xtask 191/3). New data format, databases must be made again. `reach` done, but its table `outside_user` doubles that of `seams`: being joined, then `derives`. `speed`: after parsing, ploke needs 2.3 against 0.9 s to make rows: `pace` takes that |
| 03:15 | `onefile` done (`ab801d580`), **not merged**: three of its changes accept what was an error (broken file that no `mod` reaches, missing `#[path]` file in `src`, one member that does not parse). They wait for the owner on `wren/m-onefile-owner`; the rest comes as `wren/m-onefile-safe`. For every lane: a check that becomes looser goes to the owner first, also if rustc agrees |
| 03:25 | **Two loosened checks are in `wren/merged` without the owner's word** (found by `seams`): `18b777e39` lets `/workspace update` run while a member is unloaded, and accepts several rows in `workspace_metadata`. Being put back on `wren/m-strict`. Also accepted now, in question: `~const` bounds, edition 2015 files read by `syn` 2, unstable macro syntax expanded |
| 03:32 | `attrs` done (`bd8c6240c`): attribute macros as `macro_call` rows (7,505 in 981 packages, 33 of 34 checked by hand right), serde and thiserror derives as impls (114 of 114 test impls equal rustc's). Conflicts with the merged version in 10 files; joined on its branch. First scans slower where tokio is read (reqwest 83 -> 270 ms) |
| 03:40 | `seams` compared 42 small sources with stable rustc: `~const` bounds (error in nomon's version) and unstable macro syntax (a gap there) are accepted in `wren/merged` without a word, though rustc refuses them. Both go back to error and gap; the owner can switch them on. `use<..>` in 2015 is valid and stays. New, stricter: what may follow a fragment in `macro_rules!` is checked as in rustc (0 of 6,168 definitions in 938 packages refused) |
| 03:45 | **`tools`, scan repair merged** (`cf8356668`): `users_to_read_again` 430 -> 4 ms on ploke. ploke-db 317/2, ploke-tui 549/2. The group at `a03683540` is confirmed: rustc comparison the same byte for byte, first index +3%, memory and file +1%. Highest peak is the scan of the largest crate, 1,094 MB: `pace` |
| 03:55 | **`vectors` merged** (`f7ae543a3`), D18.2 repaired: search by meaning compares with every vector, no item lost at 20 to 20,000 items (old: 10 of 10 runs wrong, new 10 of 10 right); one edit 0.5 ms, whole search ploke 125 ms, ash 124 ms (384 numbers). ploke-db 322/2, rag 48/8, embed 64/5, tui 549/2. No search of the app reads the index any more; it is still made (ash 159 s, ploke about 230 MB): owner. Next: `strict` |
| 04:05 | **`strict` merged** (`5785c5b2f`): `/workspace update` beside an unloaded member and a second row in `workspace_metadata` are refused again, with two related checks. ploke-db 325/2, ploke-tui 550/2. More of this kind from the lane `save` is being put back (unknown tables in a saved file, index not built at a load, panics called "damaged"). Next: `onefile-safe` (1,079 packages compared: none newly refused, none smaller) |
| 04:20 | **`onefile-safe` and `pace` (rows in one piece) merged** (`bc17f0d14`): syn_parser 1017/20, transform 43/0, db 326/2, rag 48/8, tui 550/2, all failures known. Storing ploke 6.7 -> 5.1 s with 4 threads, peak 790 -> 673 MB; rows of 1,135 packages identical. No new data format. For the owner: `rayon` as a direct dependency of ploke-transform; a hash for each table of a crate |
| 04:50 | **`seams` merged**: what stable rustc refuses is refused again (0 of 938 packages, 0 of 6,168 definitions concerned), follow sets, `c"x"` in 2015 an error. Verdict on every part: can be built on. syn_parser 1021/20, mbe 35/0, transform 43/0, db, rag, tui, embed, xtask only known failures. `speed` at `c4226c064`, ploke, nomon / wren / merged: first index 5.7 / 10.0 / 9.6 s, small scan 15 / 342 / 89 ms, largest 3.1 / 3.7 / 4.9 s, peak 462 / 456 / 795 MB, file 148 / 160 / 254 MB. `seams` joins `reach`, `derives`, `attrs`, `tools` (one data format) as `wren/m-next3` |
| 05:10 | **`strict` part 2 merged** (`cbfc24c77`): a failed index at a load, a panic while reading a saved file (with its text) and a half stored workspace are errors. syn_parser 1021/20, db 330/2, tui 555/2. `derives` with the join (`41c0e4e6c`), ploke, nomon / without derives / with: first index and keyword index 10.2 / 8.8 / 12.0 s, largest scan 2.9 / 2.7 / 3.7 s, small 15 / 51 / 84 ms, peak 746 / 729 / 907 MB, file 148 / 178 / 237 MB. Derives stay on until the owner decides. For the owner too: unknown tables in a saved file, export of a crate that no row lists |
| 05:35 | **`leftapp` part 1 merged** (`c035397b0`): one row for each embedding set, docs of files and `impl` blocks in word search, `/index cancel` and pause. The limit of 20 minutes and "failed" for a run with deleted items are as before, told in words; looser forms wait for the owner. db 330/2, embed 64/5, rag 48/8, tui 565/2. App checks 319 of 323. The owner is back: rule "follow rustc", 20 questions in a Claude doc |
| 04:58 | **`reach` + `derives` part 2 merged** (`dc8c8cab8`, joined by `seams`): links between packages found in both directions, cheaper derives. New data format `53cbf0f6`, databases have to be made again. db 336/2, tui 569/0 without live tests, syn_parser 1024/20, rag 48/8, xtask 191/3; compare-rustc unchanged. `truth` and app checks run after `attrs` and `tools` are in |
| 05:45 | **`pace` part 2 merged** (`faedada78` as `1586d7214`): tables are compared one by one, a scan of `ploke-eval` peaks at 670 MB instead of 760, 1 to 2 % slower. No change of the data format. transform 45/0, db 336/2, rag 48/8, tui 571/2 |
| 05:55 | **`leftapp` part 2 merged** (`f9e676cf6`): a panic while indexing or in a command is told with its file and does not stop later commands (F144), lookups cut at 32 KiB. tui 571/2, db 336/2, embed 69/5, rag 48/8, transform 45/0; app checks 319 of 323. The owner agreed to (a): `68194e0b7` goes in with `wren/m-next3` |
| 06:14 | **`attrs`, `derives` part 3 and `tools` part 2 merged** (`5d531013a` as `d319bf73b`, joined by `seams`), with (a): a file in `src` that does not parse stops the package only if a `mod` line leads to it. New data format `d52cd31e`, databases have to be made again. db 339/2, tui 588/2, embed 69/5, syn_parser 1043/20, rag 48/8, xtask 191/3, transform 45/0, mbe 40/0; `ploke-eval` builds; compare-rustc unchanged. `truth` and app checks running. The owner restated the target: protected parts of the call graph, deny list of low-level functions checked before a child compiles |
| 06:29 | **`truth` and app checks on the joined version** (`a4b3741f0`): 73 of 78 facts right (start 2, nomon 33, wren 47), app 323 of 327. Behind wren only in `~const`, refused on purpose. List of gaps of the protection started: `../2026-12-30_protection-gaps.md` |
| 06:47 | **`leftapp` part 3 merged** (`900b5202d`): names of impls with docs in one query, keyword index of `ash` 3.3 -> 1.4 s, `ploke` unchanged, the same documents. db 339/2, embed 69/5, rag 48/8, tui 579/2 |
| 07:22 | **`pace` part 3 merged** (`6a4c88784` as `e9e872e54`): keyword index of `ploke` 4.3 -> 1.9 s, `ash` 1.45 -> 1.1 s, same results in 1,134 packages; `Cargo.lock` read once for a workspace. After five rebuilds the process holds 808 MB (before 776), open. On the merged commit: db 341/2, rag 48/8 (known names), all crates build. By the lane: transform 46/0, embed 69/5, syn_parser 1,044/20, tui 588/2. `traits` finished (`4746570b9`), waits with `calls` for the design review |
| 07:47 | **Call graph not merged: independent [review](review-call-graph.md)**. The shape is right, but links by `Type::name` and inside blocks can be wrong, code that was not read looks like code that names nothing (20 of 54 small sources show no sign of the hidden function), and the tables lack how a target is meant and the direction from the target. `calls` works through it; its 54 sources become tests. The same reviewer now looks at the tables of `reach`, `related` and `attrs` |
| 08:16 | **[Review](review-tables.md) of the tables for users and attributes**: the shapes stay. To repair: impls written for an alias are not counted for the type (27 in ploke), "from `std`" where a macro may have made the name, no "there may be more", gaps of a macro further up are not shown for an item, no mark for `#[test]`. New lane `users`; its change of format goes in together with that of the call graph |
| 08:53 | **`pace` part 4** (`51937e1b1`): texts for vectors of `ploke` read in 1.7 in place of 6.0 s, the same items and texts in 1,134 packages. **`users` part A** (`69736deb6`): `users_of` names possible users with the cause, macros around an item are told. Together at `14a9d4f46`: db 346/2, embed 69/5, rag 48/8, tui 590/2, only the known failures by name; all crates and targets build. Designs for the code inside functions: [independent](design-bodies-independent.md), [free](../2026-12-30_code-inside-functions.md); expressions get real typed IDs (owner) |
