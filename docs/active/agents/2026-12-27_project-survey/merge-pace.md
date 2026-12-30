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
