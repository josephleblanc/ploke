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

## Why a name behind a feature that is off was "maybe"

How it was before the next section.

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

## Features: a member is read as `cargo build --workspace` compiles it

Branch `wren/m-build-features`. It changes which configuration ploke reads, so it waits for the owner (question 26).

`discovery/mod.rs` took the default features of the member alone, and Cargo builds it once with all that the others ask for. Now
discovery asks `Build` (`parser/expand/features.rs`), which already worked these features out for the macros of dependencies.

- **Two sets.** `cargo test` can turn on more, by `[dev-dependencies]`. Normal code is checked against the features of a normal
  build, tests against those of a test build, as `cfg(test)` already was. Columns `is_on` and `in_tests` of `crate_feature`.
- **A name behind a feature that is off** is not there. It stays "maybe" where the features are not known: a package that could ask for more
  is not on this machine, or the library also runs while others are compiled, with a feature that it does not have here.
- **Another member's manifest changes what this one has.** The features are part of the hash of what a member was read from. After
  a scan of one package the app also asks which others have other features now (`crates_with_other_features`) and reads those.

| | Before | Now |
|---|---:|---:|
| Members with features that were on and not read | 8 | 0 |
| Items in the graph: functions, methods, impls | | +185, +723, +811 |
| structs, enums, modules, others | | +108, +29, +36, +10 |
| Items gone | | 1: `try_parse_file_with_legacy_keyword_fallback` for `not(feature = "convert_keyword_2015")` |
| `check-reach`, written code without tests: clear, of all | 1,308 of 34,177 | 1,977 of 34,359 |
| forbidden, can't tell | 1,290, 31,579 | 1,292, 31,090 |

The IDs of all other items are the same.

**Compared with rustc:** `cargo xtask compare-rustc --members` checks the workspace and takes what rustc makes of each member. For
all 27 members with a library, ploke reads with the features that rustc was called with. No item is missing or extra because of a
feature. What differs has other causes:

| Count | What |
|---:|---|
| 183 missing in `syn_parser`, 1 in `ploke-core` | made by procedural macros, which ploke does not run |
| 3 missing, 1 extra in each of 4 packages | the frame that rustc puts around procedural macros |
| 29 methods with another signature | `#[async_trait]` rewrites them |
| 7 extra in `syn_parser_fixtures` | **an error of ploke**: a file that starts with `#![cfg(..)]` which does not hold is not left out. Older than this |
| 5 other signatures | variants for tests only, and `std::error` for `core::error` |

**The loop builds less than the workspace:** `cargo build -p ploke-eval --bin ploke-eval` has the same features in all members but one:
`syn_parser` has no `test_tables` there. No code in ploke is for `not(feature = "test_tables")`, so the loop has nothing that the
graph lacks. Nothing watches this: a new `cfg(not(feature = ..))` can change it.

**One more way into F138.** A module that is declared once for tests and once for the rest stops the package with an error. Now
a feature that only `[dev-dependencies]` turn on can do that too: `tokio` 1.52.3, read alone, has two `crate::runtime`. Of 945
packages from the registry it is the only one, and no member of ploke has it. As a dependency tokio is read as before: there
tests and `[dev-dependencies]` do not count (`ActiveCfg::of_dependency`).

**Files under a `#![cfg(..)]` that does not hold** are question 5 in [test-targets.md](test-targets.md), parked by the owner. In ploke
these are the 7 items of `syn_parser_fixtures`, in `debug_printers.rs` and `paranoid/module_helpers.rs`. A known fault, no repair here.

**While others are compiled**, `syn_parser`, `ploke-core` and `ploke-error` also run with fewer features. The graph has them once, with
those of the program.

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
