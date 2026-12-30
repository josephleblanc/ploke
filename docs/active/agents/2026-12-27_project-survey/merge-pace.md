# Lane `pace`: time and memory of parsing and linking

Measured 2026-12-30 on a build machine with 4 cores. Median of five alternating rounds, in ms, with peak memory in MB.
*Before* is `wren/merged` at `41aad0123`, *after* is the same with this lane.

| Package | Threads | Before | After | rust-analyzer |
|---|---|---|---|---|
| `semver` 1.0.27 | 1 | 29, 11 MB | 24, 10 MB | 12.5, 4 MB |
| | 4 | 15, 13 MB | 12, 13 MB | |
| `syn` 2.0.100 | 1 | 1035, 78 MB | 753, 69 MB | 207, 39 MB |
| | 4 | 595, 105 MB | 425, 90 MB | |
| `tokio` 1.52.3 | 1 | 1113, 100 MB | 841, 67 MB | 310, 55 MB |
| | 4 | 531, 115 MB | 316, 74 MB | |
| ploke, all members | 1 | 19065, 374 MB | 16194, 343 MB | 4600, 225 MB |
| | 4 | 9641, 412 MB | 7924, 392 MB | |

The memory of ploke is that of the process (`VmHWM`). That of rust-analyzer is what it reports itself.

## What each does that the other does not

- rust-analyzer ran `analysis-stats` without dependencies, standard library, bodies and types of expressions, and without
  proc macros and build scripts. It reads items and resolves names and imports. If it finds the dependencies, it reads
  all of them: `syn` then takes 7.3 s and 913 MB, `tokio` 6.0 s and 741 MB (one run each).
- ploke also hashes each item, makes the IDs, keeps the text of bodies, links the types in signatures and says why a type
  has no link. It reads the dependencies whose macros a package calls.

## Where the time goes now

Samples with one thread. *Other* is time in the C library (`malloc`, `free`, `memcpy`) whose caller the sampler could not
see. The other shares have such time in them too: about half of all samples end in the C library.

| Part | `syn` | `tokio` |
|---|---|---|
| `syn` parses | 19.8% | 27.4% |
| split into tokens | 8.7% | 11.0% |
| token buffer of `syn` | 5.8% | 5.4% |
| tokens of items made again | 7.9% | 9.1% |
| tokens printed as text | 3.1% | 4.0% |
| SHA-1, for IDs and hashes | 2.7% | 2.5% |
| the visitor, IDs, types | 7.8% | 12.3% |
| macros | 7.9% | 3.2% |
| linking types | 18.0% | 3.0% |
| merging, module tree, imports | 2.9% | 3.9% |
| checks of syntax | 1.0% | 1.5% |
| discovery, reading files | 1.6% | 2.9% |
| dropping the syntax tree | 1.2% | 0.5% |
| other | 11.2% | 11.9% |

For ploke's own workspace, 56% is reading dependencies for their macros (`Packages::read`), which lane `cache` works on.
At `cc28c4746` the workspace took 6.6 s with one thread.

## What remains, with a proposal for each

1. **Dependencies are read while each member is parsed** (56% of ploke's workspace). Read each once for the workspace, and
   keep what the macros need between runs. Lane `cache`.
2. **Linking types** (18% of `syn`). The same name is looked up in the same module again for each use. Keep the answer per
   module, name and namespace, for as long as one tree is linked. Lanes merged before this one made this part slower:
   119 ms at `cc28c4746`, 190 ms at `41aad0123`, 125 ms now.
3. **Tokens of items made again and printed** (11 to 13%). A file, each module, trait and item is printed on its own, so
   most code is printed at least twice. Print a file once, and take the text of each item as a part of it. The hashes
   must stay the same. Edition 2015 is as slow as before this lane, because words are put back into its tokens before
   they are hashed.
4. **Allocation** (most of the half that ends in the C library, spread over all parts). Try another allocator in the
   program, not in the library: it needs a new dependency. Settings of glibc alone gave about 3%, in two runs.
5. **Interned strings** were not tried. Most allocations are tokens and syntax trees of `syn`, which interning does not
   touch.
6. **`syn` itself** (34% and 44%): tokens, buffer and tree cannot be avoided while `syn` is used.

SHA-1 takes 2.5 to 2.7%, so another way to make IDs would gain little.

## The least that ploke must spend

With `syn`, the tokens, the buffer and the tree alone take about 260 ms for `syn` and 370 ms for `tokio`. That is more
than rust-analyzer needs for everything (207 and 310 ms). So with one thread and the present allocator, ploke cannot be
as fast as rust-analyzer while it uses `syn`, whatever happens to the rest. A faster allocator would lower this too, by
how much is not measured. With four threads, `tokio` takes ploke as long as rust-analyzer with one.

## Storing: rows in one piece (2026-12-30, second part)

After the first part, storing took 6.7 of 10.6 s for ploke's workspace with four threads, since it uses one thread. Each
row was a map with copies of the column names, then a key and values in a tree, then a copy for the import. Now it is one
list from the parse to the import. Medians of five alternating rounds, in ms, and peak of the process in MB, both on
`wren/merged` at `a9e5570dd`:

| Package | Threads | Storing | All | Memory |
|---|---|---|---|---|
| ploke, all members | 1 | 6024 -> 5165 | 13558 -> 12870 | 752 -> 640 |
| | 4 | 6707 -> 5086 | 10556 -> 8881 | 790 -> 673 |
| `syn` 2.0.100 | 1 | 467 -> 405 | 1100 -> 1024 | 155 -> 135 |
| | 4 | 437 -> 322 | 815 -> 707 | 178 -> 159 |
| `tokio` 1.52.3 | 1 | 157 -> 131 | 944 -> 914 | 101 -> 92 |
| | 4 | 156 -> 131 | 452 -> 439 | 111 -> 102 |

Storing the same workspace once more, with nothing changed (three rounds, four threads, time with parsing it again left
out): 9.2 -> 7.9 s, peak 1056 -> 952 MB. Most of that time is Cozo reading the old rows by their IDs.

What remains while storing, by share of the whole run with one thread, from one profile before the last merge:

- The import of Cozo: 14%.
- `put_type_users`: 2.7%, and 15% of the memory at the peak. IDs as `Uuid` instead of `DataValue`, and dropping its maps
  before the rows are made, would help. Lane `reach` has the file.
- `dependencies_of`: 1.8%. It reads `Cargo.lock` again for each member. Lane `cache` has the file.
- Making the other rows: about 10%, on one thread. The tables do not depend on each other.
- With one arena of glibc (`MALLOC_ARENA_MAX=1`) the peak is about 150 MB lower with one thread, and parsing with four threads
  takes five times as long. So a good part of the memory of the process is free memory that another thread cannot use.

The programs are in `tools/pace`: copy `pace.rs` and `rows.rs` to `crates/ingest/ploke-transform/examples` to build them.

## One crate stored again after an edit (2026-12-30, third part)

Measured with `tools/pace/edit.rs`: ploke's workspace at `69c448be0` is stored, one function is added to
`ploke-eval/src/spec.rs`, and the crate is parsed and stored again as the app does it. Without the keyword index and
vectors, so the peak is lower than that of the whole app. "Live" is what the program holds, "process" what the system
gives it. MB; before is `0806f4812`, nomon is `796c51eca`; four threads.

| | nomon | before | now |
|---|---|---|---|
| Live before the scan: the database | 134 | 215 | 215 |
| Live after the parse | 188 | 314 | 314 |
| Live at the peak | 341 | 486 | 384 |
| Of that above the database | 206 | 271 | 169 |
| Process, peak of the first scan | 531 | 760 | 670 |
| Second and third scan, ms | 2,830 to 3,110 | 3,400 to 3,510 | 3,500 to 3,550 |
| First index: live at the peak | 256 | 389 | 405 |

The shares and counts below are from the same measurement at `bc17f0d14`, before lanes `reach` and `derives`.

**What was alive at the peak, before:** the database 44%, all new rows of the crate 51% (put there before the first
table was compared), what was left of the graph 4%. Old rows were not in it: they were read later, one table at a time.

**Now** a table is compared as soon as it has all its rows, and rows that are stored already are dropped at once. Old rows are read
for 2,000 IDs at a time, because Cozo holds each row of a result twice, and the lists of IDs (`crate_ids`) for one
table at a time. The changes of all tables still wait for the one import at the end, so a failure leaves the old
state. A row that comes for a table after its comparison is an error that names the table.

What is alive at the peak now: the database 56%, the graph of the crate about 27%, the rows of `type_use`,
`type_contains` and the like 14%.

**The database itself is larger than nomon's by 81 MB** (97 then), because it has more: implementations that derives make (18,100
rows of `impl`, nomon 3,621), so also more `type_use` (136,000, nomon 74,000), `type_user` (74,000 rows, 14 MB), calls of
macros (19,661 rows, 14 MB) and the links between packages.

**The time** of a scan is 1 s for the parse and 2.6 s for storing (3.2 then). Half of storing is Cozo reading the old rows by their
IDs; a hash for each table would spare most of it (question to the owner). Nomon stores in 1.9 to 2.1 s, with fewer rows.

**Free memory that the process keeps:** after the first index the process has 640 MB, of which 231 are in use. One call of
glibc's `malloc_trim(0)` gives back about 270 MB in 30 ms; with one after the index and one after each scan the peak of the scan
is 670 to 690 MB instead of 720, and 360 to 400 MB remain between scans. It is no other allocator, but an `unsafe` call that only
glibc has. Not built.

## The packages of each member, read once (2026-12-30)

While rows were made, `Cargo.lock` was read and parsed again for each member, to write the table `dependency`. The parse has just read it,
once for the workspace, so now it also gives the packages of each member (`CrateContext::packages`). First index of
ploke's workspace, 29 crates, four threads: storing 4.01 -> 3.87 s (mean of five runs each; single runs differ by up to
0.4 s). A package alone gains one reading of its own lock file, a few ms at most: `ash` stays at 1.9 s.

## The keyword index (2026-12-30, with lanes `derives` and `leftapp`)

The largest step of the first index of `ash`, and one that is made again after each edit. Three lanes worked on it at the same time:
`derives` lists the items without reading links, `leftapp` reads the names of all impls with docs at once, and this lane has the rest.
(This lane had both of the others too. Theirs were merged first and stay.)

- **The texts are cut into tokens on all threads**, with the `rayon` that `ploke-db` has already. A part of a name is a piece of
  the text. Before, each had a list of its characters and a new text of its own, twice: once to count, once to index. Counting and cutting are one
  function now, so they cannot differ.
- **A document has each of its tokens once.** `bm25` lists a token at each place, always with the same value, and looks for the first.
  In a query the places count, so there they stay.
- **The row of a macro call is read once**, not again for each item that the call made. The row has all the text that the call
  made. In `syn`, listing all items with their texts: 560 -> 160 ms.

Reading all items, their texts from the files, and making the index; ms, four threads, middle run of four or five:

| | `985f37ea7` | `92a71a51e`, with the other lanes | now |
|---|---|---|---|
| `ash` | 3,920 | 1,454 | 1,125 |
| `ploke` | about 5,000 | 4,303 | 1,870 |
| `syn` | 694 | 740 | 239 |

**Checked:** in 1,134 downloaded packages the items, their texts, the list of items without a vector and the results of 200 searches in each
with all scores are the same, bit for bit (`tools/pace/keyrows.rs`, run by `rows.sh`; `keys.rs` measures).

**What is left of the first index** (four threads): of `ash` parsing 0.8 s, linking 0.15, storing 1.8, keyword index 1.1. Vectors come after that. With a model
that answers at once, `ash` needed 3.7 s for 615 batches and `ploke` 6.6 s for 931 before the next section; a real model takes far longer.

## Texts for vectors, batch by batch (2026-12-30)

The indexer lists all items without a vector once and reads them in batches of 32. A batch with an item that a macro made looks up the calls that made
it, which took 7 ms, against 1.1 ms for a batch without one. In `ploke` 804 of 931 batches had such an item.

- **The list goes kind by kind, and in each kind file by file, then call by call for what macros made.** Before, it was in the order of the IDs, which is as
  good as random: a batch touched about 30 files and up to 32 calls. Now 170 batches of `ploke` have made items. A batch also reads fewer rows of files, and each of them
  lists everything in the file. The model is asked file by file, so fewer source files are opened again and again.
- **Files of `include!` are looked up only for items below an `include!`.** The first query passes the calls anyway and now says so. Before, the way
  up was walked call by call for each item (5,423 queries in `ploke` by the count of lane `speed`, now 40).
- **The row of a call is read once in a batch,** not three times.

Listing and reading all batches; ms, four threads, middle of three runs in turns, `8c5376219` against this:

| | Items | Before | Now | Batches with made items |
|---|---|---|---|---|
| `ploke` | 29,764 | 6,369 | 2,111 | 804 -> 170 |
| `ash` | 19,674 | 1,551 | 1,000 | 414 -> 120 |
| `syn` | 2,995 | 687 | 272 | 88 -> 43 |
| `tokio` | 2,719 | 209 | 135 | 80 -> 27 |

Memory at rest and at the peak is the same within the runs (`ploke` 713 to 739 MB before, 721 to 731 now).

**The other way, and why not:** look up all made items once for a run and hold their texts. The lookup takes 0.28 s for `ploke`, against about 0.6 s now for that part,
so it would save about 0.3 s. But a run with a real model takes minutes, and a rescan can store changes in between. So each batch would have to
check the held texts against the calls as they are by then, and those rows have the texts: a safe check reads what the lookup reads. A cheaper one
(the hash of the crate) trusts that every change of a row changes that hash. It would also hold 3.8 MB for the whole run.
Reading afresh needs no check. The test `a_batch_has_made_items_as_they_are_by_then` changes and deletes made items after the list was made; with texts held in a
trial it fails with the old text.

**Checked:** in 1,134 downloaded packages and the 17 crates of `ploke` the set of items without a vector, and all that is read for each of them, are the same.

The order also decides in which order vectors go into the index of Cozo. No search uses that index now (`nearest_items` compares all vectors), so
nothing that is found changes. If it is used again, its quality should be measured with this order.

`keys pend <workspace> <rounds> <out>` in `tools/pace/keys.rs` measures this, and with `READ=<file>` it writes all that is read.

**Found on the way, repaired in the section below:** a rescan can store changes while the model works on a batch, and nothing compares the items again when their vectors are
written (`embed_batch` in `ploke-embed/src/indexer/mod.rs`). An item that changed in that time gets the vector of its old text and then counts as done.
This was so before.

## Whole packages read for one name (2026-12-30)

For the name of an attribute or derive the root file of a package is asked first, and the whole package only if the root is not sure. A sure answer of
the root was thrown away if a doubt about *another* package was open, such as `use other::*` in the asking file. So `#[tokio::test]` read
all of `tokio`, and `#[derive(Serialize)]` all of the packages of serde. Now the root's sure answer counts.

Parsing `ploke` (17 crates): 7.85 -> 7.3 s with one thread, 3.63 -> 3.3 s with four; packages read in three rounds 207 -> 186, in 5.0 -> 3.7 s.
All rows are the same in 1,134 downloaded packages, and in `ploke` also after five edits. Test: `a_glob_of_one_package_leaves_another_unread`.

## No vector of an old text (2026-12-30)

`embed_unchanged` (`ploke-db/src/multi_embedding/db_ext.rs`) writes the vectors of a batch and, in the same transaction, compares each item with what was read for
it. An item that changed or is gone gets nothing and stays in the list of items without a vector, so the next run does it with its new text.

- **Two hashes are compared:** the `tracking_hash` of the item and the `file_hash` of its file. The first leaves out comments and spaces, which the text has. A rescan removes the vectors of all items in a changed file for that reason, and a late batch must not bring them back.
- **It reads `@ 'END'`, not `@ 'NOW'`.** Cozo gives a script its time before the script waits for its turn. If a rescan is stored while it waits, `NOW` is before that and shows the old rows. The test for this fails with `NOW`.
- **Cost:** 1.4 ms for a batch of 32, 1.3 s for all of `ploke` (2.4 s for writing the vectors without it, no index). A first version that climbed from each item through all 15 tables took 3.3 ms.

Tests: `a_vector_is_written_only_for_the_text_it_was_made_from` (nothing changed, an item deleted, only a comment changed, a macro that makes another text, a call written in another way whose items keep their rows),
`a_changed_macro_of_another_file_leaves_no_old_vector`, `a_vector_that_waited_for_a_rescan_is_compared_with_its_rows`, and in `ploke-embed` `an_item_whose_file_changed_since_its_batch_was_read_gets_no_vector`. The three in `ploke-db` were run without the check and failed.
