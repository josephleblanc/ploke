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

Branch `wren/m-build-features`. The owner said yes on 2026-12-30 (question 26): ploke reads what Cargo builds.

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
| Items in the graph: functions, methods, impls (on `4eab1161e`) | | +185, +723, +811 |
| structs, enums, modules, others | | +108, +29, +36, +10 |
| Items gone | | 1: `try_parse_file_with_legacy_keyword_fallback` for `not(feature = "convert_keyword_2015")` |
| Items of the libraries that rustc has and ploke lacks (`--members`, macros of our own below) | 560 | 184 |
| `check-reach`, written code without tests: clear, of all | 1,793 of 37,053 | 2,561 of 37,262 |
| ... of these functions, methods and closures | 411 | 761 |
| forbidden, can't tell | 1,342, 33,918 | 1,345, 33,356 |
| Pieces with the reason "package read without the features of the build" | in 8 packages | 0 |
| First index of ploke, two runs | 26.6, 27.4 s; 1,737 MB | 28.7, 29.4 s; 1,752 MB |
| One new line in `ploke-core`, six edits | 2.6 to 2.9 s | 2.9 to 3.1 s |
| One new line in `ploke-tui`, six edits | 4.0 to 4.4 s | 4.3 to 4.6 s |
| A scan without a change | 31 to 57 ms | 50 to 93 ms |

Measured on `9b069e8e7` (before) and `9001317ae`, release, 4 cores; the pieces of `check-reach` after on `3f1678d0c`, which has some more code. The IDs of all other items are the same. No piece went from
"forbidden" to "clear" or from "clear" to anything else. The time goes into the items that were missing, and into asking for the features of
all members at each scan.

`check-reach --binary ploke-tui ploke-eval`: 463 clear functions compared, none reaches the list. It ended with an error for two groups of
closures, in `Impls::at_place` and `Impls::fits`: the judge had one name for all closures of a function, and one of the group is clear (only a
`matches!`: #4 and #1), while another one uses a `HashMap` (#5 and #0). Since `308a451fb` it takes each by the number that rustc gives it. Compared
with the MIR of 15 libraries of ploke, 8,751 numbers are the same and none is wrong; 1,307 closures that macros make are judged as a group.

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

## The record of `std` in the types

`parse_*_with_packages` takes a `KnownPackages` that can have a folder of records (`with_std`). If a package was built with a toolchain whose
record is there, all of its answers about `std` come from that record, and each process loads it once. If there is none, the list that is
written by hand stays, with its answers "at least".

| | |
|---|---|
| Which toolchain | What Cargo wrote down after the last build, `target/.rustc_info.json`. Without a build: none in the app, which says so and that `cargo check` is enough, and in `xtask` that of its own `rustc` |
| Who makes a record | `ploke` and `xtask`, when a package is read and there is none, in a process of its own (`StdMaker`). Out of the installed `rust-src`, which is required (question 21, decided on 2026-12-31); nothing is downloaded. `ploke-eval` and tests hand in no maker and have no records |
| A record comes, goes, or is of another toolchain | It is part of `inputs_hash`, so the package is read again, as with another compiler |
| A damaged file | Is not used, and the user is told (`Lost::StdTypes`) |
| Who chooses | `Member::impls`, so no caller can mix the list with a record. A tool did, and stopped with an index that the list does not have |

**Measured** on `28e7c3ec6`, release, 4 cores. `check-reach`, `read-packages` and `compare-rustc` are each once by hand and once with the record.

| | By hand | With the record |
|---|---:|---:|
| Pieces of ploke that change in `check-reach` | 0 | 3, from "can't tell" to "clear", each read in the source and right |
| `check-reach --binary ploke-tui ploke-eval` | exit 0, 313 clear compared | exit 0, 314 clear compared |
| Paths in code against rustc, 13 packages | 0 wrong | 0 wrong; 9 more are the same |
| 1,054 packages: code with another answer | 155 in 28 packages: "nothing fits" became the function of the package that is not stored | 111,278 in 901 packages, nearly all with fewer gaps |
| Rows of `open_code_at`, the names that open code could mean | 181 new | 298,395 gone, 71 new |
| Time of the middle package | 1.02 times | 1.19 times, eight of them more than twice (`csv-core` 0.4 s to 3.0 s) |

**What it does for the types.** Measured on `wren/m-all` after all lanes were joined, `compare-rustc --types`, 13 packages. Known and the
same as in rustc: 51,267 of the types of expressions with the record, 44,447 by hand; 9,836 of the names, 9,026 by hand. Open: 10,634 and
2,220 with it, 17,615 and 3,055 by hand. Wrong: 0 in both. `x.name()` has a known type at 5,920 places in place of 3,209.

Against rustc, the record first showed 5 wrong types and 86 places where nothing fits. What was wrong, by the rule of rustc:

| Places | What ploke had wrong | The rule in rustc | Repaired in |
|---|---|---|---|
| 4 "wrong" types in `indexmap` | Nothing about types: `std::collections::Bound` is `std::ops::Bound`. The comparison goes by paths, and the record called it by the old one | None. An item is its `DefId`, and a path is only printed (`visible_parent_map`, `rustc_metadata/src/rmeta/decoder/cstore_impl.rs`: the shortest, then the first that is met). **That the record takes the path next to the definition is a choice of ploke** | `Maker::tree` |
| 1 wrong type and 4 faults in `petgraph`, 2 faults in `syn` | `<usize as TryFrom<_>>::Error` counted as a type | An associated type of something open is a new unknown until that is known (`normalize_projection_term`, `rustc_trait_selection/src/traits/project.rs`) | `Ty::with_holes`, the only way from the solver into the types of code |
| 4 faults in `rayon-core` | `x.fmt(f)` in `impl fmt::Display` found no trait | The trait of an impl is in scope in it (`traits_in_scope`, `rustc_resolve/src/lib.rs`) | `Impls::site`, by lane `calls` |
| 9 faults in `tokio` | The way from `&mut [T]` to `[T]` ended at an impl that nobody has read | rustc has no unread code. Rule I1 in [design-trait-resolution.md](design-trait-resolution.md), with its conditions | `Impls::indexed` |
| The other 67, and all but 108 of 5,380 expressions in ploke | A variant by the type, such as `Ordering::Less`, was not found in the record | A path goes through an enum as through a module (`rustc_resolve`) | `Known::variant_at`, by lane `calls` |

**With a record, the list written by hand is not asked.** Three places still did: `Member::impls_in_code`, `VARIANTS` and `INDEXED`.

**Open:**

1. `target/.rustc_info.json` is taken as it is. A build, and so a child, can write there. Cargo keeps a fingerprint of the `rustc` it asked, and ploke
   does not compare it. Where an answer protects something, `rustc` itself has to be asked.
2. A path into a package that was not read can also mean a trait (`other::Light::shine()`). It is taken for a function of that package.
3. The slow packages. Read and not measured: each `from` on a type that was not read is tried against all `From` impls of `std`.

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

## All packages of `ploke-eval` in one database: a measurement

2026-12-30, on `4eab1161e`, release, 4 cores, 8 GB. Nothing of it is built. The throwaway is on `wren/m-all-packages-throwaway`; its commit says how to run it.

**What:** `cargo tree -p ploke-eval -e normal,no-proc-macro`: 510 packages, 17 of them ours, **493 from outside**, all on disk, each with its features in that build. Not read, only counted: 41 procedural macros, and the build scripts of 62 packages (their saved results were there). Beside them the database has all 30 members, as `check-reach` always reads them.

### Cost

| | Our members | With the 493 | |
|---|---|---|---|
| Packages refused | 0 | 0 | |
| Rows | 1,749,638 | 9,488,163 | +7.7 M, of them 0.6 M links |
| Read / store / link | | 55 / 42 / 7 s | One package after the other |
| Memory after that | 1.65 GB | 3.6 GB | |
| Peak of `check-reach` | 2.4 GB | **7.0 GB** | It fits the 8 GB, with nothing beside it |
| Facts, then answers | 14 s, 5 s | 69 s, 88 s | |
| Saved file | not measured | 2,384 MB | |

Types take most rows (`type_use`, `type_user`, `named_type`, `type_relation`, `type_contains`: 4.0 M), code few (`body`, `body_user`, `item_of_call`, `open_code_at`: 1.2 M).

**50 names stand for several versions, which have the same IDs today.** The throwaway puts the version into the namespace of packages that are not ours. Way A needs that for real (decision 1 in `design-dependencies.md`).

### Gain

Written code without tests, 35,009 pieces of all 30 members:

| | Before | After |
|---|---|---|
| Clear | 1,309 | 1,309 |
| Forbidden | 1,318 | 2,014 |
| Can't tell | 32,382 | 31,686 |
| ... with reason `package` | 4,208 | 643 |
| ... with reason `name` | 3,750 | 2,621 |
| ... with reason `doubtful-link` | 193 | 1,800 |
| ... with reason `not-in-graph` | 457 | 1,318 |
| ... with reason `unsafe` | 6 | 1,018 |

- **Nothing more is clear.** `package` was the only reason of 15 pieces. Behind it stand unknown types: of the 5,246 pieces that had it (derived ones counted here), 5,190 have `drop` now, 5,126 `method`, 5,041 `coercion`. From our code only 1,690 pieces in 71 packages are reached, since the way ends at the first method call. So this pays after types are known, and is needed then.
- **The new "forbidden" are nearly all one question for the list.** Of 821 such pieces (derived ones counted here) 794 have only the kind "foreign code": 450 end at `transmute` (`log::max_level`, `uuid::new_v4`, `syn`), 343 at `libc::sysconf` (`dirs::home_dir`). A rule for our own code does not fit the inside of packages.
- **`use unread::*`:** 2,011 places had such an alternative. Reading alone leaves 1,849: ploke does not take a feature as surely off, so `rayon` "may" have a `Some`. With the features taken as certain, which is what B brings, 415 are left, most of them from `syn_parser`, `serde` (its derives) and `eframe` (not in this build).
- **`Type::f` of a package** (`DataValue::from`) leads to the trait now, and waits for types.
- **`NotLoaded`:** 5,036 places, then 1,244. 1,080 of these are `$crate` in a macro of `tracing-core`, which our package does not name as a dependency. The path has a name, and would need the package.

### Faults that this showed in `check-reach`

They do nothing while packages are not read. The numbers above are without the first two.

1. The list names functions of packages (`tokio::spawn`), and is only compared with names that lead outside. Once `tokio` is read, 328 pieces went from "forbidden" or "allowed" to "can't tell".
2. A type named `str` or `bool` in any package makes these names doubtful in all. It is so in 9 packages.

The rise of `doubtful-link` is not such a fault: 3,705 of its places are `new` and `len` in macros of `tracing`, which has them in `impl<const N: usize> FieldName<N>` and `impl FieldName<0>`. Which impl is meant depends on the arguments, and `check-reach` is right to doubt that until it knows them.

### Three ways, no choice yet

| | A: all in one database | B: a record for each package, as for `std` | C: only a summary of each function |
|---|---|---|---|
| What | As measured | Types, impls, names and what each function runs. Made once for version, features, target and `rustc` | For each function: which forbidden kinds, which reasons |
| Disk | 2.4 GB | Estimate 50 to 100 MB: `std` has 3.2 MB without code, and the steps and gaps of all packages are 43 MB of text | 2.3 MB (measured, packed answers with paths) |
| Memory | +2 GB, peak 7 GB | Not measured. The record of `std` takes 6 MB | A few MB |
| New work for each check | Facts and answers of 291,000 pieces, 157 s | Only our code and what it reaches | Only our code |
| After a change of `Cargo.lock` | Read that package, link its users | Make its record, and those of the packages that use it | As B |
| For it | Exists, one kind of query for everything | Records of unchanged packages stay; can still be resolved later (rule 13) | Smallest |
| Against it | Memory; IDs with a version | A second form beside the tables; a format to keep | Fixed for one deny list. What a caller hands over (closures, types) is lost. Our code needs the types of packages anyway, so it is never enough alone |

- **rustc** does B: metadata for each crate, by crate ID and hash, with types and impls. Code (MIR) is in it only where another crate has to compile it; `-Zalways-encode-mir` puts all of it in.
- **rust-analyzer** does A without a database: all sources in memory, and everything computed when asked for. It never has to answer for all functions at once, as this check has to.
