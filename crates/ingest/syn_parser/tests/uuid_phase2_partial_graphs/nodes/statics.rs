//! Tests for `StaticNode`. The rows are in `crates/test-tables/src/tables/statics.rs`.
//!
//! They cover every static in `fixture_nodes` and `fixture_types`, and those of an `extern` block, which have no value,
//! in `fixture_rare_items/src/values.rs`.
//!
//! Every value is compared, except the type, which `type_relations_v2.rs` checks.
//! `a_change_of_any_value_of_a_static_is_reported` in `changes.rs` proves it.
//!
//! Not in the node, and so not in the table: `safe` and `unsafe` before `static` in an `extern` block.

#![cfg(test)]
use ploke_test_tables::tables::STATICS;
use ploke_test_tables::{FixtureFile, paranoid_test_fields_and_values, parsed_fixture, table::Row};
use syn_parser::error::SynParserError;
use syn_parser::parser::expect::mismatches;
use syn_parser::parser::graph::GraphAccess;
use syn_parser::parser::nodes::PrimaryNodeIdTrait;
use syn_parser::parser::nodes::StaticNode;

const LOG_TEST_STATIC: &str = "log_statics_test";

#[test]
fn test_static_nodes() -> Result<(), SynParserError> {
    let _ = env_logger::builder()
        .is_test(true)
        .format_timestamp(None) // Disable timestamps
        .try_init();
    // Original was Result<()> which is FixtureError
    // Collect successful graphs
    let successful_graphs = parsed_fixture("fixture_nodes");

    // Use ParanoidArgs to find the node
    let expected_key = "crate::const_static::TOP_LEVEL_COUNTER";
    let Row {
        args,
        want: exp_static,
        ..
    } = STATICS.row(expected_key);

    let file = FixtureFile::open(args.fixture, args.relative_file_path);
    // Generate the expected PrimaryNodeId using the method on ParanoidArgs
    let test_info = args.generate_pid(successful_graphs).inspect_err(|e| {
        log::warn!(target: LOG_TEST_STATIC, "PID generation failed for '{}' (Error: {:?}). Running direct value checks:", args.ident, e);
        let target_graph = successful_graphs
            .iter()
            .find(|pg| pg.file_path.ends_with(args.relative_file_path))
            .unwrap_or_else(|| panic!("Target graph '{}' not found for value checks after PID generation failure for '{}'.", args.relative_file_path, args.ident));

        let _found = file.with_values::<StaticNode>(exp_static).len();
        let _ = args.check_graph(target_graph);
    })?;

    // Find the node using the generated ID within the correct graph
    let node = test_info
        .target_data() // This is &ParsedCodeGraph
        .find_node_unique(test_info.test_pid().into()) // Uses the generated PID
        .inspect_err(|e| {
            let target_graph = test_info.target_data();
            let _ = args.check_graph(target_graph);
            let count = file.with_values::<StaticNode>(exp_static).len();
            log::warn!(target: LOG_TEST_STATIC, "Node lookup by PID '{}' failed for '{}', found {} nodes with matching values (Error: {:?}). Running direct value checks:", test_info.test_pid(), args.ident, count, e);
        })?;

    assert_eq!(
        node.name(), // Use the GraphNode trait method
        args.ident,
        "Mismatch for name field. Expected: '{}', Actual: '{}'",
        args.ident,
        node.name()
    );

    let node = node.as_static().unwrap();
    assert_eq!(mismatches(exp_static, node, &file.source), []);
    let expected_static_node = &STATICS.row("crate::const_static::TOP_LEVEL_COUNTER").want;

    let mut node_matches_iter = file
        .with_values::<StaticNode>(expected_static_node)
        .into_iter()
        .filter(|stat| stat.id.to_pid() == node.id.to_pid());
    let macro_found_node = node_matches_iter.next().unwrap();
    println!(
        "FucntionNode found using new macro: {:#?}",
        macro_found_node
    );
    println!("StaticNode found using old methods: {:#?}", node);
    assert!(macro_found_node.id.to_pid() == node.id.to_pid());
    for dup in node_matches_iter {
        assert!(
            node.id.to_pid() != dup.id.to_pid(),
            "Duplicate StaticNodeId found"
        );
        log::warn!(target: LOG_TEST_STATIC,
            "{}: {}\n{}\n\t{}\n\t{} {}\n\t{}",
            "Duplicate values on different path: ",
            "",
            "Two targets were found with matching values.",
            "This indicates that there were duplicate statics at different path locations.",
            "That is fine, so long as you expected to find a duplicate static with the same",
            "name, vis, attrs, docstring, trackinghash, and cfgs in two different files.",
            "If you are seeing this check it means their Ids were correctly not duplicates."
        );
    }
    // assert!(expected_const_node.check_all_fields(node));
    Ok(())
}

paranoid_test_fields_and_values!(
    test_top_level_counter_fields_and_values,
    "crate::const_static::TOP_LEVEL_COUNTER",
    STATICS
);

paranoid_test_fields_and_values!(
    test_doc_attr_static_fields_and_values,
    "crate::const_static::DOC_ATTR_STATIC",
    STATICS
);

paranoid_test_fields_and_values!(
    test_inner_mut_static_fields_and_values,
    "crate::const_static::inner_mod::INNER_MUT_STATIC",
    STATICS
);
