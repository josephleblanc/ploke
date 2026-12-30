# Optimizations: what we know could be faster or smaller

Started 2026-12-30. A living list: one entry for each thing, with what was measured and what stands in the way. Nothing here is decided or being built unless
the entry says so. Times are from release builds on a build machine with 4 cores; other machines give other numbers, the shares should hold.

| # | What | Could save | Needs |
|---|---|---|---|
| 1 | [A rescan does the whole package again](#1-a-rescan-does-the-whole-package-again) | up to about 4/5 of 4.3 s for `ploke-eval` | a design, the owner |
| 2 | Making and comparing rows on one thread only | not measured | the owner: `rayon` as a direct dependency of `ploke-transform` |
| 3 | Freed memory that the process keeps | about 100 MB of 475 at rest in `ploke` | being looked into; `malloc_trim` is `unsafe` |
| 4 | Facts that are stored twice | a few MB, see below | changed tables |
| 5 | Keeping Cozo's vector index in step, though no search uses it | about 3 s for 29,764 vectors, where an index was made | the owner wants the index kept |
| 6 | Packages read with all features, because theirs are not known for sure | `ratatui` alone 640 ms of a first index on one thread | a look at where the features could come from |
| 7 | The row of a file lists all its items, and each read of the row decodes them | a good part of the 0.9 ms for each batch of texts | a changed table |

## 1. A rescan does the whole package again

After an edit in one function, every file of the package is parsed again, all names and types are linked, all rows are made, and all stored rows are read to
compare them. Seen before as F111 in `2026-12-27_project-survey/findings.md`.

**The owner's design** (ADR-001, ADR-017, and section 4 of `docs/archive/plans/uuid_refactor/00_overview_batch_processing_model.md`):

1. A file is parsed again only if its `FileHash` changed. The module tree and the maps of IDs are kept from the last run.
2. The synthetic `NodeId` says which item it is, the `TrackingHash` whether it changed. Same ID and same hash: unchanged. Same ID, other hash: edited. New or missing ID: added or removed. Only what changed is worked on.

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

**C. Skip items (step 2 in full).** The rows of an item are made and compared only if something they are made from changed: its hash, its place, or what its names lead to.
- Spares up to 2.9 s. Together with B about 0.7 s would be left.
- The check needs all three, not the hash alone. That means a fingerprint of the *linked* item, as in rustc. Places would better be stored in one table of their own, so that a moved item does not count as changed.
- Risk: the largest. Something that is forgotten in the fingerprint gives rows that are wrong without an error. It would need a test that compares with a fresh scan after each of the edits above, and the full scan kept as a check.

**What I would do:** A first. It takes the largest single step, changes no meaning, and its hashes are what C needs anyway. B and C when bodies are stored and the numbers are taken again. A changes the table `crate_ids`, so it needs the owner.

Measured with `tools/pace/edit.rs` (`time`, `prof`, and `CASES=<file>` for the edits), `steps.pl` and `cases-eval.txt` in `2026-12-27_project-survey/tools/pace/`, at `a92b6784b`; `ploke` as of `69c448be0`.

## 4. Facts that are stored twice

Read in the tables of `ploke` (270 MB in all): `macro_call.item_ids` (0.8 MB) says the same as `item_of_call`, and `inner_ids` (0.1) the same as `outer_id`. `type_use_param_slot` has one row for each row of `param`. The largest tables are
`type_use` (35 MB), `syntax_edge` (32), `type_user` (21), `crate_ids` (19), `named_type` (17), `macro_call` (16, of which 6.5 are made text).
