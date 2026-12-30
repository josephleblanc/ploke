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

On the whole merge (`3cb9f3ee3`, with lanes `cache`, `pace` and `deps`), level (a) for `ploke`: 697,882 -> 938,673 rows (+35%),
170.4 -> 224.2 MB, parsing 1.7 -> 3.0 s, storing 3.1 -> 4.0 s.

## With and without derives, beside nomon's version

`ploke` (its source at `69c448be0`), release build, median of 3 runs in turns, `41c0e4e6c`. No vectors are made in this
measurement, so "ready" is the first index with the keyword index. nomon is `nomon/pipeline-tests` at `796c51eca`.
"Without" does not look at any derive, also not at those of packages (serde and so on), which are then not listed
either. It is a temporary change for the measurement, not a setting that exists.

| | nomon | without | with |
|---|---|---|---|
| First index until ready | 10.2 s | 8.8 s | 12.0 s |
| Scan after an edit in the largest crate | 2.9 s | 2.7 s | 3.7 s |
| The same with the keyword index | 7.9 s | 6.7 s | 7.9 s |
| Scan after an edit in a small crate | 15 ms | 51 ms | 84 ms |
| Peak memory | 746 MB | 729 MB | 907 MB |
| Memory at rest after the first index | 354 MB | 403 MB | 494 MB |
| Saved file | 148 MB | 178 MB | 237 MB |
| Rows | 608,053 | 724,785 | 986,746 |
| Question: list all calls that are not expanded | - | 5 ms | 416 ms |
| Question: edges of an item | 12 ms | 88 ms | 536 ms |

Most of the last two rows is not the impls. `macro_calls::gaps` takes about 0.1 ms for each call that is not expanded,
and 4,172 derives of packages are such calls. A version that records the built-in derives as switched off has 18,439 of
them: listing takes 1.8 s, the edges 1.9 s, and the first index is hardly faster (11.3 s). So a switch must not work that
way.

### Where the time goes

`a6026de13`, median of 4 runs in turns, with timers put in for the measurement. In this run derives cost 2.5 s until
ready (3.2 s in the one above: runs differ by up to 1 s) and 0.9 s of the scan.

| | First index: without | with | Scan of the largest crate: without | with |
|---|---|---|---|---|
| Parsing | 2.33 s | 3.27 s | 0.76 s | 0.92 s |
| of that, reading packages that a derive's name can lead to | - | 1.03 s | - | 0.00 s |
| of that, making and visiting the impls | - | 0.15 s | - | 0.07 s |
| Linking types | 0.17 s | 0.21 s | 0.06 s | 0.09 s |
| Making rows | 1.24 s | 1.57 s | 0.47 s | 0.69 s |
| Comparing with what is stored | 0.22 s | 0.29 s | 1.24 s | 1.75 s |
| Import | 1.22 s | 1.68 s | 0.00 s | 0.00 s |
| Listing what is not expanded | 0.01 s | 0.41 s | - | - |
| Keyword index | 3.94 s | 4.21 s | 4.00 s | 4.17 s |

The packages are read once. Without derives some of them are never read, so the time is not only that of the lookup.

**Keyword index.** It has the same 29,764 items with and without derives, so nothing of a derived impl is in it, nor
has any of them a vector. But the query for these items went through all links of a file, also to each derived impl and
method, and a new keyword index asks it twice. It now takes the module from the row of each item and reads no links.
Median of 4 runs in turns:

| | Before | After |
|---|---|---|
| The query, with derives | 0.79 s | 0.49 s |
| The query, without | 0.57 s | 0.41 s |
| Keyword index, with derives | 4.59 s | 3.93 s |
| Keyword index, without | 4.14 s | 3.75 s |
| First index until ready, with derives | 13.0 s | 12.1 s |

The list of items without a vector (`list_pending`) went the same way and has the same change; its time was not measured.

## Derives that rustc refuses

61 sources, each asked alone with rustc 1.101. ploke made an impl, or said nothing, for these; now each has a gap that
names the cause:

| Source | rustc | Gap |
|---|---|---|
| A macro call in the type of a field, and the item has type parameters | error | the call in the field |
| A derive on a function, trait, alias, impl, module, constant, static, `use`, `macro_rules!`, method, `extern` block or macro call | E0774 | only a struct, an enum or a union can have a derive |
| The same derive twice on an item | E0119 | the item has this derive a second time |

Already right: `Default` on an enum with no, two or a wrong `#[default]`; derives on a union other than `Clone`, `Copy` and `Eq`;
lists that are not well formed; names that do not exist.

Not recognised, since all impls of the program are needed: `Eq` without `PartialEq`, `Copy` without `Clone`, a derive beside an
impl by hand. Also not: `#[default]` without `derive(Default)`, where the error is about the attribute, and derives on a field,
variant, parameter or statement, where ploke looks at no attribute macros.

An attribute macro above a derive (`#[some_macro] #[derive(Clone)] fn f() {}`) may take the derive away, so rustc can
accept it. `a6026de13` does not look at that and says that the derive is refused. Lane `attrs` has this case.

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
looked up, but a package is read only if a `use package::*` or `#[macro_use] extern crate` is in reach. Without such a
line nothing is read.

In `ploke` such lines (`ratatui`, `rayon`, `tracing_subscriber`, `httpmock`, ..) cause 11 readings for the built-in
names. A scan that has the packages from an earlier one does not read them again.

| `ploke`, first scan, parsing | no derives | built-in derives only | all derives |
|---|---|---|---|
| `36d9916a0`, before `cache` and this lane | 2.4 s | 3.6 s | 6.3 s |
| `3cb9f3ee3`, with both and `pace` | 1.7 s | 2.6 s | 3.0 s |

Of the 1.9 s of processor time that built-in derives still add, about 0.75 are these readings and 0.3 are making and
visiting the impls. Making the impls as text and parsing that is not what costs.

Two steps are possible and not built, since each needs care not to give a wrong answer silently:

1. A package is read again with all features if its text has a `use` that ends in the name. For `Debug` that is nearly
   always `use std::fmt::Debug`, the built-in derive itself. For a plain name that is reached only through `use x::*`,
   such lines could be left out. This saves 4 of the 11 readings.
2. The first reading could be left out if no package below this one has a `proc_macro_derive` of the name. But a
   package can also give another derive that name (`pub use x::Foo as Debug`), so the texts of all of them count.

## Saved databases

Sharing the types changes what is stored, so this is a data format of its own (6). Older databases are refused, also the shared
test databases of the corpus. `cargo xtask fixtures regenerate --typed` stops at the first one that needs an OpenRouter
key; `cargo xtask recreate-backup-db --fixture corpus_chrono_type_graph` and so on makes the others, under a name with
the date of the day.
