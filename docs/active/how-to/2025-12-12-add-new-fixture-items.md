• To extend the fixtures and keep test coverage on par with the existing uuid_phase2_partial_graphs
  suite, follow this pattern (the [enum test file](ploke/crates/ingest/syn_parser/tests/uuid_phase2_partial_graphs/nodes/enums.rs) is a good template):


  1. Track coverage in the module‑level docstring
      - Each nodes/<kind>.rs file begins with a Markdown doc comment that lists the fixture files it
        exercises and the specific items already covered. When you add a new fixture item (e.g., a
        union import), update this section to mention the new definition and why it matters (visibility,
        attributes, cfg, etc.).
      - Keep the structure shown in nodes/enums.rs: bullets grouped by scenario (visibility, generics,
        attributes, etc.), ending with conclusions or limitations. This documentation is treated as the
        single place where future agents understand what is and isn’t validated.
  2. Add a row to the table of its kind, `crates/test-tables/src/tables/<kind>.rs` (`structs.rs` is a finished example)
      - A row has a key, the `ParanoidArgs` (fixture, `relative_file_path`, `expected_path`, `ItemKind`, cfgs), from which
        the ID is made again, and the `Expected…Node` with every value of the node. Write the values from the source,
        not from the output of the parser.
      - `tables/parts.rs` has short forms for fields, variants, parameters and generic parameters. Their IDs are made again
        from the row around them.
      - If the parser is wrong, keep the right value in the row and add `.known_fault(path, found, reason)` to it. The row
        fails once the parser is repaired.
      - A row of a module has the names of its items in order, so a new item also goes into the row of its module in
        `tables/modules.rs`.
      - A field marked `#[expected(todo = ..)]` in the node type is not compared by value yet. At present there is none.
  3. Delete the line of the item from `MISSING` in the same file, and make its length smaller
      - In `fixture_nodes`, `fixture_types` and `file_dir_detection` (modules only), `nodes/ledger.rs` fails for an item
        that has neither a row nor a line in `MISSING`, and for a line whose item has a row or is gone.
  4. `every_row_is_as_expected` checks all rows. For a test with a name of its own, add
     `paranoid_test_fields_and_values!(test_name, "key", TABLE);` to `nodes/<kind>.rs`.
  5. Reflect special handling in the docs
      - When an item is disabled or partially validated, note it in the docstring (“Currently skipped
        because …”). This mirrors the commented-out macro invocations so future updates aren’t
        accidental.

• Fixture hygiene and documentation updates
  - Ensure every new definition/import you add to a fixture crate is actually exercised (e.g., add a
    reference inside `use_imported_items` or another helper so the crate continues to compile cleanly).
  - Update `docs/active/todo/2025-12-12-link-import-fixture.md` whenever you add/remove fixture items so
    the coverage checklist stays authoritative; note any remaining gaps there.

• Phase‑3/backlink regression hooks
  - After adding a new importable definition, add a regression test in
    `crates/ingest/syn_parser/tests/uuid_phase3_resolution/backlink_*.rs` (or the relevant module)
    that asserts the definition→import relation. If the relation isn’t implemented yet, leave the test
    `#[ignore]` but ensure it exists so the gap is visible.
  - When creating these regression tests, take the shared graphs from `ploke_test_tables`
    (`parsed_fixture`, `merged_fixture`) or `common::fixture_tree` to keep the tests fast enough for
    pre-commit hooks.

• Testing checklist
  - After updating fixtures and tests, rerun `cargo test -p syn_parser uuid_phase2_partial_graphs`
    to confirm the ExpectedData assertions still pass.
  - Run (or at least list) the backlink regression suite so new tests appear in test output; once the
    relation exists, remove `#[ignore]` and ensure the suite is green.
