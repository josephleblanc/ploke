# Values between the stages, and against rustc

Lane `values` of [MERGE.md](MERGE.md), 2026-12-30. Two questions: which values can go wrong between two stages without a test noticing, and what does ploke say
differently from rustc beyond the names of items.

## 1. From the source to what the model reads

Each cell names what checks it. **value**: compared with what it should be. *part*: only for some items, or only that it is there. A dash: the stage does not have the value.
"New" are the tests of this lane: `ploke-db/tests/unit/rows_as_items.rs` and `ploke-tui/tests/integration/every_item_shown.rs`. The others are older.

| Value | Parsed node | Rows | Queries | Search and tools | Embedded text |
|---|---|---|---|---|---|
| name, kind | value: tables of rows in `syn_parser/tests` | value: `nodes_as_rows` | value, new | value, new | value, new |
| own text, start and end | value | value | value, new | value, new | value, new |
| docs, attributes, `cfg` | value | value | - | - | in the text |
| visibility, generics, where, parameters, fields, variants, words before `fn` | value | value | - | - | in the text |
| types of signatures | value: `type_relations_v2` | value: `types_as_rows` | value: `type_graph_queries` | *part*: `get_code_edges` | - |
| links of names, imports | value: `unresolved`, `name_lookup` | value | value: `reachability` | value: `code_neighbors` | - |
| path from the crate root | value | value | value, new | value, new | - |
| file | value | value | value, new | value, new | - |
| hash of the item | *part*: that it is there | value: as in the node | value, new | - | - |
| hash of the file | *part* | value | value, new | *part*: a changed file is noticed | - |
| package: name, version, files | value | value: `source_to_rows` | value, new | - | - |
| build unit: features, target | value | *part* before, not the features; value, new | *part*: the filter | - | - |
| distance of a related item | - | - | value: corpus tests, which need saved databases | value, new | - |
| made items: text, call, line | value: `macro_calls` | value | value, new | value, new | value, new |
| made items: all other values | *part* before; now equal to the same item when written, new | the same | value, new | value, new | - |

**Editions.** 2015 has a visitor of its own. `both_visitors` compares its graph with that of the other visitor for every fixture. The new tests of rows and queries run for 2015 and 2021.

Kinds: the new tests cover all kinds that search covers. `every_item_shown` fails if a kind is missing.

### Planted faults

One wrong value at a time, at `56d53b5ce`, by a switch that was never committed. "Before" is what the older tests saw, without the ones that fail on this machine anyway.

| # | Fault | Before | Now |
|---|---|---|---|
| 1 | `&mut T` read as `&T` | `syn_parser`, `source_to_rows` | same |
| 3 | a made function loses its docs | **nothing** | `a_made_item_has_the_values_of_a_written_one` |
| 4 | a made function loses its `cfg` | `macro_calls` | same |
| 5 | paths to a trait with several segments have no link | 3 tests of `syn_parser` | same |
| 6 | the same for other types | 13 tests of `syn_parser`, 2 of the rows | same |
| 7 | a build unit is stored without features | **nothing** | `the_values_of_a_build_unit_are_stored` |
| 8 | version `0` for the package | `source_to_rows` | and new |
| 9 | wrong hash of an item | **nothing** | `queries_give_the_values_of_the_rows` |
| 10 | wrong name of an item | 10 tests | and new |
| 11 | text ends a byte early | `made_items`, 2 in the app | and new |
| 12 | wrong hash of a made item | **nothing** | `queries_give_the_values_of_the_rows` |
| 13 | path without the module | `helpers` | and new |
| 14 | wrong path in the files of a package | **nothing**; only tests call that query today | `the_values_of_a_package_are_stored` |
| 15 | number of a parameter one too high | 6 tests | same |
| 16 | each vector belongs to the next item | **nothing** | `every_item_keeps_its_own_text_to_the_end` |
| 17 | a made item embeds the name of its call | `ploke-io`, 2 in the app | and new |
| 18 | keyword index without the code | 5 in the app | same |
| 19 | the context gives a wrong file | 1 of `ploke-rag` | and new |
| 20 | a related item is one step too far | **nothing that runs here** | `an_item_beside_a_hit_says_how_far_it_is` |
| 21 | the lookup tool shows only the name as path | 2 | and new |
| 22 | wrong file of a neighbor | `code_neighbors` | same |
| 23 | line of the call one too high | `ploke-io`, 1 in the app | and new |

A fault for the visitor of edition 2015 (number 2) was not planted. `both_visitors` compares everything there.

### Tests that check nothing

- About 35 tests in `ploke-embed/src/indexer/unit_tests.rs` return at once unless `PLOKE_EMBED_RUN_<NAME>=1` is set, and count as passed.
- `ploke-rag/tests/integration_tests.rs` has no test in it. `ploke-db/tests/observability_tests.rs` has ignored ones with `todo!`.
- Everything behind `not(feature = "type_bearing_ids")` in `syn_parser/tests`, about 120 places. That feature is on by default. See [test-triage.md](test-triage.md).
- `xtask`: 129 of 142 unit tests had no result, and `cargo test` said it had passed. `test_cli_default_format` parsed `help`, a command that is now `help-topic`, so `clap` printed its help and ended the
  process with 0. Repaired here. It had hidden one failure: the registry of pipelines names three source files of `ploke-eval` that do not exist.

## 2. Against rustc

`cargo xtask compare-rustc --signatures` and `--links`. No list needs a compiler: rustc's side is saved in `tests/rustc_items` and `tests/rustc_links`.

**Where rustc's side comes from.** Signatures: the expanded source (`-Zunpretty=expanded`), which `syn` reads, so types stay as written. Definitions: `-Zunpretty=hir-tree`, which has the
definition of every path and of private imports. Not from rustdoc's JSON, which drops private imports and rewrites types, and not from a driver of our own, which needs `rustc-dev`.

### Signatures

Items whose signature differs, of those that both have:

| Package | At `56d53b5ce` | With lanes `types`, `items`, `links` | What is left |
|---|---|---|---|
| syn-2.0.100 | 76 | 71 | `Token![..]` in a type |
| reqwest-0.13.3 | 59 | 28 | macros of `pin-project-lite` in types; 7 because rustc's list was made with 0.2.19 and ploke reads 0.2.16 |
| itertools-0.14.0 | 12 | 11 | `ignore_ident!(b, A)` in a type |
| rustix-1.1.2 | 33 | 1 | `cfg` of a build script: `_Opcode` is `c_ulong` and not `c_uint` |
| anyhow-1.0.100 | 24 | 1 | `cfg` of a build script: a field of `ErrorVTable` |
| rayon-core, indexmap, tokio, petgraph, semver, hyper | 45, 37, 30, 10, 9, 2 | 0 | |
| thiserror-2.0.18 | 0 | 0 | |

204 of the first differences were words such as `unsafe` before `fn`. **The 112 that are left have three causes: a macro call that stands for a type (103), another version of a dependency in the saved list (7), and a build script (2).**

### What names lead to

| Package | same | leads out of the package | not compared | no link | wrong |
|---|---|---|---|---|---|
| anyhow-1.0.100 | 297 | 400 | 14 | 0 | 8 |
| hyper-1.7.0 | 219 | 375 | 26 | 0 | 0 |
| indexmap-2.14.0 | 2210 | 1394 | 122 | 0 | 0 |
| itertools-0.14.0 | 2094 | 1932 | 119 | 0 | 0 |
| petgraph-0.8.3 | 5845 | 2020 | 205 | 16 | 0 |
| rayon-core-1.13.0 | 530 | 544 | 6 | 0 | 0 |
| reqwest-0.13.3 | 860 | 1371 | 96 | 0 | 0 |
| rustix-1.1.2 | 190 | 185 | 637 | 16 | 0 |
| semver-1.0.27 | 131 | 194 | 0 | 0 | 0 |
| syn-2.0.100 | 2762 | 1450 | 1177 | 0 | 0 |
| thiserror-2.0.18 | 29 | 54 | 0 | 0 | 0 |
| tokio-1.52.3 | 245 | 629 | 47 | 0 | 0 |

- **Wrong, 8, all `anyhow`:** its build script decides which `Backtrace` there is. ploke takes the package's own, rustc the one of `std`.
- **No link, 16 in `petgraph`:** an import of a variant, `use crate::Direction::Outgoing;`, leads to nothing. For lane `links`.
- **No link, 16 in `rustix`:** what they name is behind `backend`, whose `cfg`s a build script sets.
- Before lane `links` there were three more: `use crate::broadcast::{self}` in `rayon-core` also led to the function `broadcast`, though `{self}` imports only the module, and two imports of
  exported macros (`Token` in `syn`, `anyhow as format_err`) had no link. That lane has repaired all three.
- **Not compared, 2449.** `rustix` has 637, nearly all in or behind `backend`. Of the others, about 1,580 stand in items without a path of their own, such as impls. A macro of the package made those that I looked at:
  rustc gives their place in the macro and ploke that of the call, so this comparison cannot pair them. It does not say whether their links are right. `$crate` paths and macro calls in types are here too.
- "Leads out of the package" means that ploke has no link, as is right until packages are linked. It does not check that ploke knows which package it is.

Left out on both sides: `T` in `T::Out`, `Self`, names inside function bodies, code of built-in derives, and globs.

## Found on the way

- **Related items never appear after indexing in the app.** `RagService` looks once, when it is made, whether the database has rows of types (`apply_type_context_gate` in `ploke-rag/src/core/mod.rs`).
  `ploke-tui/src/lib.rs` makes it right after the empty database, so expansion stays off for the session, whatever is indexed later. With
  `pub struct Hall; pub fn unscrew(_: Hall) {}` a search for `unscrew` gives one part; a service made after indexing gives `Hall` too. For lane `related`.
  `an_item_beside_a_hit_says_how_far_it_is` makes its own service for this reason and should use that of the app once this is repaired.
- `get_crate_files` and `get_file_data` in `ploke-db` are called only by tests.
