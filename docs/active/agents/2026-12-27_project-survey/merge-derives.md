# What the impls of built-in derives cost, and how much of them to store

For the owner to choose. Level (a) is built. Levels (b) and (c) were only measured, with a temporary change.

`#[derive(Clone)] struct Lamp;` makes `impl ::core::clone::Clone for Lamp { fn clone(&self) -> Self { .. } }`.

- **(a) Everything**: the impl, its methods, and the types of their parameters and results.
- **(b) Names**: the impl with its header, bounds and trait, and its methods by name. No parameters, results or their types.
- **(c) Only the impl**: header, bounds and trait. No methods.

## Numbers

Rows and size of the saved database. "None" hides all derives of the text. Parsing and storing in seconds, release
build, best of 3 (`ploke`) or 5; storing was measured once. Measured on `wren/m-cache` with the change of this lane.
`ploke` is its 17 crates, which have 12,321 derived impls.

| | none | (a) before sharing | (a) now | (b) | (c) |
|---|---|---|---|---|---|
| `ploke` rows | 623,609 | about +303,200 | +226,319 (+36%) | +140,008 (+22%) | +111,706 (+18%) |
| `ploke` MB | 152.0 | +64.1 | +49.5 | +32.3 | +25.1 |
| `ploke` parsing | 2.3 | 3.5 | 3.5 | 3.4 | 3.5 |
| `ploke` storing | 2.4 | 3.9 | 3.3 | 3.1 | 3.1 |
| `petgraph` rows | 79,895 | about +13,300 | +12,561 (+16%) | +9,791 (+12%) | +8,936 (+11%) |
| `petgraph` MB | 17.9 | about +2.7 | +2.7 | +2.1 | +1.9 |
| `tokio` rows | 30,464 | about +1,900 | +1,634 (+5%) | +970 (+3%) | +778 (+3%) |
| `tokio` MB | 8.2 | about +0.4 | +0.3 | +0.2 | +0.2 |
| `syn` rows | 72,222 | +31 | +31 | +15 | +12 |

"About": from a run on an earlier state of the branches, as the difference to its own "none". `syn` has its impls written
out in the text, so it has few derives. Parsing `petgraph`, `tokio` and `syn` differs by less than the runs of one level do.

The level does not change the time to parse. It is a question of space only.

## What could no longer be asked

| | (b) | (c) |
|---|---|---|
| Agent: which traits does `Lamp` have, with which bounds, from which derive | same | same |
| Agent: look up `Lamp::clone` | found, without signature | not found; the impl is |
| Agent: which functions take or return `Lamp` | derived methods are missing (`&Self` in `eq`, `cmp`, ..). They are the same for each item, so little is lost | same as (b) |
| Trait resolution (lane `traits`) | same: it needs the header, the bounds and the trait | same |
| Call graph: the target of `lamp.clone()` | the method | only the impl. The methods of each trait have to be known from a list in the code |
| Call graph: the type of `lamp.clone()`, for `lamp.clone().light()` | has to come from a list of the 9 traits and their signatures, since `core` is not in the graph | same as (b) |

## Suggestion

Keep (a). (b) saves another 17 MB of 201 for `ploke` (9%), and the call graph would then need a second source for the
types of these methods. If space matters more later, (b) is the better one of the two: (c) saves only 7 MB more and
takes away the targets of calls.

## Is the lookup of `Clone` or `Debug` needed?

A derive macro of another crate can hide the built-in one: `use derive_more::*` brings its own `Debug`. So a name is
looked up, but a package is read only if a `use package::*` is in reach. Without such a line nothing is read.

In `ploke`, on `wren/m-cache`, such lines (`ratatui`, `rayon`, `tracing_subscriber`, `httpmock`, ..) cause 11 readings
for the built-in names. They take most of the 0.7 s that built-in derives add to the first scan. A scan that has the
packages from an earlier one does not read them again.

| `ploke`, parsing | no derives | built-in derives only | all derives |
|---|---|---|---|
| `36d9916a0`, without `cache` | 2.4 s | 3.6 s | 6.3 s |
| `wren/m-cache` with this lane | 2.3 s | 3.0 s | 3.4 to 3.5 s |

Two steps are left. Both are in `parser/expand/packages.rs`, which lane `cache` is changing, so they are not built:

1. A package is read again with all features if its text has a `use` that ends in the name. For `Debug` that is nearly
   always `use std::fmt::Debug`, which is the built-in derive itself. Leaving out such lines for the 9 built-in names
   gives the same answers and saves 4 of the 11 readings (0.16 s if they run one after the other).
2. The first reading could be left out if the text of the package shows that it cannot give the name: no
   `proc_macro_derive`, and no `use` that leads out of the package except to `std`. A macro of a third package that
   writes such a `use` would be missed, so this needs a decision first.

## Saved databases

Sharing the types changes what is stored, so this is data format 4. Databases of format 3 are refused, also the shared
test databases of the corpus. `cargo xtask fixtures regenerate --typed` stops at the first one that needs an OpenRouter
key; `cargo xtask recreate-backup-db --fixture corpus_chrono_type_graph` and so on makes the others, under a name with
the date of the day.
