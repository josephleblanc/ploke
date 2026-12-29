# Tests along the pipeline: design

2026-12-29, for phase 8 in [TASKS.md](TASKS.md). Proposed by a sub-agent that read the code without a solution of mine. What the owner decided stays: the macros that make node IDs again and compare exact values are extended,
not replaced; expected values are written by hand.

## Shape

- **The derive** `ExpectedData` no longer picks rules by field name with `_ => {}` for the rest. A trait gives the rule by type: `HasExpected { type Expected; fn compare(expected, actual, path, &mut Vec<Mismatch>) }`, for `String`, `Option<T>`,
  `Vec<T>`, `VisibilityKind`, `Attribute` and so on, and derived for fields, variants, parameters and generics, so that rows nest. An exception is written on the field: `#[expected(skip = "checked in type_relations_v2")]`.
- **A new field** whose type has no rule does not compile. One whose type has a rule is missing in every row, which does not compile either.
- **A new enum variant** does not compile: `variants!(SyntacticRelation: Contains, ..)` makes the list of names and a `match` without a wildcard. A test compares the names seen in the fixtures with that list.
- **An item without an entry** is found by comparing the IDs of a fixture file with those of the tables, both ways.
- **Spans:** first and last text by hand, each once in the file. **Hashes:** made again from that text, as IDs are.
- **A failure** names the file, the item and the field: `fixture_nodes/src/structs.rs crate::structs::GenericStruct: fields[0].visibility: expected Public, found Inherited`.
- **Place:** a new small crate `crates/ingest/syn_parser_fixtures`. The derive is behind a feature that only this crate turns on, so the app no longer compiles it.

From others: rustdoc's JSON tests check that every ID resolves; rust-analyzer prints whole module maps, so extra items show. Not taken: writing expected values by a tool.

## Alternatives that lose

- Keep the choice by field name and stop at unknown names: the smallest change, but counts stay, and each new field needs about 25 lines of macro.
- Expected values as comments in the fixture, as rustdoc does: close to the code, but a new field no longer stops the compiler.

## Steps, each a commit

1. **Done.** Trait, derive, failures with names. Fields that were ignored get a written skip. Counts stay, as `#[expected(fields_count: usize = Vec::len)]`. Not done: a test that a field without a rule does not compile; it was seen by hand.
2. **Done.** Move to the new crate; one `ParanoidArgs`. The tables stay with the tests of `syn_parser`, which see the crate as `common`. The derive puts `#[cfg(feature = "test_tables")]` on what it makes; only the new crate turns that on.
3. **Done**, but for `exports_count` and `items_count` of modules, `return_type_is_some` and `body_is_some`. Real values instead of counts, spans and hashes (178 rows).
4. **Done**, but for the alias `UseInnerUnion`, which step 5 finds. Entries for impls, macros, associated items, unions; the alias and union tests. New fixture `fixture_proc_macros`.
5. The package in `source_to_rows.rs` becomes a fixture; then the check for items without an entry, file by file (130 to 160 new rows, estimated). **Done**: `fixture_lamps`, 114 rows, `every_item.rs`.
6. Every enum variant occurs. **Done**: `every_variant.rs`, and `every_role_of_a_type` in `ploke-db`.
7. The same source through both visitors (`syn` 1 and 2), and the graphs compared. **Done**: `both_visitors.rs`; two faults found (F121).
8. Merging changes nothing but a listed set. Storing: each node taken apart without `..` and compared with its row. **Done**: `merge_changes.rs` (F122), and `nodes_as_rows.rs` in `ploke-db` (F120).

Each step shows that a deliberate fault is noticed.

## Weak places it found (by reading)

- `derive_test_helpers/src/lib.rs:469`, `:936`: fields skipped without a word. `:599` checks only that a hash exists.
- `macro_rule_tests.rs:294`: the search by value repeats checks that passed before. A failed ID lookup does stop the test, but the message has only a UUID.
- `source_to_rows.rs:278` excuses two wrong values (F108). `:352` uses a set, so equal rows count once.
- `type_relations_v2` needs `typed_type_graph`, the alias and union tests need it off: no run has both.
- `code_visitor_syn1.rs`, for edition 2015, is covered by no table.
- `SyntacticRelation::Sibling` is never made. `ReExports` is made only in a function that a switched-off test calls.
