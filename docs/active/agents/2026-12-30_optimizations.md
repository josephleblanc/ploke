# What could be faster or smaller

A living list, started 2026-12-30: "there is like endless low-hanging fruit in this project to optimize" (the owner). Not a work order. Each entry says what is known; an entry without a number needs a measurement first. The results must stay the
same, and that is shown by comparing them, not by argument. Correctness and design come before this list.

Shares are of parsing and linking with one thread, unless another whole is named. Sources: `2026-12-27_project-survey/merge-pace.md`, `review-call-graph.md`, `vector-index-wren.md`.

## After an edit

| # | What | Known | Note |
|---|---|---|---|
| 1 | **Skip what did not change.** After an edit in one function the whole package is parsed again, all its rows are made, and all are compared with the stored ones. The hash of a file, and the tracking hash of an item, could show what can stay | One function added to `ploke-eval`: 3.5 s without the search index. How much of that is avoidable is not measured | The owner: "maybe it should". Same text is not same meaning: `use disk::save` changed to `use network::save` changes what an unchanged function calls. So the hash can save the reading, not the lookup of names. Needs a design; how changes are found inside a package was put on hold before |
| 1a | **The owner's design for this**, not built yet: the ID of an item says which item it is, its tracking hash what is in it. Same ID and same hash: unchanged. Same ID, other hash: edited. Only the ID is new or gone: added or removed. Noted in `docs/design/adrs/proposed/` ADR-001, ADR-017 (same text as ADR-020) and ADR-018. The steps for each kind of node, also those without a hash, were in comments of the old `scan_for_change_target` (`8d91f2074`, `crates/ploke-tui/src/app_state/database.rs`, about line 1695). That version parsed the whole package too, then wrote only a part, and lost items by it (`859bac6bd`) | "i just haven't gotten around to it" (2026-12-30) | Start the design of 1 from there |
| 1c | **The owner's skeleton module tree**: the typed IDs of all items and the edges between them, kept in memory. All of it is `Copy` and typed by kind, and the IDs are deterministic, so the old and the new skeleton can be compared without the heap, the database or linking. With the tracking hash this shows what was added, removed or edited, and the edges lead to what depends on it | Not measured. The parts exist: `SyntacticRelation` (`Copy`, typed ends), the typed IDs, `ModuleTree` | About IDs, not names. It is not the plan of April 2025 in `docs/archive/plans/uuid_refactor/`. To settle in the design: names that lead elsewhere because of a new item, and impls that act without a name (`Drop`, `Deref`, operators). Not to be built before the owner says so |
| 1b | **New vectors only for items whose text changed.** Today one edit drops the vectors of every item in that file, as `retract_embedded_files` did before | Not measured. `write_update` in `crates/ploke-db/src/store_crate.rs`: removed items, items with another tracking hash, and all in `items_in_files`. The first two are there already | IDs hold no position any more, so an unchanged item keeps its ID. Open for the owner: the tracking hash leaves out `//` comments, but the text for the vector is read with them. ADR-017 wants comments ignored |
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
| 11 | Freed memory is not given back | About 130 MB of 467 in ploke at rest (87 in an earlier measurement), nomon about 10 | `malloc_trim` gives about 270 MB back in 30 ms, but needs `unsafe` and works with glibc only |
| 12 | The database holds more than nomon's | 81 MB, mostly implementations that derives make and their types | Question 2 for the owner |

## Building ploke

Dependencies, disk space and build time have a list of their own: `2026-12-30_build-size.md`.

## Looked at, gains little

- SHA-1 for IDs and hashes: 2.5 to 2.7%.
- Interned strings: not tried. Most allocations are tokens and trees of `syn`, which they do not touch.
- `syn` itself is 34 to 44% and cannot be avoided while it is used.
