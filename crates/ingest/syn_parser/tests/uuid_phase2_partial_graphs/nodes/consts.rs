//! Tests for `ConstNode` parsing and field extraction.
//!
//! ## Test Coverage Analysis
//!
//! This analysis evaluates the coverage of `ConstNode`s based on the
//! `tests/fixture_crates/fixture_nodes/src/const_static.rs` fixture and
//! variations in `ConstNode` properties.
//!
//! ### 1. Coverage of `const` items from the `const_static.rs` fixture:
//!
//! **Fixture `const` items (candidates for `ConstNode`):**
//! *   `TOP_LEVEL_INT: i32`
//! *   `TOP_LEVEL_BOOL: bool`
//! *   `ARRAY_CONST: [u8; 3]`
//! *   `STRUCT_CONST: SimpleStruct`
//! *   `ALIASED_CONST: MyInt`
//! *   `EXPR_CONST: i32`
//! *   `FN_CALL_CONST: i32`
//! *   `doc_attr_const: f64` (with attributes and doc)
//! *   `Container::IMPL_CONST: usize` (associated const in an inherent `impl` block)
//! *   `<Container as ExampleTrait>::TRAIT_REQ_CONST: bool` (associated const in a trait `impl`)
//! *   `inner_mod::INNER_CONST: u8` (defined inside an inline module)
//!
//! **Coverage Status (via `paranoid_test_fields_and_values!`):**
//! *   **Covered:**
//!     *   `TOP_LEVEL_INT`
//!     *   `doc_attr_const`
//!     *   `TOP_LEVEL_BOOL`
//!     *   `INNER_CONST`
//!     *   `ARRAY_CONST`
//!     *   `STRUCT_CONST`
//!     *   `ALIASED_CONST`
//!     *   `EXPR_CONST`
//!     *   `FN_CALL_CONST`
//! *   **Not Covered (in `MISSING` in `crates/test-tables/src/tables/assoc_consts.rs`):**
//!     *   `Container::IMPL_CONST`
//!     *   The `ConstNode` for `ExampleTrait::TRAIT_REQ_CONST` implemented for `Container`.
//!
//! **Conclusion for Fixture Coverage:**
//! Out of 11 `ConstNode` candidates from the fixture:
//! *   9 standalone or module-level `const` items are fully tested with detailed field checks.
//! *   2 associated `const` items are not yet covered by detailed field checks.
//!
//! ### 2. Coverage of `ConstNode` Property Variations:
//!
//! Based on the 9 items covered by `paranoid_test_fields_and_values!`:
//!
//! *   `id: ConstNodeId`: Implicitly covered.
//! *   `name: String`: Excellent coverage (variety of names).
//! *   `span: (usize, usize)`: Not directly asserted by value.
//! *   `visibility: VisibilityKind`: Excellent coverage (`Inherited`, `Public`, `Crate`).
//! *   `type_id: TypeId`: Excellent coverage (synthetic nature, various underlying types like `i32`, `f64`, `bool`, array, struct, type alias).
//! *   `value: Option<String>`: Excellent coverage (integer, float, boolean, array, struct literals; arithmetic expression; `const fn` call).
//! *   `attributes: Vec<Attribute>`: Good coverage (no attributes; multiple attributes with varied arguments).
//! *   `docstring: Option<String>`: Excellent coverage (`Some` with content and `None`).
//! *   `tracking_hash: Option<TrackingHash>`: Excellent coverage (presence for all tested items).
//! *   `cfgs: Vec<String>`: Poor coverage (only items without `cfg` attributes are tested).
//!
//! **Conclusion for Property Variation Coverage:**
//! Most `ConstNode` fields have good to excellent coverage.
//! *   **Areas for potential expansion:**
//!     *   `cfgs`: Add a fixture `const` item with a `#[cfg(...)]` attribute.
//!     *   Associated `const` items: Add rows for `Container::IMPL_CONST` and the trait `impl` const.
//!
//! ## Differences in Testing `ConstNode` vs. Other Nodes
//!
//! Testing `ConstNode`s is quite similar to testing `StaticNode`s, as both represent compile-time
//! constant values and share many fields (`name`, `visibility`, `type_id`, `value`, `attributes`,
//! `docstring`, `cfgs`, `tracking_hash`). The `paranoid_test_fields_and_values!` macro and
//! the `ExpectedData` derive macro are designed to handle these commonalities.
//!
//! Key distinctions and focus areas for `ConstNode` tests include:
//!
//! 1.  **Absence of `is_mutable`:**
//!     Unlike `StaticNode`, `ConstNode` does not have an `is_mutable` field because `const`
//!     items are inherently immutable. This simplifies the `ExpectedConstNode` data structure
//!     and its checks compared to `ExpectedStaticNode`.
//!
//! 2.  **Nature of `value: Option<String>`:**
//!     The `value` field for `ConstNode` must represent an expression that can be fully evaluated
//!     at compile time. This includes literals, simple arithmetic, and calls to `const fn`.
//!     The tests for `ConstNode` specifically cover a range of such compile-time constant
//!     expressions (e.g., `10`, `3.14`, `true`, `[1,2,3]`, `SimpleStruct{...}`, `5*2+1`, `five()`).
//!     This contrasts slightly with `static` initializers, which can sometimes involve expressions
//!     that are constant but not necessarily `const fn` (resolved at link time).
//!
//! 3.  **Associated Constants:**
//!     `const` items can be associated with `struct`s, `enum`s, `union`s (via `impl` blocks) and
//!     `trait`s (both in trait definitions and implementations). The fixture `const_static.rs`
//!     includes examples like `Container::IMPL_CONST` and the trait constant
//!     `ExampleTrait::TRAIT_REQ_CONST`. They have no
//!     rows yet in `crates/test-tables/src/tables/assoc_consts.rs`. Testing these thoroughly would
//!     ensure `ConstNode` parsing is robust in these varied contexts, particularly regarding
//!     name resolution and path determination within `impl` and `trait` scopes.
//!
//! In summary, `ConstNode` tests verify the accurate parsing of compile-time constant declarations,
//! ensuring that their values, types, and other metadata are correctly captured, with a particular
//! focus on the variety of expressions permissible for `const` initializers and their potential
//! association with other items.

#![cfg(test)]
// Removed: use crate::paranoid_test_fields_and_values_const;
use crate::paranoid_test_name_check;
use ploke_core::ItemKind;
use ploke_test_tables::tables::CONSTS;
use ploke_test_tables::{FixtureFile, paranoid_test_fields_and_values, parsed_fixture, table::Row};
use syn_parser::error::SynParserError;
use syn_parser::parser::expect::mismatches;
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::ConstNode;
use syn_parser::parser::nodes::PrimaryNodeIdTrait;

// NOTE: Tests for associated types (`test_associated_type_found_in_impl`, `test_associated_type_found_in_trait`)
// are omitted for now as the current `const_static.rs` fixture does not contain associated types.
// They should be added when fixtures are updated or when testing traits/impls specifically.

pub const LOG_TEST_CONST: &str = "log_test_const";

// Removed: use syn_parser::parser::nodes::ExpectedConstNode;
// The generated struct is in crate::parser::nodes::consts

// --- Lazy Static Maps ---

// Define the static array using ParanoidArgs

// Replaced by macro invocation below
#[test]
// NOTE: This test will remain as a basic sanity check that the test macros are working correctly.
fn test_const_node_field_name_standard() -> Result<(), SynParserError> {
    let _ = env_logger::builder()
        .is_test(true)
        .format_timestamp(None) // Disable timestamps
        .try_init();
    // Original was Result<()> which is FixtureError
    // Collect successful graphs
    let successful_graphs = parsed_fixture("fixture_nodes");

    // Use ParanoidArgs to find the node
    let data_key = "crate::const_static::TOP_LEVEL_BOOL";
    let Row {
        args,
        want: exp_const,
        ..
    } = CONSTS.row(data_key);

    let file = FixtureFile::open(args.fixture, args.relative_file_path);
    // Generate the expected PrimaryNodeId using the method on ParanoidArgs
    let test_info = args.generate_pid(successful_graphs).inspect_err(|e| {
        log::warn!(target: LOG_TEST_CONST, "PID generation failed for '{}' (Error: {:?}). Running direct value checks:", args.ident, e);
        let target_graph = successful_graphs
            .iter()
            .find(|pg| pg.file_path.ends_with(args.relative_file_path))
            .unwrap_or_else(|| panic!("Target graph '{}' not found for value checks after PID generation failure for '{}'.", args.relative_file_path, args.ident));

        let _found = file.with_values::<ConstNode>(exp_const).len();
        let _ = args.check_graph(target_graph);
    })?;

    // Find the node using the generated ID within the correct graph
    let node = test_info
        .target_data() // This is &ParsedCodeGraph
        .find_node_unique(test_info.test_pid().into()) // Uses the generated PID
        .inspect_err(|e| {
            let target_graph = test_info.target_data();
            let _ = args.check_graph(target_graph);
            let count = file.with_values::<ConstNode>(exp_const).len();
            log::warn!(target: LOG_TEST_CONST, "Node lookup by PID '{}' failed for '{}', found {} nodes with matching values (Error: {:?}). Running direct value checks:", test_info.test_pid(), args.ident, count, e);
        })?;

    assert_eq!(
        node.name(), // Use the GraphNode trait method
        args.ident,
        "Mismatch for name field. Expected: '{}', Actual: '{}'",
        args.ident,
        node.name()
    );

    let node = node.as_const().unwrap();
    assert_eq!(mismatches(exp_const, node, &file.source), []);
    let expected_const_node = &CONSTS.row("crate::const_static::TOP_LEVEL_BOOL").want;

    let macro_found_node = file
        .with_values::<ConstNode>(expected_const_node)
        .into_iter()
        .next()
        .unwrap();
    assert!(macro_found_node.id.to_pid() == node.id.to_pid());
    // assert!(expected_const_node.check_all_fields(node));
    Ok(())
}

paranoid_test_name_check!(
    test_value_node_field_name_macro_generated,
    fixture: "fixture_nodes",
    relative_file_path: "src/const_static.rs",
    ident: "TOP_LEVEL_BOOL",
    expected_path: &["crate", "const_static"],
    item_kind: ItemKind::Const,
    expected_cfg: None
);

paranoid_test_fields_and_values!(
    test_top_level_bool_fields_and_values,
    "crate::const_static::TOP_LEVEL_BOOL",
    CONSTS
);

paranoid_test_fields_and_values!(
    test_top_level_int_fields_and_values,
    "crate::const_static::TOP_LEVEL_INT",
    CONSTS
);

paranoid_test_fields_and_values!(
    test_doc_attr_const_fields_and_values,
    "crate::const_static::doc_attr_const",
    CONSTS
);

paranoid_test_fields_and_values!(
    test_inner_const_fields_and_values,
    "crate::const_static::inner_mod::INNER_CONST",
    CONSTS
);

paranoid_test_fields_and_values!(
    test_array_const_fields_and_values,
    "crate::const_static::ARRAY_CONST",
    CONSTS
);

paranoid_test_fields_and_values!(
    test_struct_const_fields_and_values,
    "crate::const_static::STRUCT_CONST",
    CONSTS
);

paranoid_test_fields_and_values!(
    test_aliased_const_fields_and_values,
    "crate::const_static::ALIASED_CONST",
    CONSTS
);

paranoid_test_fields_and_values!(
    test_expr_const_fields_and_values,
    "crate::const_static::EXPR_CONST",
    CONSTS
);

paranoid_test_fields_and_values!(
    test_fn_call_const_fields_and_values,
    "crate::const_static::FN_CALL_CONST",
    CONSTS
);
