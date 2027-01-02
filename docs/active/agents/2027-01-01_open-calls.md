# Open calls: what the `x.name()` that ploke leaves open wait for

Box E3 (measuring), 1 Jan 2027. Worktree branch `local/night-open-calls`, on `local/night` at 9901480fc. Rust 1.101.0 is the judge.

## The answer

**Share today.** Of the 256,065 `x.name()` written in the workspace (tests and benches included), **231,665 are known with the records of the other packages (90.5 %)**; 24,302 are open, in 2,772 functions. Without the records 76,376 are complete (29.8 %). Of the conversions that forget a type, 7,410 go to a `dyn` and 439 to a `fn`; for **19,110 it is not known whether they forget one** (273,293 without the records), in 3,470 functions.

**Gain** below means: the calls whose *every* root is that cause, counted from the list of each open call with all its roots. It is what closes if that cause alone is removed, and it is a lower bound on what the cause touches ("calls"). A call can have several causes, so the columns do not add up to 24,302; the gains add up to 20,565.

| # | Cause: what the call waits for, and where the type was born | calls | gain | box | size of work |
|---|---|---:|---:|---|---|
| 1 | **A trait in scope is in doubt**, so the call can be one of its methods, whatever the name. By crate and package of the trait: `syn_parser` and `rayon` 2,524 calls, `ploke-tui` and `ratatui` 2,375, `ploke-test-utils`, `ploke-embed` and `ploke-eval` and `tracing_subscriber` 1,483, `ploke-eval` and `clap_builder` 1,236, `ploke-transform` and `syn_parser` 1,072. 2,992 of the calls have a *known* receiver, such as `.len()` on a slice. | 9,264 | 7,811 | records of packages (A-boxes) | **Repaired, see "What was behind row 1"**: 1,074 are left, and none of them is of these five packages. |
| 1b | *Not a fault.* The first version of this page said that a glob import of a parent module is wrongly taken as in scope in its children (`ratatui::prelude::*` in `crates/ploke-tui/src/lib.rs`, `rayon::prelude::*` in `type_resolution_v2.rs`). Each of those files has `use super::*`, which also brings what the private `use` lines of the parent bring. Asked of rustc 1.101.0: a method of such a trait is found in the child with `use super::*`, and is E0599 without it. A "repair" would leave out traits that are in scope. | – | – | – | none |
| 2 | **One name of a `cfg`-gated module in a body doubts every use of the body** (`InOneBuild { module }`, `crates/ingest/syn_parser/src/resolve/type_resolution_v2/bodies.rs:619`). 17 functions: `process_tool` 630 open calls, `run_planned_child` 487, `index_workspace` 319, `run` 279, `handle_command` 174 … Each `tracing::info!` in them costs about 25 calls. | 2,177 | 2,057 | compilation-model, design-edition-cfg | **Small**: doubt the uses that reach the gated name, not all. Rustc compiles the test build and the normal build as two worlds; 2,177 calls here are in code that `cargo check --workspace --tests` compiles. |
| 3 | **A name leads to several things** (`Several`): born in a pattern 720, in `Vec::new()` 311, in `fmt::layer()` 181, `tempfile::tempdir()` 52, `None` 44, `Audience::System` 42. Two records of one package (`tempfile`, `syn`, `serde` … "150 packages have several records") and preludes that name the same item twice. | 2,229 | 2,038 | design-item-lookup, design-package-records | **Medium**: pick by namespace and arity, as rustc does; or one record per package. |
| 4 | **The doubt that a macro could make an impl or a method**: `macro call in ratatui::style::Stylize` 1,774 (again the glob of `lib.rs:97`: the trait's methods are made behind a feature macro), `macro call on crossterm::event::KeyCode` 54, `schemars::JsonSchema!` 42, `Diagnostic! in miette` 21, `bytemuck::Pod!` 20, `cached! in bm25` 16. | 2,005 | 698 | R11, design-macro-expansion | Large for expansion; **small** for "only a macro that can make an impl counts". |
| 5 | **A name of another crate is not known**: `ArrayString` 1,330 (`PathBuf::from(name)` → `.expect()`), `Result (other crate)` from `VectorIndex::new`, `FnOnce` 610. | 1,916 (`name: doubt`) + 1,716 (`name X (other crate)`) | 1,759 + 1,573 | design-package-records, design-names | **Small** for prelude and `Fn`-trait names; medium for the rest of the records. |
| 5b | …of which the name is a **prelude name**: `Option` 526, `BTreeMap` 493, `bool` 329, `Vec` 314, `f32`, `usize`, `str`, `PathBuf` doubted as "other crate", "macro?" or "builtin?" — mostly in code that macros made, where ploke does not put the prelude in scope. | about 1,700 of the two rows above | | design-names, prelude | **Small.** |
| 6 | **The code of a constant of another package is not read** ("in cozo" 1,855; "tiny" in ratatui 182: `Rect`): `row[0]` on `&Vec<cozo::DataValue>`, `frame.area().width()`. | 1,834 + 182 | 1,707 + 102 | design-package-records | **Small to medium**: read the value of a constant that a type names. |
| 7 | **A written type that is not read**: `&[Uuid]` as a closure parameter (`hnsw_ext.rs:965`, then `ids.iter()`), `impl Future` from flume, `fn(..)`, `_`. | 789 + 148 (`impl`) | 732 + 106 | design-outside-signatures, inference "written type" | **Medium**: read reference-to-slice and `impl Trait` in signatures. |
| 8 | **An impl block inside a function body could be for this type** ("an impl can be inside of code", "impl inside of code in similar / tokio / proptest"). | 655 + 390 | 572 + 363 | design-items-in-code | **Small**: an impl in code is in scope in that function only, as in rustc. |
| 9 | **The module is switched off by `cfg` in the build read** (`SwitchedOff`, 22 functions, e.g. `ploke-llm/src/request/tests/test_models.rs`). | 571 | 571 | compilation-model | Rightly open for that build: rustc compiles them only in a build with that `cfg`. Leave, or count apart. |
| 10 | **"For every lifetime?"**: a lookup that depends on a lifetime of a `fn` item or a reference. | 222 | 200 | D8 | **Small.** |
| 11 | The arms of an `if`, a `match` or an array have different types. | 166 | 151 | M3 (join) | **Small.** |
| 12 | Several impls or candidates for a type parameter ("several impls" 79, "several candidates" 93). | 172 | 157 | R4 | Rightly open for rustc too, in generic code. |

Where the type is born, over all 24,302: in **a method call 14,616** (gain 13,543), a call 3,459, a parameter of a closure 2,678, a pattern 2,358, a closure 706, an item by its path 749, a field 534, `x[i]` 409, the item of a `for` 349, a number 350. **5,940 open calls (24 %) are rooted in code that `tracing` macros made** (`value_set_all`, `metadata`, `fields` in `info!`, `debug!`, `warn!`, `span!`): the types there are those of `tracing-core`, named through code that ploke reads but whose names it does not settle.

**Conversions whose type is not known (box G5), 19,268 with the records** (19,110 conversions, 158 calls of a value; a use counts once per cause):

| # | Cause | uses | gain | where born |
|---|---|---:|---:|---|
| 1 | `name: doubt`: a `&str` literal converted to `ArrayString` (2,841) or into what `format_args!` made (998 `macro call`) | 5,069 | 5,031 | a literal 4,972 |
| 2 | methods of a trait (rayon 1,278, ratatui 1,366, `clap_builder::Parser` 716) | 3,838 | 3,787 | a parameter of a closure, a call, a macro that is expanded |
| 3 | several things | 3,796 | 3,745 | a pattern, `Vec::new`, `fmt::layer` |
| 4 | `name X (other crate)`: `FnOnce` 532, `Option` 368, `Vec` 218, `bool` 163 | 1,417 | 1,395 | |
| 5 | code of a constant that is not read (cozo) | 1,074 | 1,071 | |
| 6 | a written type (`dyn`, `fn(..)`) | 1,047 | 1,008 | |

So G5 waits for the same causes as the open calls, in almost the same order; nothing of its own is large. The measurement was asked for as box G5; the design page has G1–G4 only.

**Rightly open, or rustc-decidable.** `cargo check --workspace --tests` compiles everything that was read, so rustc 1.101.0 decides every one of the 24,302 calls. Rightly open for ploke as it reads today are: the 571 in switched-off modules (cause 9; not compiled either) and the 172 with several impls for a type parameter (cause 12). All others, about 23,600, are rustc-decidable and wait on a rule of ploke. No open call is rooted in a macro call that is not expanded: of 159,789 macro calls in code, 159,638 are expanded, and the 151 that are not (96 procedural, 54 unsure, 1 standard) do not root an open call.

## Method

- **Tool.** `cargo xtask with-std count-calls . --packages --causes` (new option, commit "Add `count-calls --causes`"). It adds two sections to the usual output: each open `x.name()`, and each conversion or call of a value whose type is not known, by root cause. A root cause is the innermost place where an unknown of the inference first appears, followed back through what that expression needs (receiver and arguments of a call, operands of an operator, the expression of a field; of `x[i]`, `*x`, `x?`, `.await` only the receiver), and through a local name to its binding, until nothing needed there is unknown. The key is `why it is not known | where the type was born`. Each use counts once per key; `alone` is the gain above. The last part of the output lists each use with all its roots, for a look by hand (`owner, what and where, what it waits for, where each root was born and why`).
- **Before each run**: `cargo check --workspace --tests` in the worktree; then the mtimes under `target/debug` set to one time (see unknowns). 837 records made in 56.8 s; 8 packages' build scripts left no result that holds (`BuiltWith`, `DependencyChanged`, `EnvChanged`), the same 8 before and after.
- **Default output unchanged.** Old and new binary on a small two-package workspace in `/tmp` with fresh caches: plain `count-calls` and `count-calls --packages` are byte for byte identical (`cmp`). On the whole workspace every difference in the default output is the tool's own new code, which is part of the workspace: 378,615 → 379,185 calls, 2 more named functions; the percentages are the same.
- **Numbers are from one run** (`/tmp/oc-new-causes2.log`, 23.5 MB): "method calls with them: 256065, complete 231763 (90.5 %)", "open `x.name()` by root cause, with the records: 24302", "conversions …: 19268".
- **Checked by hand: 20 random open calls** (seed 20270101, `random.sample` over the list). 18 verified in the source: the trait named is imported in that file or in a parent from which the file has `use super::*` (`visitor/mod.rs:737`, `ploke-tui/src/lib.rs:97`, `type_resolution_v2.rs:28`), the macro is at that line (`warn!`, `observe::span!`, `tracing::info!`, `prop_oneof!`), the type is that of the package named (`ploke_error::Error`, `Rect` of ratatui, `&[Uuid]` written). 2 match the place and the kind but I did not find the construct ("an impl can be inside of code" in `workspace_status_update.rs`, `FnOnce` in `app/commands/exec.rs`). 0 found wrong.
- **rustc asked**: the whole workspace compiles under `cargo check --workspace --tests` (rustc 1.101.0), so each of the 20 has one target in rustc; in particular `.to_string()` on `&str`, `.send()` on `Sender`, `.len()` on `Vec` and `.is_ascii_alphanumeric()` on `char` are inherent or `ToString`, not one of the 13 rayon traits.

## What was behind row 1

The first version of this page said that ploke finds no trait at these paths. That was wrong: **the traits and their methods were known.** Four faults made them a doubt:

| Fault | Who | Rule of rustc 1.101.0 |
|---|---|---|
| `use rayon::prelude::*` is in both builds, but the tests also have `mod tests`, which hides the name `tests` of the import. The two imports were compared as a whole, were not equal, and counted as being in one build | rayon, `syn_parser::parser::nodes`, in part the others | `resolve_glob_import` and `best_decl` in `rustc_resolve/src/imports.rs`: an import is taken and hidden name by name |
| `#[cfg(test)] use clap::Parser` is really in one build. It was a doubt for a method of *any* name | clap_builder | `assemble_extension_candidates_for_trait` in `rustc_hir_typeck/src/method/probe.rs`: only items of the trait with the name of the call |
| `ratatui::prelude` counted as a module with unknown names, because of `pub use` lines for types whose derive is not expanded | ratatui | `ImportKind::Single` in `rustc_resolve/src/imports.rs`: such a line brings one name |
| In a function, `use ploke_db::HnswExt` can start with the package or with something that `use tracing_subscriber::prelude::*` brings. Both paths were looked up, and "the package has nothing there" counted as "not known". These are the garbled paths below | tracing_subscriber | `visit_scopes` in `rustc_resolve/src/ident.rs`: the one that is there, and E0659 if both are |

`count-calls . --packages --causes` on one state of the sources, before and after: 232,059 and 239,637 of 256,368 calls are complete (90.5 % and 93.5 %). Conversions of which it is not known whether they forget a type: 19,119 and 14,104.

**Left of row 1**, seen in `paths_of_the_package_that_are_still_a_doubt` (`impls/known/tests/traits_in_scope.rs`):

- `super::error::ResultExt` and two more, 339 calls: `use tracing::error;` stands beside `use super::*`, which brings a module `error`. Only the module has something inside, but the tree of our imports is made before the records of the packages are asked. To ask them there is a decision about the order of the two.
- `crate::create_index_primary` 226 and `resolve_types_of_trees` 68: a `use` in a function that leads through a `pub use` to a function. Asked for a type of that name, `in_modules` in `bodies/names.rs` says `Cause::ThroughImport`, though the import has a function and no type. In the same place names are decided for everything in code, so the repair needs its own look at each asker.

Not looked at: `TEST_DB_IMMUTABLE` 75 (made by `lazy_static!`), `proc_macro` 73, `cozo::*` 9. And 2,741 calls now wait for the macros inside of `ratatui::style::Stylize` (row 4), which is an honest doubt until they are expanded.

## Unknowns

- **A fresh `target/` gives false `DependencyChanged`** for 14 packages' build scripts (anyhow, eyre, serde, syn …): a script's output is older than its deps' outputs *within one fresh cargo build*, so ploke doubts it, and with the records the share drops to 66.7 %. Setting the mtimes under `target/debug` to one time after `cargo check` removes it. This is a fault in `discovery/build_script/fresh.rs`, not in the count; it will bite anyone who measures on a fresh build.
- **The std record made in the same process or reused gives different results**: on the small workspace, plain `count-calls` with a fresh cache printed 76.7 % known and "12 types that contradict each other"; with the record already in the cache 55 % known and no contradiction. Not followed up.
- **Garbled paths of traits in doubts**: `tracing_subscriber::prelude::syn_parser::utils::LogStyle`, `std::io::prelude::lazy_static::lazy_static`, `methods of ratatui::prelude::*`, `tracing_subscriber::prelude::_`: *explained and repaired:* one of several paths that a `use` can mean, see above.
- **10 places where types contradict each other**, all in test helpers of `syn_parser` and `syn_parser_fixtures` (`assert_graphs_identical`: `EnumNodeId and StructNodeId`; `find_node_id_by_name`: `Option<StructNodeId>` and `Option<FunctionNodeId>`). "The code compiles, so ploke has a fault here."
- **6,801 open calls (28 %), mostly in methods, are placed at "byte N of the owner"**: the tool finds the file and line of a function but not of a method (`Files::place_in_file` in `xtask/src/count_calls/causes.rs`). The counts are right, the places are not as useful there.
- The size of work is my estimate from the rule, not measured. Causes 1 and 1b were corrected in the review; the other rows are as the worker wrote them, and the size of work and the reasons in rows 2 to 11 were not checked against the code.
- Box G5 is not written down in `design-calls-through-values.md` (G1–G4).
