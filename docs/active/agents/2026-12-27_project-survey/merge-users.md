# Lane `users`: what keeps "who uses this" from being all of them

`users_of` answers with `ploke_core::Answer`: `All`, or `AtLeast` with the gaps. It says who *names* an item, in a type, an
impl, a `use` line or in code. Who uses an alias or an associated type that stands for it is a question about that alias or type.

| Gap | From | What would resolve it |
|---|---|---|
| What code names | for a module or a macro | Not stored: code names those only on the way to something else. For all others see "One answer for types and code" |
| Names like the item, with a cause (the possible users) | `outside_gap`, `open_name` | the package loaded, the macro expanded, the feature decided |
| Other open names, which an unknown `use .. as ..` could give the item | the same | the same |
| Macro calls that are not expanded, in packages that can have the item | `crate_ids` of `macro_gap` | the macro expanded |
| Items that could not be read | `crate_ids` of `unread_item` | the parser |
| Packages that are not loaded and can have the item | `dependency` | loading them |

## The table `open_name`

Names that stay inside a package and have no link were counted in a log line and then forgotten: `NotFound`, `Missed`,
`MaybeFromMacro` and such. syn_parser itself has four `NotFound`, so an answer without them could be `All` and be wrong.

Shapes that were compared:

1. **Rows in `outside_name` that start with `crate`.** No new table, but the stage that links packages would have to skip
   them, and every reader of `outside_name` takes its first name for a package.
2. **Only a number for each crate.** Enough for "at least", but the function that names the item is then not told.
3. **A table of its own (built).** `open_name { namespace, source_id => kind, cause, path }`, one row for each name.

rustc has no such state: `rustc_resolve` keeps a name undetermined (`Determinacy::Undetermined`) only until all macros are
expanded, and what is left is an error. rust-analyzer looks for the text of the name and resolves each place it finds
(`ide-db/src/search.rs`, `FindUsages`); a place that it cannot resolve is left out without a word.

## Three tables so that a question starts from the item

`users_of` read every name without a link, and `gaps_in` and `gaps_at` every call that is not expanded, for each question.

| Table | Key | For |
|---|---|---|
| `open_name_at` | crate, name, source | which open names are called like the item. The crate comes first, as in `outside_user` |
| `open_total` | crate, package, cause, detail | how many open names there are, without reading them |
| `gap_at` | item, call | which calls that are not expanded stand in an item or on it |

Shapes that were compared:

1. **The name first in the key.** One lookup in place of one for each crate that can have the item (at most 40 in ploke).
   But all rows of a crate are found, replaced and removed by the ID that they start with; it would need a way of its own.
2. **`open_name_at` with cause and path in it.** Saves a join by the source, and repeats what `outside_gap`, `outside_name`
   and `open_name` have. The join is by their key, so it is not built.
3. **The calls that are not expanded as a list in the row of each item.** Changes 12 tables.

rustc keeps such maps in its metadata by definition (`rustc_metadata/src/rmeta/mod.rs`, `CrateRoot::tables`), one for each
kind of question. rust-analyzer keeps `ItemScope::unnamed_trait_imports` and the calls of a module in its `DefMap`.

For a module, `gaps_in` still goes up from all calls: what is in a module can be most of a package.

## "From `std`" in code, counted for ploke

A name that a glob import could bring too is said to be of `std` only if no feature that is off and no macro call can have it.
Lane `calls` said `std` in such a case. Both rules were run on the same source of ploke, with a small workspace as control in
which they differ in one name.

- Names in code that the rule turned from `std` into a gap: **0** of 87,778.
- That is because code keeps both readings of `Vec` behind `use other::*`, `std::prelude::v1::Vec::new` and
  `other::Vec::new`, and each is linked alone. So these places have a `std` reading and an open one beside it, with either rule:

| Cause of the open reading | Places | Items with such code |
|---|---:|---:|
| `NotStored`: a dependency that is not loaded (`rayon` 1,090, `ratatui` 716, `cozo` 505, `colored` 434 gaps) | 3,509 | 1,173 |
| `MaybeFromFeature`: a member with a feature that is off (`syn_parser_fixtures` 951, `syn_parser` 422 gaps) | 1,213 | 465 |
| `InsideItem` | 1 | 1 |
| `MaybeFromMacro` | 0 | 0 |

The most frequent with `MaybeFromFeature` are `None` 686, `Ok` 282, `Some` 231, `to_string` 63, `Vec` 47 (gaps; a place can have
several). In signatures and `use` lines the same cause has 1,255 names.

## Why a name behind a feature that is off is "maybe"

For one build it is not: the name is there or it is not. It is "maybe" because the graph is that of no build of a workspace.
`discovery/mod.rs` reads each member with `ActiveCfg::of_package`: the default features of that member alone. Cargo builds it once
with all that the others ask for. `link.rs` (`with_less`) therefore calls every name open that a package with any feature off does
not have. No rows are shared by several builds, and inside one package a name that a `cfg` leaves out is simply not there.

What Cargo says (`cargo build --workspace --unit-graph`, the same with `cargo test`) that ploke does not read:

| Member | Features that the build turns on |
|---|---|
| `syn_parser` | `convert_keyword_2015`, `test_tables` |
| `ploke-core` | `cozo`, `json`, `parallel-hash`, `read-tokio`, `tokio` |
| `ploke-error` | `serde` |
| `ploke-io` | `notify`, `watcher` |
| `ploke-llm` | `live_api_tests` |
| `ploke-protocol` | `record-types` |
| `ploke-records` | `llm-response`, `protocol`, `tool-contracts` |
| `ploke-tui` | `convert_keyword_2015` |

The other members have no feature that another one turns on. `syn_parser_fixtures`, with the most open names, is one of them.

Two repairs, tried on ploke with a switch that is not in the code. In B, a feature that is off counts as "not there":

| | Now | A: "maybe" only for the features in the table | B: each member read with the features of the build |
|---|---:|---:|---:|
| Places in code, open because of a feature | 3,040 | 1,460 | 0 |
| of these beside a reading in `std` | 1,221 | 409 | 0 |
| Names in signatures and `use` lines, open because of a feature | 1,255 | 834 | 0 |
| Links between packages | 9,300 | 9,300 | 10,080 |

B adds what the build compiles and the graph does not have today, without a word about it: 185 functions, 723 methods, 811 impls,
108 structs, 29 enums, 36 modules and 26 others. One function goes. A list of the names that a `cfg` leaves out, the first idea, would
mark such a name and still not have the item.

`parser/expand/features.rs` (`Build`) works these features out already, for the macros of dependencies, and its tests compare them
with Cargo. Where it is not sure (`Enabled::is_sure`), the name has to stay "maybe". A narrower command has fewer features:
`cargo build -p ploke-tui` builds `syn_parser` without `test_tables` and `convert_keyword_2015`.

## One answer for types and code

There were two functions `users_of`: one for types, impls and `use` lines, one for code. Whoever asked only one of them could take
an item for unused. Now `package_links::users_of` is the only one, with the users in code in `PackageUsers::code`.

- **A type or trait has the users of its parts.** Code that names `Mode::Off`, `Lamp::MAX` or `<u8 as Stat>::stat()` uses `Mode`,
  `Lamp` and `Stat`. Before, both functions said that nobody does. `User::target` says which part it is.
- **Its own methods do not count**, and neither does a function that calls itself.
- **A call of a method on a value whose type is not known** can be a use of each type with such a method. These are only counted
  (`OwnMethods`): one type can have thousands.
- **A name of a package that cannot have the item is no gap**, as for signatures: `libc::open` cannot be `ploke_db::open`. For
  `to_uuid` that leaves 17 of 98 gaps.
- **A variant** is refused with an error: its users are among those of the enum.

| Way to find the gaps | Why not, or why |
|---|---|
| Read the gaps of all code at each question | 0.9 to 1.1 s for ploke, for each lookup of the tool, and more with each package |
| Keep them in memory | A second copy of what is stored, to be kept right with each write |
| **`open_code_at` and `open_code_total`**, made when packages are linked | Chosen: the same way as `open_name_at` and `open_total`. 17 to 154 ms in ploke, 132,000 rows |

A test compares the index with reading all code, for every item of a package that two others use.

**What is still open in nearly every answer:** of the first 300 items of each kind in ploke, none has a complete one. The largest causes for
`to_uuid`: the code of 13,780 derives is not known, and 8,470 items call a macro that is not expanded. A derive of `std` names no
function of ours but the methods of traits, so for a function that cause could go. It was not changed here.

`read-packages` before (`33bd5cee6`) and after: 946 packages, 1 refused as before. No row is gone or changed but `data_format`; new are the two
tables (990,383 and 6,212 rows) and their part of `crate_ids`.

## Names that the graph cannot follow, by cause

`check-reach` on 4eab1161e, written code without tests. Counted are the calls and other names in a function itself, and the functions
with such a name (by path). In `name` 6,102 places in 1,991 functions, in `not-in-graph` 381, in `doubtful-link` 146. Measured with a
print that is not in the code.

| | Cause | Places | Functions | Example | Who settles it |
|---|---|---:|---:|---|---|
| 1 | **Names of one macro call share its place.** Each path is sure, but `CodeGap` does not say so, and `check-reach` takes them for alternatives | 2,648 | 639 | `tracing::Level::TRACE`, `serde_json::to_value` of `json!` | nobody. Then they count as `package`: code that was not read |
| 2 | **`use unread::*` could bring the name** of the prelude, or of an own item | 1,644 | 441 | `Some`, or `rayon::prelude::Some` | nobody |
| 3 | **An item of a type or trait of `std`, or of an imported name** that could be a trait | 302 | 232 | `usize::MAX`, or `serde::Serialize::MAX` | `calls` in part |
| 4 | **`Type::f` of a package that was not read**: its own, or of a trait of `std` | 520 | 320 | `cozo::DataValue::from` | nobody, until packages are read |
| 5 | **`Type::f` in `std`**: its own, or of a trait | 490 | 371 | `PathBuf::from` | the whole record of `std`, which needs `rust-src` |
| 6 | **A feature that is off** | 337 | 185 | `ploke_records::llm_response::FullResponseLine` | B: 0 left |
| 7 | **A macro call in the same block could make the name** | 166 | 6 | `syn::Expr::If` in `attributes_of` | `calls`, bodies |
| 8 | Not found in the own package | 10 | 8 | `fs::write` in `spec.rs`, `r#default` | not looked at |
| 9 | **An item that stands in the code itself.** The graph knows it (`LeadTo::InCode`) and writes no row | 366 | 153 | `PROBE_ATTEMPTS` in `clear_stale`; `LAZY` of `lazy_static!` | nobody |
| 10 | **`Type::f`, held for doubtful by `check-reach`** because of faults 1 and 2 of the review of the call graph | 115 | 101 | `DbEvalStore::new` | nobody. The graph now asks the lookup that checks both |
| 11 | `use x::*` in code, for the same reason | 31 | 31 | `use KeyCode::*` | as 10 |

Row 6 has 322 places of `name` and 15 of `not-in-graph`. A few places of row 9 can have another cause: 7 of them have no
declaration of this name in their file or folder.
