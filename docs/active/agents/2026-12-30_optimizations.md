# What could be faster or smaller

A living list, started 2026-12-30: "there is like endless low-hanging fruit in this project to optimize" (the owner). Not a work order. Each entry says what is known; an entry without a number needs a measurement first. The results must stay the
same, and that is shown by comparing them, not by argument. Correctness and design come before this list.

Shares are of parsing and linking with one thread, unless another whole is named. Sources: `2026-12-27_project-survey/merge-pace.md`, `review-call-graph.md`, `vector-index-wren.md`.

## After an edit

| # | What | Known | Note |
|---|---|---|---|
| 1 | **Skip what did not change.** After an edit in one function the whole package is parsed again, all its rows are made, and all are compared with the stored ones. The hash of a file, and the tracking hash of an item, could show what can stay | One function added to `ploke-eval`: 4.3 s with four threads, without the search index (3.5 before derived impls were added). At most 17% could be spared by the hash of a file, 67% by that of an item: [details](#entry-1-in-detail-what-a-rescan-does-for-nothing) | The owner: "maybe it should". Same text is not same meaning: `use disk::save` changed to `use network::save` changes what an unchanged function calls. So the hash can save the reading, not the lookup of names. Needs a design; how changes are found inside a package was put on hold before |
| 1a | **The owner's design for this**, not built yet: the ID of an item says which item it is, its tracking hash what is in it. Same ID and same hash: unchanged. Same ID, other hash: edited. Only the ID is new or gone: added or removed. Noted in `docs/design/adrs/proposed/` ADR-001, ADR-017 (same text as ADR-020) and ADR-018. The steps for each kind of node, also those without a hash, were in comments of the old `scan_for_change_target` (`8d91f2074`, `crates/ploke-tui/src/app_state/database.rs`, about line 1695). That version parsed the whole package too, then wrote only a part, and lost items by it (`859bac6bd`) | "i just haven't gotten around to it" (2026-12-30) | Start the design of 1 from there |
| 1c | **The owner's skeleton module tree**: the typed IDs of all items and the edges between them, kept in memory. All of it is `Copy` and typed by kind, and the IDs are deterministic, so the old and the new skeleton can be compared without the heap, the database or linking. With the tracking hash this shows what was added, removed or edited, and the edges lead to what depends on it | Not measured. The parts exist: `SyntacticRelation` (`Copy`, typed ends), the typed IDs, `ModuleTree` | About IDs, not names. It is not the plan of April 2025 in `docs/archive/plans/uuid_refactor/`. To settle in the design: names that lead elsewhere because of a new item, and impls that act without a name (`Drop`, `Deref`, operators). Not to be built before the owner says so |
| 1b | **New vectors only for items whose text changed.** Today one edit drops the vectors of every item in that file, as `retract_embedded_files` did before | Not measured. `write_update` in `crates/ploke-db/src/store_crate.rs`: removed items, items with another tracking hash, and all in `items_in_files`. The first two are there already | IDs hold no position any more, so an unchanged item keeps its ID. Open for the owner: the tracking hash leaves out `//` comments, but the text for the vector is read with them. ADR-017 wants comments ignored |
| 1d | **The hash of its rows next to each ID**, so that a rescan reads only the old rows that differ. Everything is still computed anew, so no meaning is guessed | Reading the old rows is 1.85 of 4.3 s in `ploke-eval`. What the hashing costs is not measured | Way A in the details. Changes `crate_ids`: the owner decides |
| 2 | **Types inside a body only again if its text, or a signature or import that it uses, changed** | Estimate: about 2 ms for a body, 6 to 13 s for all of ploke with four threads | Part of the design of the call graph |

## First index

| # | What | Known | Note |
|---|---|---|---|
| 3 | Texts for vectors: calls of macros were looked up for each batch | Done in `24fc1d6b7`: 5.5 to 1.5 s for ploke, wren 0.8 | Lane `pace`, part 4 |
| 4 | Code is printed as text twice or more: file, module, trait and item each on their own | 11 to 13% | Print a file once, take items as parts of it. Hashes must stay the same |
| 5 | The same name is looked up in the same module again for each use | Linking types is 18% in `syn`, 3% in `tokio` | Keep the answer while a tree is linked |
| 6 | Rows are made on one thread | About 10% of parsing and storing | Needs `rayon` in `ploke-transform`: question 3 for the owner |
| 7 | Another allocator | About half of all samples end in the C library | New dependency: the owner decides. Settings of glibc alone gave 3% |
| 8 | Impls of a library are worked out again for each target | 46 to 469 ms for a package | Before trait resolution is used |
| 8a | Packages are read with all their features, because the right ones are not known for sure | `ratatui` alone 640 ms of the first index of ploke with one thread, in four readings | Packages that are not on this disk leave the features open. Not looked into |
| 8b | Cozo's vector index is kept in step where one was made, though no search uses it now | About 3 s for 29,764 vectors of 384 numbers | The owner wants the index kept |
| 8c | The row of a file (`file_mod.items`) lists all its items, and each read of the row decodes them | Part of the 0.9 ms for a batch of texts, its share not measured | Would change a table |

## Search and queries

| # | What | Known | Note |
|---|---|---|---|
| 9 | Search by meaning reads all vectors from Cozo | 110 ms (384 numbers) to 825 ms (8,192) for 33,000 items; 1.3 to 12.7 ms from memory | **Not now** (the owner, 2026-12-30): look at it again with vectors of real models |
| 9a | A lookup that finds nothing | 9.3 ms in ploke, nomon 1.2. About three quarters is one query: `pick_gaps` in `macro_calls.rs`, for `gaps_at`, reads all 1,021 calls that are not expanded with their rows of `macro_call`, and only then picks those of the module | Start from the module: an index of the calls by owner. Not tried |
| 9b | Edges of an item | 63 ms in ploke at `24fc1d6b7` (41 at `e9e872e54`), nomon 11, wren 592. A third is `gaps_in`, the same query as 9a, which then goes up from every such call to see if it is under the item. More than a quarter is `candidates` in `package_links.rs`, the possible users, new since `e9e872e54`: it reads all names without a link and compares each with the name of the item | Start from the item: calls by owner, names without a link by their last part. Not tried. Shares are from one run, in `merge-speed.md` |
| 10 | "Who uses this" reads whole tables | 106 ms for the most used type, of which 2% are the tables of users; for code 121 ms, or 0.3 ms with a table that starts with the target | The second is part of the call graph |

## Memory

| # | What | Known | Note |
|---|---|---|---|
| 11 | Freed memory is not given back | About 130 MB of 467 in ploke at rest (87 in an earlier measurement), nomon about 10. It is not only holes: with one arena for all threads (`MALLOC_ARENA_MAX=1`) the peak was about 150 MB lower, but parsing with four threads took five times as long. Six rescans of `ploke-eval` let the process grow from 768 to 804 MB, five new keyword indexes from 720 to 808. Not yet tried: `MALLOC_ARENA_MAX=2`, `MALLOC_TRIM_THRESHOLD_`, fewer large temporary buffers | `malloc_trim` gives about 270 MB back in 30 ms, but needs `unsafe` and works with glibc only |
| 12 | The database holds more than nomon's | 81 MB, mostly implementations that derives make and their types | Question 2 for the owner |
| 12a | What each further derive costs, in rows, for a struct with one field | `Clone` 23, `Debug` 25, `Serialize` 46, `Deserialize` 49, `Debug` with `thiserror::Error` 50 (three impls). About 40% are uses of types (`type_use`, `type_user`, `type_use_*_slot`). In all of ploke since `dc8c8cab8`: 4,029 more impls, 39 rows and 8.6 KB for each, database 236 to 270 MB, first index 7.1 to 8.9 s. With one thread 1.9 s more, 1.2 of it reading the packages of the macros (0.7 less since `a92b6784b`) | Equal types are shared already (`bcc6068ed`). The types of `Deserializer<'de>` and its bounds are still made for each impl. Whether all could share those was not looked into |
| 12b | `included_file.lines` | 350 KB in ploke for 4 files: two numbers for each line, each a value of Cozo | As bytes it would be about a tenth. Changes a table |
| 13 | Facts that are stored twice | `macro_call.item_ids` (0.8 MB in ploke) says the same as `item_of_call`, `inner_ids` (0.1) the same as `outer_id`; `type_use_param_slot` has a row for each `param` | Read in the tables, small. Changes tables |

## Building ploke

Dependencies, disk space and build time have a list of their own: `2026-12-30_build-size.md`.

## Looked at, gains little

- SHA-1 for IDs and hashes: 2.5 to 2.7%.
- Interned strings: not tried. Most allocations are tokens and trees of `syn`, which they do not touch.
- `syn` itself is 34 to 44% and cannot be avoided while it is used.

## Entry 1 in detail: what a rescan does for nothing

Measured on 2026-12-30 by lane `pace`. Nothing is built. Times are from release builds on a machine with 4 cores; the shares should hold elsewhere. Seen before as F111 in `2026-12-27_project-survey/findings.md`.

**The owner's design** (entry 1a: ADR-001 and ADR-017) has two steps:

1. A file is parsed again only if its `FileHash` changed.
2. The synthetic `NodeId` says which item it is, the `TrackingHash` whether it changed. Only what changed, is new or is gone is worked on.

Both hashes are stored. Today they decide whether a package is read at all, which vectors go, and whether a text may be read by its place. Neither spares any work inside a package. How changes are found is parked by the owner.

### Where the time goes

`ploke-eval` (268 files, 272,240 lines, 522,912 rows) and `ploke-protocol` (9 files, 4,187 lines). One function is added to one file, then the package is scanned again as the app does it,
without keyword index and vectors. One thread, by sampling, average of 5 and 40 scans.

| Step | `ploke-eval` | | `ploke-protocol` | |
|---|---|---|---|---|
| Parse files: text to syntax | 764 ms | | 16 ms | |
| Parse files: visit the items | 646 | | 15 | |
| Macros and derives: expand, read what they made | 645 | | 25 | |
| **Files, all but one with the same text** | **2,055** | **36%** | **56** | **17%** |
| Link names and types, build the tree | 580 | 10% | 11 | 3% |
| Make the rows | 765 | 13% | 28 | 9% |
| Read the old rows from Cozo | 1,851 | | 76 | |
| Their lists of IDs, and comparing | 264 | | 14 | |
| **Read and compare old rows** | **2,115** | **37%** | **90** | **27%** |
| Write | 4 | 0% | 3 | 1% |
| Links between packages | 73 | 1% | 123 | 37% |
| Other packages' macros, manifests, hashes, rest | 158 | 3% | 18 | 6% |
| **All** | **5,750** | | **329** | |

With four threads `ploke-eval` takes 4.3 s: parsing and linking names 1.0 s instead of 2.4, storing 3.3 s as before, since it runs on one thread. `ploke-protocol` takes 290 ms.
(The 3.5 s of earlier reports were measured before derived impls were added.) `ploke-protocol` links packages for long because the added function is `pub`: what others can name changed, so its users are linked again.

### What the two steps could save

Upper bounds: everything in the step is taken as spared, and nothing is added for keeping or looking up.

| | Spares | One thread, of 5.75 s | Four threads, of 4.3 s |
|---|---|---|---|
| Step 1, hash of the file | parsing, visiting, expanding | 2.05 s (36%) | about 0.7 s (17%) |
| Step 2, tracking hash of the item | making rows, reading and comparing old ones | 2.9 s (50%) | about 2.9 s (67%) |
| Neither | linking, writing, links between packages, rest | 0.8 s (14%) | about 0.7 s (16%) |

So with four threads step 2 is worth four times step 1.

### What the design does not cover

Edits of `ploke-eval`, each undone before the next. "Hashes" are items whose `TrackingHash` changed, "rows" are rows that differ afterwards.

| Edit | Files changed | Hashes | Rows | Mostly |
|---|---|---|---|---|
| One number in the body of a function | 1 | 2 | 4 | the item, its module, the file |
| A comment line at the top of a file | 1 | **0** | 135 | places in the text: `macro_call` 86, `method` 13, `struct` 11 |
| A new function at the top of a file | 1 | 1 | 140 | places again |
| `pub use std::fs` becomes `tokio::fs` in the prelude that all files import | 1 | 1 | 67 | links of `use` lines, `outside_name` |
| `CampaignId` in the prelude means another type | 1 | 1 | **796** | `type_user`, `type_relation`, `outside_link`: types in files that did not change |
| A macro writes another visibility | 1 | 23 | 161 | the items it made, and places |
| A default feature less in `Cargo.toml` | **0** | **0** | 393 | 148 IDs are gone: items under `#[cfg(feature)]` |

1. **Places move although the hash stays.** An item below an edit has the same hash and another `span`. A stale `span` cuts out the wrong text, or an edit lands in the wrong place.
2. **The meaning of unchanged text changes.** `use disk::save` becomes `use network::save`, or a glob import brings in a new item: links in other files change, and later calls will too. Neither hash knows of it. For the deny list this is the dangerous
   case: a call that now reaches a forbidden function would still count as unchanged.
3. **Items made by macros.** Their text is not in a file. If a macro changes, its calls in unchanged files make other items. `used_macro` already says which packages use a macro of another package; inside a package nobody keeps that list.
4. **`cfg`, features, edition, targets.** No source file changes. Today the hash over all inputs of the package covers it.
5. **`TrackingHash` leaves out comments and spaces.** Right for what the compiler sees. The stored text of an item can still differ, which is why vectors of all items in a changed file go today.
6. **The hash needs the parse.** It is made from the tokens of the item, so step 2 alone spares no parsing.

What can be skipped safely by a hash alone: parsing the *text* of a file with the same `FileHash`, the same edition and the same `cfg`. Everything after that depends on other files.

### How others do it (from memory, not looked up again)

- **rustc** parses and expands everything again each time. After that each result has a fingerprint, and work is skipped only if the fingerprints of all that it *read* are the same (`try_mark_green`, `rustc_query_system/src/dep_graph/graph.rs`), not if its own text is.
- **rust-analyzer** parses only changed files. For each file it keeps a summary without bodies (`ItemTree`, `hir-def/src/item_tree.rs`); an edit inside a body leaves it as it was, so names are not linked again. If the summary changes, the names of the whole crate are linked again.

Both skip work by what it read, not only by its own text. That is the part the two hashes lack.

### Three ways

**A. Compare by hash, compute everything as today.** Next to each ID in `crate_ids` stands a hash of its rows. After the rows are made they are hashed, and only the old rows of IDs with another hash are read from Cozo.
- Spares most of the 1.85 s of reading; adds hashing of 522,912 rows, not measured. About 4.3 to 2.6 s with four threads, a guess.
- Every row is still computed anew, so none of the cases above can go wrong. Costs memory: 16 bytes for an ID, about 18 MB in `ploke` if each row had its own (1.15 million rows), less with one for each ID.
- Risk: the hash and the rows drift apart if anything writes rows past this path. Both would have to be written in one place and checked in a test.
- Smaller version, already with the owner: one hash for each table. It spares less here, since a moved place changes ten tables, among them large ones such as `macro_call` and `method`.

**B. Keep parsed files between scans (step 1).** What was read from a file is kept under its `FileHash`, edition and `cfg`; only changed files are parsed. Linking runs over everything as today.
- Spares up to 0.7 s with four threads, 2 s with one. This grows when the code inside functions is stored too.
- Costs memory: for `ploke-eval` about 100 MB for the graph (measured on 2026-12-30 as live memory after the parse), unless it is written to disk.
- Risk: calls in a kept file whose macro changed must be expanded again. So the kept part should be the file *before* expansion, or each call must know the hash of its macro. The first is safer and spares less (764 of 2,055 ms).

**C. Skip items (step 2 in full, with the owner's skeleton of entry 1c).** The rows of an item are made and compared only if something they are made from changed: its hash, its place, or what its names lead to.
- The skeleton answers the first question well: all IDs and hashes in memory show at once which items are new, gone or edited. In the table above it would find every changed item but none of the moved places. For the two edits of the prelude it finds the one changed `use` line, and the
  edges then have to lead to every file that imports it with `*`.
- For the feature that is gone it needs the parse to know that the IDs are gone, though no source file changed.
- Spares up to 2.9 s. Together with B about 0.7 s would be left.
- The check needs all three, not the hash alone. That means a fingerprint of the *linked* item, as in rustc. Places would better be stored in one table of their own, so that a moved item does not count as changed.
- Risk: the largest. Something that is forgotten in the fingerprint gives rows that are wrong without an error. It would need a test that compares with a fresh scan after each of the edits above, and the full scan kept as a check.

**What lane `pace` would do:** A first. It takes the largest single step and changes no meaning, and C can use its hashes. B and C when bodies are stored and the numbers are taken again. A changes the table `crate_ids`, so it needs the owner.

Measured with `tools/pace/edit.rs` (`time`, `prof`, and `CASES=<file>` for the edits), `steps.pl` and `cases-eval.txt` in `2026-12-27_project-survey/tools/pace/`, at `a92b6784b`; `ploke` as of `69c448be0`.
