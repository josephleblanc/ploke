# Related types: which table, and what a search costs

2026-12-30, lane `related` of [MERGE.md](MERGE.md). Release builds on a build machine.

## The table

To find who uses an item in a type, the links have to be read from the item back to its users. Wren's version stored the
three tables of types a second time in that direction. The merged version stores one table, `type_user`: item, role and
user, with the depth of the nearest use. It is computed from the parsed crate before anything is written, in 7 to 114 ms.

Size is a share of the whole database in memory, before the change. Time is the median for one lookup of the users of 12 items.

| Package | Three tables | `type_user` | Time, three tables | Time, `type_user` | Time, neither |
|---|---:|---:|---:|---:|---:|
| `petgraph` 0.8.3 | 26.3% | 11.7% | 6.6 ms | 1.8 ms | 49 ms |
| `syn` 2.0.100 | 21.5% | 7.5% | 8.1 ms | 1.7 ms | 38 ms |
| ploke's workspace | 21.4% | 5.6% | 8.2 ms | 1.2 ms | 505 ms |
| `itertools` 0.14.0 | 28.0% | 9.7% | 1.6 ms | 0.4 ms | 30 ms |
| `ash` 0.38.0 | 24.7% | 10.0% | 8.8 ms | 1.7 ms | 191 ms |
| `typenum` 1.20.0 | 32.9% | 8.5% | 676 ms | 6.1 ms | 2,380 ms |

With one of the three tables left out, ploke's workspace takes 56 ms (without the one for `type_relation`), 118 ms (`type_use`)
or 336 ms (`type_contains`).

`type_use` has its owner first in the key now. That costs nothing in memory and 0.6% in the saved file, and what an owner
uses is found in 0.6 instead of 101 ms.

`type_user` also takes the place of `type_impl`, which is not taken off the sizes above.

What it does not say: an owner that uses an item twice in one role has one row, for the nearest use. The paths between are
still read from the three original tables.

## What a search costs

Ten keyword searches in ploke's workspace with the limits of the app: 15 results, 256 tokens for each, 8,196 in all. A token
is counted as 4 characters. Time is the best of 5.

| | Without related items | With |
|---|---:|---:|
| Time, mean | 14 ms | 74 ms |
| Time, slowest | 22 ms | 90 ms |
| Tokens, mean | 2,365 | 6,410 |
| Parts, mean | 15 | 52 |

At most 48 related items are added (`TypeContextConfig::max_expanded_hits`). Part of the time is spent on reading their code.
This was measured before a struct was shown for its field, which can add parts and one short query. It was not measured again.
