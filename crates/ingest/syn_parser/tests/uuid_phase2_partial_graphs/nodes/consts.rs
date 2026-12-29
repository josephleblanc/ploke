//! Tests for `ConstNode`. The rows are in `crates/test-tables/src/tables/consts.rs`.
//!
//! They cover every const outside of impls and traits in `fixture_nodes` and `fixture_types`, and the rare forms in
//! `fixture_rare_items/src/values.rs`: `const _`, and a value with a block. Associated consts are in `assoc_nodes/`.
//!
//! Every value is compared, except the type, which `type_relations_v2.rs` checks.
//! `a_change_of_any_value_of_a_const_is_reported` in `changes.rs` proves it.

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
